use super::{
    audio_mix::mix_audio_to_wav,
    config::{ExportConfig, ExportFormat, ResolvedTimeline},
    renderer::VideoRenderer,
};
use crate::{audio::AudioData, model::ChartData};
use anyhow::{Context, Result, bail, ensure};
use rayon::prelude::*;
use std::{
    fs,
    io::{BufWriter, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering},
    },
    thread,
    time::{Instant, SystemTime, UNIX_EPOCH},
};
use tempfile::tempdir;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FfmpegInfo {
    pub path: PathBuf,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ExportStage {
    Preparing = 0,
    MixingAudio = 1,
    Rendering = 2,
    Finalizing = 3,
    Finished = 4,
}

impl ExportStage {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::MixingAudio,
            2 => Self::Rendering,
            3 => Self::Finalizing,
            4 => Self::Finished,
            _ => Self::Preparing,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Preparing => "正在准备渲染画布…",
            Self::MixingAudio => "正在离线混音音频与打击音…",
            Self::Rendering => "正在渲染并编码视频帧…",
            Self::Finalizing => "正在封装输出文件…",
            Self::Finished => "导出结束",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ExportSummary {
    pub output_path: PathBuf,
    pub format: ExportFormat,
    pub total_frames: u64,
    pub output_bytes: u64,
    pub elapsed_sec: f64,
    pub average_fps: f64,
}

#[derive(Clone, Debug)]
pub enum ExportOutcome {
    Completed(ExportSummary),
    Cancelled,
    Failed(String),
}

pub struct ExportProgress {
    stage: AtomicU8,
    completed_frames: AtomicU64,
    total_frames: AtomicU64,
    cancelled: AtomicBool,
    started_at: Instant,
    outcome: Mutex<Option<ExportOutcome>>,
}

impl ExportProgress {
    pub fn new(total_frames: u64) -> Arc<Self> {
        Arc::new(Self {
            stage: AtomicU8::new(ExportStage::Preparing as u8),
            completed_frames: AtomicU64::new(0),
            total_frames: AtomicU64::new(total_frames.max(1)),
            cancelled: AtomicBool::new(false),
            started_at: Instant::now(),
            outcome: Mutex::new(None),
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn stage(&self) -> ExportStage {
        ExportStage::from_u8(self.stage.load(Ordering::Acquire))
    }

    fn set_stage(&self, stage: ExportStage) {
        self.stage.store(stage as u8, Ordering::Release);
    }

    pub fn completed_frames(&self) -> u64 {
        self.completed_frames.load(Ordering::Acquire)
    }

    pub fn total_frames(&self) -> u64 {
        self.total_frames.load(Ordering::Acquire)
    }

    pub fn fraction(&self) -> f32 {
        match self.stage() {
            ExportStage::Preparing => 0.02,
            ExportStage::MixingAudio => 0.06,
            ExportStage::Rendering => {
                let done = self.completed_frames() as f32;
                let total = self.total_frames().max(1) as f32;
                0.08 + 0.87 * (done / total).clamp(0.0, 1.0)
            }
            ExportStage::Finalizing => 0.97,
            ExportStage::Finished => 1.0,
        }
    }

    pub fn elapsed_sec(&self) -> f64 {
        self.started_at.elapsed().as_secs_f64()
    }

    pub fn render_fps(&self) -> f64 {
        let elapsed = self.elapsed_sec();
        let done = self.completed_frames();
        if elapsed > 0.15 && done > 0 {
            done as f64 / elapsed
        } else {
            0.0
        }
    }

    pub fn eta_sec(&self) -> Option<f64> {
        let fps = self.render_fps();
        let done = self.completed_frames();
        let total = self.total_frames();
        if fps > 0.1 && done > 0 && done < total {
            Some((total - done) as f64 / fps)
        } else {
            None
        }
    }

    pub fn outcome(&self) -> Option<ExportOutcome> {
        self.outcome.lock().ok().and_then(|g| g.clone())
    }

    pub fn finish(&self, outcome: ExportOutcome) {
        self.set_stage(ExportStage::Finished);
        if let Ok(mut guard) = self.outcome.lock() {
            *guard = Some(outcome);
        }
    }
}

fn new_command(program: &Path) -> Command {
    #[cfg(windows)]
    {
        let mut cmd = Command::new(program);
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd
    }
    #[cfg(not(windows))]
    {
        Command::new(program)
    }
}

/// Probes an explicit FFmpeg path or searches common installation locations.
pub fn detect_ffmpeg(custom_path: Option<&Path>) -> Option<FfmpegInfo> {
    if let Some(path) = custom_path {
        return probe_ffmpeg(path);
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    let bin_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };

    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join(bin_name));
    }
    candidates.push(PathBuf::from(bin_name));

    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        candidates.push(PathBuf::from("/usr/local/bin/ffmpeg"));
        candidates.push(PathBuf::from("/opt/local/bin/ffmpeg"));
    }
    #[cfg(target_os = "linux")]
    {
        candidates.push(PathBuf::from("/usr/bin/ffmpeg"));
        candidates.push(PathBuf::from("/usr/local/bin/ffmpeg"));
        candidates.push(PathBuf::from("/snap/bin/ffmpeg"));
    }
    #[cfg(windows)]
    {
        candidates.push(PathBuf::from(r"C:\ffmpeg\bin\ffmpeg.exe"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            candidates.push(
                PathBuf::from(local)
                    .join("Microsoft")
                    .join("WinGet")
                    .join("Links")
                    .join("ffmpeg.exe"),
            );
        }
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            candidates.push(
                PathBuf::from(profile)
                    .join("scoop")
                    .join("shims")
                    .join("ffmpeg.exe"),
            );
        }
        candidates.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\ffmpeg.exe"));
    }

    for candidate in candidates {
        if let Some(info) = probe_ffmpeg(&candidate) {
            return Some(info);
        }
    }
    None
}

pub fn probe_ffmpeg(path: &Path) -> Option<FfmpegInfo> {
    let output = new_command(path)
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let first_line = stdout.lines().next().unwrap_or("ffmpeg");
    let version = first_line
        .split_whitespace()
        .nth(2)
        .unwrap_or("unknown")
        .to_owned();
    Some(FfmpegInfo {
        path: path.to_owned(),
        version,
    })
}

pub fn ffmpeg_install_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "未检测到 FFmpeg。可在终端执行 `brew install ffmpeg`，或手动指定 ffmpeg 路径，也可直接选择「PNG 序列 + WAV」导出。"
    } else if cfg!(windows) {
        "未检测到 FFmpeg。可在终端执行 `winget install Gyan.FFmpeg` 后重启，或手动指定 ffmpeg.exe 路径，也可选择「PNG 序列 + WAV」导出。"
    } else {
        "未检测到 FFmpeg。可执行 `sudo apt install ffmpeg`（或对应发行版包管理器），或手动指定路径，也可选择「PNG 序列 + WAV」导出。"
    }
}

/// Builds the FFmpeg CLI arguments for streaming raw RGBA frames + WAV audio to `output`.
pub fn build_ffmpeg_args(config: &ExportConfig, audio_wav: &Path, output: &Path) -> Vec<String> {
    let mut args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pix_fmt".into(),
        "rgba".into(),
        "-s".into(),
        format!("{}x{}", config.width, config.height),
        "-r".into(),
        config.fps.to_string(),
        "-i".into(),
        "pipe:0".into(),
        "-i".into(),
        audio_wav.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-map".into(),
        "1:a:0".into(),
    ];

    match config.format {
        ExportFormat::Mp4H264 => {
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                config.quality.x264_preset().into(),
                "-crf".into(),
                config.quality.x264_crf().to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-color_primaries".into(),
                "bt709".into(),
                "-color_trc".into(),
                "bt709".into(),
                "-colorspace".into(),
                "bt709".into(),
                "-c:a".into(),
                "aac".into(),
                "-b:a".into(),
                format!("{}k", config.quality.aac_bitrate_kbps()),
                "-movflags".into(),
                "+faststart".into(),
            ]);
        }
        ExportFormat::MovProRes => {
            args.extend([
                "-c:v".into(),
                "prores_ks".into(),
                "-profile:v".into(),
                "2".into(),
                "-pix_fmt".into(),
                "yuv422p10le".into(),
                "-c:a".into(),
                "pcm_s16le".into(),
            ]);
        }
        ExportFormat::WebmVp9 => {
            args.extend([
                "-c:v".into(),
                "libvpx-vp9".into(),
                "-crf".into(),
                config.quality.vp9_crf().to_string(),
                "-b:v".into(),
                "0".into(),
                "-row-mt".into(),
                "1".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-c:a".into(),
                "libopus".into(),
                "-b:a".into(),
                "192k".into(),
            ]);
        }
        ExportFormat::PngSequenceWav => {}
    }

    args.push("-shortest".into());
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Runs the full offline chart confirmation video export synchronously (call on a worker thread).
pub fn export_video(
    chart: ChartData,
    audio: Arc<AudioData>,
    config: ExportConfig,
    output_path: PathBuf,
    progress: Arc<ExportProgress>,
) -> ExportOutcome {
    let outcome = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        export_video_inner(chart, audio, config, output_path, &progress)
    })) {
        Ok(Ok(summary)) => ExportOutcome::Completed(summary),
        Ok(Err(_)) if progress.is_cancelled() => ExportOutcome::Cancelled,
        Ok(Err(err)) => ExportOutcome::Failed(format!("{err:#}")),
        Err(payload) => ExportOutcome::Failed(format!(
            "视频导出线程异常终止：{}",
            panic_payload_message(payload.as_ref())
        )),
    };
    progress.finish(outcome.clone());
    outcome
}

fn panic_payload_message(payload: &(dyn std::any::Any + Send)) -> String {
    if let Some(msg) = payload.downcast_ref::<&str>() {
        (*msg).to_owned()
    } else if let Some(msg) = payload.downcast_ref::<String>() {
        msg.clone()
    } else {
        "未知内部错误".to_owned()
    }
}

fn export_video_inner(
    chart: ChartData,
    audio: Arc<AudioData>,
    config: ExportConfig,
    output_path: PathBuf,
    progress: &ExportProgress,
) -> Result<ExportSummary> {
    progress.set_stage(ExportStage::Preparing);
    let timeline = config.resolve_timeline(&chart, audio.duration_sec)?;
    progress
        .total_frames
        .store(timeline.total_frames, Ordering::Release);

    let renderer = VideoRenderer::new(chart.clone(), &config, timeline)?;
    if progress.is_cancelled() {
        bail!("导出已取消");
    }

    match config.format {
        ExportFormat::PngSequenceWav => export_png_sequence(
            &chart,
            &audio,
            &config,
            &timeline,
            &renderer,
            &output_path,
            progress,
        ),
        _ => export_with_ffmpeg(
            &chart,
            &audio,
            &config,
            &timeline,
            &renderer,
            &output_path,
            progress,
        ),
    }
}

fn export_png_sequence(
    chart: &ChartData,
    audio: &AudioData,
    config: &ExportConfig,
    timeline: &ResolvedTimeline,
    renderer: &VideoRenderer,
    output_dir: &Path,
    progress: &ExportProgress,
) -> Result<ExportSummary> {
    fs::create_dir_all(output_dir)
        .with_context(|| format!("无法创建帧序列输出目录 {}", output_dir.display()))?;

    progress.set_stage(ExportStage::MixingAudio);
    let wav_path = output_dir.join("audio_mix.wav");
    mix_audio_to_wav(
        chart,
        audio,
        config,
        timeline,
        &wav_path,
        &progress.cancelled,
    )?;
    if progress.is_cancelled() {
        bail!("导出已取消");
    }

    progress.set_stage(ExportStage::Rendering);
    let total = timeline.total_frames;
    let batch_size: u64 = if config.width >= 2000 { 8 } else { 16 };
    let mut total_bytes = fs::metadata(&wav_path).map_or(0, |m| m.len());

    let mut frame_idx = 0_u64;
    while frame_idx < total {
        if progress.is_cancelled() {
            bail!("导出已取消");
        }
        let end = (frame_idx + batch_size).min(total);
        let written: Result<Vec<u64>> = (frame_idx..end)
            .into_par_iter()
            .map(|idx| {
                if progress.is_cancelled() {
                    bail!("导出已取消");
                }
                let pixmap = renderer.render_frame(idx);
                let frame_path = output_dir.join(format!("frame_{:06}.png", idx + 1));
                pixmap
                    .save_png(&frame_path)
                    .with_context(|| format!("写入帧文件 {} 失败", frame_path.display()))?;
                let bytes = fs::metadata(&frame_path).map_or(0, |m| m.len());
                progress.completed_frames.fetch_add(1, Ordering::AcqRel);
                Ok(bytes)
            })
            .collect();
        for b in written? {
            total_bytes = total_bytes.saturating_add(b);
        }
        frame_idx = end;
    }

    progress.set_stage(ExportStage::Finalizing);
    let elapsed_sec = progress.elapsed_sec().max(1e-3);
    Ok(ExportSummary {
        output_path: output_dir.to_owned(),
        format: config.format,
        total_frames: total,
        output_bytes: total_bytes,
        elapsed_sec,
        average_fps: total as f64 / elapsed_sec,
    })
}

fn export_with_ffmpeg(
    chart: &ChartData,
    audio: &AudioData,
    config: &ExportConfig,
    timeline: &ResolvedTimeline,
    renderer: &VideoRenderer,
    output_path: &Path,
    progress: &ExportProgress,
) -> Result<ExportSummary> {
    let ffmpeg = detect_ffmpeg(config.ffmpeg_path.as_deref())
        .with_context(|| ffmpeg_install_hint().to_owned())?;

    if let Some(parent) = output_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)
            .with_context(|| format!("无法创建输出目录 {}", parent.display()))?;
    }

    let work_dir = tempdir().context("无法创建临时混音工作目录")?;
    let wav_path = work_dir.path().join("mix.wav");

    progress.set_stage(ExportStage::MixingAudio);
    mix_audio_to_wav(
        chart,
        audio,
        config,
        timeline,
        &wav_path,
        &progress.cancelled,
    )?;
    if progress.is_cancelled() {
        bail!("导出已取消");
    }

    // Write into a sibling temp file with matching extension, then replace atomically on success.
    let temp_output = sibling_temp_path(output_path, config.format.extension());
    let _cleanup = TempFileGuard::new(temp_output.clone());

    let args = build_ffmpeg_args(config, &wav_path, &temp_output);
    let mut child = new_command(&ffmpeg.path)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("无法启动 FFmpeg（{}）", ffmpeg.path.display()))?;

    let mut stderr_pipe = child.stderr.take();
    let stderr_handle = thread::spawn(move || {
        let mut buf = String::new();
        if let Some(ref mut pipe) = stderr_pipe {
            let _ = pipe.read_to_string(&mut buf);
        }
        buf
    });

    let stdin = child.stdin.take().context("无法打开 FFmpeg 输入管道")?;
    let mut writer = BufWriter::with_capacity(4 * 1024 * 1024, stdin);

    progress.set_stage(ExportStage::Rendering);
    let total = timeline.total_frames;
    let batch_size: u64 = if config.width >= 2000 { 8 } else { 16 };

    let mut frame_idx = 0_u64;
    let mut write_err: Option<anyhow::Error> = None;

    while frame_idx < total {
        if progress.is_cancelled() {
            break;
        }
        let end = (frame_idx + batch_size).min(total);
        let frames: Vec<_> = (frame_idx..end)
            .into_par_iter()
            .map(|idx| {
                if progress.is_cancelled() {
                    None
                } else {
                    Some(renderer.render_frame(idx))
                }
            })
            .collect();

        if progress.is_cancelled() {
            break;
        }

        for pixmap in frames.into_iter().flatten() {
            if let Err(err) = writer.write_all(pixmap.data()) {
                write_err = Some(anyhow::Error::from(err).context("向 FFmpeg 写入视频帧失败"));
                break;
            }
            progress.completed_frames.fetch_add(1, Ordering::AcqRel);
        }
        if write_err.is_some() {
            break;
        }
        frame_idx = end;
    }

    if progress.is_cancelled() {
        drop(writer);
        let _ = child.kill();
        let _ = child.wait();
        let _ = stderr_handle.join();
        bail!("导出已取消");
    }

    progress.set_stage(ExportStage::Finalizing);
    let flush_err = writer.flush().err();
    drop(writer);

    let status = child.wait().context("等待 FFmpeg 进程结束失败")?;
    let stderr_text = stderr_handle.join().unwrap_or_default();

    if !status.success() {
        let detail = stderr_text.trim();
        if detail.is_empty() {
            if let Some(err) = write_err {
                return Err(err);
            }
            bail!("FFmpeg 编码失败（退出码 {:?}）", status.code());
        } else {
            bail!("FFmpeg 编码失败：{detail}");
        }
    }
    if let Some(err) = write_err {
        return Err(err);
    }
    if let Some(err) = flush_err {
        return Err(anyhow::Error::from(err).context("刷新 FFmpeg 输出缓冲区失败"));
    }

    ensure!(temp_output.is_file(), "FFmpeg 未生成输出文件");
    replace_file(&temp_output, output_path)?;
    _cleanup.disarm();

    let output_bytes = fs::metadata(output_path).map_or(0, |m| m.len());
    let elapsed_sec = progress.elapsed_sec().max(1e-3);
    Ok(ExportSummary {
        output_path: output_path.to_owned(),
        format: config.format,
        total_frames: total,
        output_bytes,
        elapsed_sec,
        average_fps: total as f64 / elapsed_sec,
    })
}

fn sibling_temp_path(target: &Path, extension: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let name = format!(".arcade_export_{}_{nanos}.{extension}", std::process::id());
    target.with_file_name(name)
}

fn replace_file(temp: &Path, destination: &Path) -> Result<()> {
    #[cfg(windows)]
    if destination.exists() {
        fs::remove_file(destination)
            .with_context(|| format!("无法替换已有文件 {}", destination.display()))?;
    }
    fs::rename(temp, destination)
        .with_context(|| format!("无法将导出的视频移动到 {}", destination.display()))
}

struct TempFileGuard {
    path: PathBuf,
    armed: AtomicBool,
}

impl TempFileGuard {
    fn new(path: PathBuf) -> Self {
        Self {
            path,
            armed: AtomicBool::new(true),
        }
    }

    fn disarm(&self) {
        self.armed.store(false, Ordering::Relaxed);
    }
}

impl Drop for TempFileGuard {
    fn drop(&mut self) {
        if self.armed.load(Ordering::Relaxed) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Reveals the exported file or folder in Finder / Explorer / file manager.
pub fn reveal_in_file_manager(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("open");
        if path.is_dir() {
            cmd.arg(path);
        } else {
            cmd.arg("-R").arg(path);
        }
        cmd.spawn().context("无法打开访达")?;
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("explorer");
        if path.is_dir() {
            cmd.arg(path);
        } else {
            cmd.arg(format!("/select,{}", path.display()));
        }
        cmd.spawn().context("无法打开文件资源管理器")?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .context("无法打开文件管理器")?;
    }
    Ok(())
}

/// Opens the exported video file with the operating system's default media player.
pub fn open_media_file(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .context("无法打开导出的视频")?;
    }
    #[cfg(windows)]
    {
        let mut cmd = Command::new("cmd");
        cmd.creation_flags(CREATE_NO_WINDOW);
        cmd.args(["/C", "start", ""]).arg(path);
        cmd.spawn().context("无法打开导出的视频")?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .context("无法打开导出的视频")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::{decode, synth::practice_wav},
        export::config::ExportRange,
        model::Note,
    };

    #[test]
    fn png_sequence_export_writes_frames_and_wav_without_ffmpeg() {
        let mut chart = ChartData::default();
        chart.metadata.title = "帧序列导出测试".into();
        chart.notes = vec![Note::tap(1, 0, 960), Note::hold(2, 3, 960, 960)];
        let audio = decode(practice_wav(), "wav").unwrap();

        let mut cfg = ExportConfig::for_chart(&chart);
        cfg.width = 320;
        cfg.height = 240;
        cfg.fps = 24;
        cfg.format = ExportFormat::PngSequenceWav;
        cfg.range = ExportRange::Custom {
            start_sec: 0.0,
            end_sec: 0.5,
        };
        cfg.lead_in = false;
        cfg.tail_sec = 0.0;

        let dir = tempdir().unwrap();
        let out_dir = dir.path().join("frames_out");
        let progress = ExportProgress::new(12);
        let outcome = export_video(chart, audio, cfg, out_dir.clone(), progress);
        let ExportOutcome::Completed(summary) = outcome else {
            panic!("expected completed PNG sequence export, got {outcome:?}");
        };
        assert_eq!(summary.total_frames, 12);
        assert!(out_dir.join("audio_mix.wav").is_file());
        assert!(out_dir.join("frame_000001.png").is_file());
        assert!(out_dir.join("frame_000012.png").is_file());
        assert!(summary.output_bytes > 1024);
    }

    #[test]
    fn builds_bt709_faststart_args_for_mp4() {
        let chart = ChartData::default();
        let cfg = ExportConfig::for_chart(&chart);
        let args = build_ffmpeg_args(&cfg, Path::new("/tmp/a.wav"), Path::new("/tmp/out.mp4"));
        assert!(args.contains(&"libx264".to_owned()));
        assert!(args.contains(&"yuv420p".to_owned()));
        assert!(args.contains(&"bt709".to_owned()));
        assert!(args.contains(&"+faststart".to_owned()));
    }

    #[test]
    fn mp4_end_to_end_when_ffmpeg_is_installed() {
        if detect_ffmpeg(None).is_none() {
            return;
        }
        let mut chart = ChartData::default();
        chart.metadata.title = "MP4 端到端测试".into();
        chart.notes = vec![
            Note::tap(1, 0, 960),
            Note::tap(2, 4, 960),
            Note::hold(3, 2, 1440, 960),
        ];
        let audio = decode(practice_wav(), "wav").unwrap();
        let mut cfg = ExportConfig::for_chart(&chart);
        cfg.width = 640;
        cfg.height = 360;
        cfg.fps = 30;
        cfg.range = ExportRange::Custom {
            start_sec: 0.0,
            end_sec: 1.0,
        };
        cfg.tail_sec = 0.2;

        let dir = tempdir().unwrap();
        let out_mp4 = dir.path().join("confirm.mp4");
        let progress = ExportProgress::new(36);
        let outcome = export_video(chart, audio, cfg, out_mp4.clone(), progress);
        let ExportOutcome::Completed(summary) = outcome else {
            panic!("expected completed MP4 export, got {outcome:?}");
        };
        assert!(out_mp4.is_file());
        assert!(summary.output_bytes > 4096);
        // Verify MP4 magic header (`ftyp`)
        let header = fs::read(&out_mp4).unwrap();
        assert_eq!(&header[4..8], b"ftyp");
    }
}
