use crate::model::{ChartData, RadialTiming};
use anyhow::{Result, ensure};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4H264,
    MovProRes,
    WebmVp9,
    PngSequenceWav,
}

impl ExportFormat {
    pub const ALL: [Self; 4] = [
        Self::Mp4H264,
        Self::MovProRes,
        Self::WebmVp9,
        Self::PngSequenceWav,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Mp4H264 => "MP4 (H.264)",
            Self::MovProRes => "MOV (ProRes)",
            Self::WebmVp9 => "WebM (VP9)",
            Self::PngSequenceWav => "PNG 序列 + WAV",
        }
    }

    pub fn short_codec(self) -> &'static str {
        match self {
            Self::Mp4H264 => "MP4 · H.264 / AAC",
            Self::MovProRes => "MOV · ProRes 422 / PCM",
            Self::WebmVp9 => "WebM · VP9 / Opus",
            Self::PngSequenceWav => "PNG 序列 + 16-bit WAV",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Mp4H264 => "mp4",
            Self::MovProRes => "mov",
            Self::WebmVp9 => "webm",
            Self::PngSequenceWav => "",
        }
    }

    pub fn requires_ffmpeg(self) -> bool {
        !matches!(self, Self::PngSequenceWav)
    }

    pub fn uses_quality_preset(self) -> bool {
        matches!(self, Self::Mp4H264 | Self::WebmVp9)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportPreset {
    Landscape1080p60,
    Landscape720p60,
    Landscape2K60,
    Square1080p60,
    Vertical1080p60,
}

impl ExportPreset {
    pub const ALL: [Self; 5] = [
        Self::Landscape1080p60,
        Self::Landscape720p60,
        Self::Landscape2K60,
        Self::Square1080p60,
        Self::Vertical1080p60,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Landscape1080p60 => "1080p 60fps",
            Self::Landscape720p60 => "720p 60fps",
            Self::Landscape2K60 => "2K 60fps",
            Self::Square1080p60 => "1:1 方形",
            Self::Vertical1080p60 => "9:16 竖屏",
        }
    }

    pub fn dimensions(self) -> (u32, u32) {
        match self {
            Self::Landscape1080p60 => (1920, 1080),
            Self::Landscape720p60 => (1280, 720),
            Self::Landscape2K60 => (2560, 1440),
            Self::Square1080p60 => (1080, 1080),
            Self::Vertical1080p60 => (1080, 1920),
        }
    }

    pub fn fps(self) -> u32 {
        60
    }

    pub fn quality(self) -> QualityPreset {
        match self {
            Self::Landscape2K60 => QualityPreset::High,
            Self::Landscape720p60 => QualityPreset::Standard,
            _ => QualityPreset::Standard,
        }
    }

    pub fn matching(width: u32, height: u32, fps: u32) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|p| p.dimensions() == (width, height) && p.fps() == fps)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QualityPreset {
    High,
    Standard,
    Compact,
}

impl QualityPreset {
    pub const ALL: [Self; 3] = [Self::High, Self::Standard, Self::Compact];

    pub fn label(self) -> &'static str {
        match self {
            Self::High => "高质量",
            Self::Standard => "标准",
            Self::Compact => "高压缩",
        }
    }

    pub fn x264_crf(self) -> u8 {
        match self {
            Self::High => 16,
            Self::Standard => 20,
            Self::Compact => 24,
        }
    }

    pub fn x264_preset(self) -> &'static str {
        match self {
            Self::High => "medium",
            Self::Standard => "fast",
            Self::Compact => "veryfast",
        }
    }

    pub fn vp9_crf(self) -> u8 {
        match self {
            Self::High => 24,
            Self::Standard => 30,
            Self::Compact => 36,
        }
    }

    pub fn aac_bitrate_kbps(self) -> u32 {
        match self {
            Self::High => 320,
            Self::Standard => 256,
            Self::Compact => 192,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ExportRange {
    FullSong,
    LoopRegion(f64, f64),
    Custom { start_sec: f64, end_sec: f64 },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExportConfig {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub format: ExportFormat,
    pub quality: QualityPreset,
    pub range: ExportRange,
    pub note_speed: f32,
    pub show_hud: bool,
    pub lead_in: bool,
    pub tail_sec: f64,
    pub include_hitsound: bool,
    pub include_metronome: bool,
    pub bgm_gain: f32,
    pub hitsound_gain: f32,
    pub sample_rate: u32,
    pub ffmpeg_path: Option<PathBuf>,
}

impl ExportConfig {
    pub fn for_chart(chart: &ChartData) -> Self {
        Self {
            width: 1920,
            height: 1080,
            fps: 60,
            format: ExportFormat::Mp4H264,
            quality: QualityPreset::Standard,
            range: ExportRange::FullSong,
            note_speed: chart.settings.default_note_speed,
            show_hud: true,
            lead_in: true,
            tail_sec: 0.6,
            include_hitsound: true,
            include_metronome: false,
            bgm_gain: 1.0,
            hitsound_gain: 1.0,
            sample_rate: 48_000,
            ffmpeg_path: None,
        }
    }

    pub fn apply_preset(&mut self, preset: ExportPreset) {
        let (w, h) = preset.dimensions();
        self.width = w;
        self.height = h;
        self.fps = preset.fps();
        self.quality = preset.quality();
    }

    pub fn validate(&self, audio_duration_sec: f64) -> Result<()> {
        ensure!(
            audio_duration_sec.is_finite() && audio_duration_sec > 0.0,
            "音频时长无效，无法导出视频"
        );
        ensure!(
            (320..=3840).contains(&self.width) && (240..=2160).contains(&self.height),
            "分辨率须在 320×240 到 3840×2160 之间"
        );
        ensure!(
            self.width.is_multiple_of(2) && self.height.is_multiple_of(2),
            "视频宽高必须为偶数（YUV420 编码要求）"
        );
        ensure!(
            matches!(self.fps, 24 | 30 | 60 | 120),
            "帧率须为 24、30、60 或 120 fps"
        );
        ensure!(
            (1.0..=10.0).contains(&self.note_speed) && self.note_speed.is_finite(),
            "导出流速须在 1.0–10.0 之间"
        );
        ensure!(
            self.tail_sec.is_finite() && (0.0..=5.0).contains(&self.tail_sec),
            "曲尾余韵须在 0–5 秒之间"
        );
        ensure!(
            self.bgm_gain.is_finite() && (0.0..=2.0).contains(&self.bgm_gain),
            "音乐音量须在 0%–200% 之间"
        );
        ensure!(
            self.hitsound_gain.is_finite() && (0.0..=2.0).contains(&self.hitsound_gain),
            "打击音音量须在 0%–200% 之间"
        );
        ensure!(
            matches!(self.sample_rate, 44_100 | 48_000),
            "输出采样率须为 44100 或 48000 Hz"
        );
        match self.range {
            ExportRange::FullSong => {}
            ExportRange::LoopRegion(a, b)
            | ExportRange::Custom {
                start_sec: a,
                end_sec: b,
            } => {
                ensure!(
                    a.is_finite() && b.is_finite() && a >= 0.0 && b > a,
                    "导出区间无效：出点必须晚于入点"
                );
                ensure!(a < audio_duration_sec, "导出入点超出音频时长");
            }
        }
        Ok(())
    }

    pub fn resolve_timeline(
        &self,
        chart: &ChartData,
        audio_duration_sec: f64,
    ) -> Result<ResolvedTimeline> {
        self.validate(audio_duration_sec)?;
        let (song_start, song_end) = match self.range {
            ExportRange::FullSong => (0.0, audio_duration_sec),
            ExportRange::LoopRegion(a, b)
            | ExportRange::Custom {
                start_sec: a,
                end_sec: b,
            } => {
                let start = a.clamp(0.0, audio_duration_sec);
                let end = b.clamp(start, audio_duration_sec);
                ensure!(end > start, "导出区间长度必须大于 0");
                (start, end)
            }
        };

        let timing = RadialTiming::new(chart.settings.key_count, self.note_speed);
        let tempo = chart.tempo_map();
        let lead_in_sec = if self.lead_in {
            let earliest_in_range = chart
                .notes
                .iter()
                .map(|n| tempo.tick_to_sec(n.start_tick))
                .filter(|&t| t >= song_start && t < song_end)
                .reduce(f64::min);
            match earliest_in_range {
                Some(first) => (song_start - (first - timing.approach)).max(0.0),
                None => 0.0,
            }
        } else {
            0.0
        };

        let video_start_sec = song_start - lead_in_sec;
        let tail = self.tail_sec.max(if self.range == ExportRange::FullSong {
            timing.afterglow
        } else {
            0.0
        });
        let video_end_sec = song_end + tail;
        let duration_sec = (video_end_sec - video_start_sec).max(1.0 / f64::from(self.fps));
        let total_frames = ((duration_sec * f64::from(self.fps)).ceil() as u64).max(1);

        Ok(ResolvedTimeline {
            song_start_sec: song_start,
            song_end_sec: song_end,
            video_start_sec,
            video_end_sec,
            duration_sec,
            total_frames,
            fps: self.fps,
            audio_duration_sec,
        })
    }

    /// Rough Premiere-style size estimate to help users pick quality & resolution.
    pub fn estimate_size_bytes(&self, timeline: &ResolvedTimeline) -> u64 {
        let pixels = f64::from(self.width) * f64::from(self.height);
        let pixel_scale = pixels / (1920.0 * 1080.0);
        let fps_scale = (f64::from(self.fps) / 60.0).powf(0.75);
        let duration = timeline.duration_sec;

        match self.format {
            ExportFormat::Mp4H264 => {
                // Dark vector arcade playfields compress very efficiently with x264.
                let base_video_kbps = match self.quality {
                    QualityPreset::High => 5_800.0,
                    QualityPreset::Standard => 3_200.0,
                    QualityPreset::Compact => 1_700.0,
                };
                let video_kbps = base_video_kbps * pixel_scale * fps_scale;
                let audio_kbps = f64::from(self.quality.aac_bitrate_kbps());
                ((video_kbps + audio_kbps) * 1000.0 / 8.0 * duration) as u64
            }
            ExportFormat::WebmVp9 => {
                let base_video_kbps = match self.quality {
                    QualityPreset::High => 4_200.0,
                    QualityPreset::Standard => 2_400.0,
                    QualityPreset::Compact => 1_300.0,
                };
                let video_kbps = base_video_kbps * pixel_scale * fps_scale;
                ((video_kbps + 192.0) * 1000.0 / 8.0 * duration) as u64
            }
            ExportFormat::MovProRes => {
                // ProRes 422 Standard ~147 Mbps at 1080p60 (scaled by pixels & fps)
                let video_kbps = 95_000.0 * pixel_scale * (f64::from(self.fps) / 60.0);
                let audio_kbps = f64::from(self.sample_rate) * 32.0 / 1000.0;
                ((video_kbps + audio_kbps) * 1000.0 / 8.0 * duration) as u64
            }
            ExportFormat::PngSequenceWav => {
                // Dark vector PNGs average ~70 KB at 1080p
                let bytes_per_frame = 75_000.0 * pixel_scale;
                let wav_bytes = duration * f64::from(self.sample_rate) * 4.0 + 44.0;
                (timeline.total_frames as f64 * bytes_per_frame + wav_bytes) as u64
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ResolvedTimeline {
    pub song_start_sec: f64,
    pub song_end_sec: f64,
    pub video_start_sec: f64,
    pub video_end_sec: f64,
    pub duration_sec: f64,
    pub total_frames: u64,
    pub fps: u32,
    pub audio_duration_sec: f64,
}

impl ResolvedTimeline {
    pub fn frame_time(&self, frame_index: u64) -> f64 {
        self.video_start_sec + frame_index as f64 / f64::from(self.fps)
    }

    pub fn is_finished_at(&self, now: f64) -> bool {
        now >= self.song_end_sec
    }
}

pub fn suggested_export_name(title: &str, format: ExportFormat) -> String {
    let title = title.trim();
    let title = if title.is_empty() { "未命名" } else { title };
    let clean = title.replace(
        |c: char| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        },
        "_",
    );
    match format {
        ExportFormat::PngSequenceWav => format!("{clean}-谱面确认-帧序列"),
        _ => format!("{clean}-谱面确认.{}", format.extension()),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Note;

    #[test]
    fn resolves_lead_in_and_tail_for_early_notes() {
        let mut chart = ChartData::default();
        chart.notes.push(Note::tap(1, 0, 0)); // at t = 0.0s
        let cfg = ExportConfig::for_chart(&chart);
        let timeline = cfg.resolve_timeline(&chart, 16.0).unwrap();
        let timing = RadialTiming::new(8, cfg.note_speed);
        assert!((timeline.video_start_sec - (-timing.approach)).abs() < 1e-9);
        assert!((timeline.video_end_sec - 16.6).abs() < 1e-9);
        assert!(timeline.total_frames >= 996);
    }

    #[test]
    fn rejects_odd_dimensions_and_inverted_ranges() {
        let chart = ChartData::default();
        let mut cfg = ExportConfig::for_chart(&chart);
        cfg.width = 1921;
        assert!(cfg.validate(16.0).is_err());

        cfg.width = 1920;
        cfg.range = ExportRange::Custom {
            start_sec: 8.0,
            end_sec: 5.0,
        };
        assert!(cfg.validate(16.0).is_err());
    }

    #[test]
    fn suggests_safe_filenames_for_each_format() {
        assert_eq!(
            suggested_export_name("作品/第一版", ExportFormat::Mp4H264),
            "作品_第一版-谱面确认.mp4"
        );
        assert_eq!(
            suggested_export_name("  ", ExportFormat::PngSequenceWav),
            "未命名-谱面确认-帧序列"
        );
    }
}
