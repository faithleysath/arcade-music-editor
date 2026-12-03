use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::Path;

use anyhow::{Context, Result};
use tempfile::Builder;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use crate::model::ChartData;

const CHART_FILENAME: &str = "chart.json";

#[derive(Clone, Debug, PartialEq)]
pub struct Project {
    pub chart: ChartData,
    pub audio: Vec<u8>,
}

impl Project {
    pub fn read(path: &Path) -> Result<Self> {
        let file = File::open(path).with_context(|| format!("无法打开工程 {}", path.display()))?;
        let mut archive = ZipArchive::new(BufReader::new(file)).context("无法读取工程 ZIP 目录")?;
        let entry = archive
            .by_name(CHART_FILENAME)
            .context("无法读取 chart.json")?;
        let chart: ChartData =
            serde_json::from_reader(BufReader::new(entry)).context("无法解析 chart.json")?;
        chart.validate()?;

        let name = &chart.metadata.audio_filename;
        let mut entry = archive
            .by_name(name)
            .with_context(|| format!("无法打开工程音频 {name}"))?;
        let mut audio = Vec::new();
        entry
            .read_to_end(&mut audio)
            .with_context(|| format!("无法读取工程音频 {name}"))?;
        Ok(Self { chart, audio })
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        Self::save_parts(path, &self.chart, &self.audio)
    }

    pub fn save_parts(path: &Path, chart: &ChartData, audio: &[u8]) -> Result<()> {
        // Archive-only clients may carry opaque audio. Check the playable extent
        // when decoded audio is available; the editor supplies its existing PCM duration.
        #[cfg(feature = "audio")]
        let duration = (!chart.notes.is_empty())
            .then(|| {
                crate::audio::decode(audio, &chart.metadata.audio_filename.to_ascii_lowercase())
                    .ok()
                    .map(|a| a.duration_sec)
            })
            .flatten();
        #[cfg(not(feature = "audio"))]
        let duration = None;
        Self::write_parts(path, chart, audio, duration)
    }

    pub(crate) fn write_parts(
        path: &Path,
        chart: &ChartData,
        audio: &[u8],
        duration: Option<f64>,
    ) -> Result<()> {
        chart.validate()?;
        if let Some(end) = duration
            && let Some(note) = crate::model::NoteIndex::new(chart).past_end(end).next()
        {
            anyhow::bail!("{}", note.boundary_message(end));
        }
        let chart_json = serde_json::to_vec_pretty(chart).context("无法序列化 chart.json")?;
        let directory = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let mut temporary = Builder::new()
            .prefix(".")
            .suffix(".arcproj.tmp")
            .tempfile_in(directory)
            .with_context(|| format!("无法在 {} 创建临时工程文件", directory.display()))?;
        let mut archive = ZipWriter::new(temporary.as_file_mut());
        let entries = [
            (
                CHART_FILENAME,
                chart_json.as_slice(),
                CompressionMethod::Deflated,
            ),
            (
                chart.metadata.audio_filename.as_str(),
                audio,
                CompressionMethod::Stored,
            ),
        ];
        for (name, bytes, compression) in entries {
            let options = SimpleFileOptions::default()
                .compression_method(compression)
                .large_file(bytes.len() as u64 >= u64::from(u32::MAX));
            archive
                .start_file(name, options)
                .with_context(|| format!("无法创建 ZIP 条目 {name}"))?;
            archive
                .write_all(bytes)
                .with_context(|| format!("无法写入 ZIP 条目 {name}"))?;
        }
        archive
            .finish()
            .context("无法完成工程 ZIP 目录")?
            .sync_all()
            .context("临时工程文件写盘失败")?;
        temporary
            .persist(path)
            .map_err(|error| error.error)
            .with_context(|| format!("无法替换工程 {}", path.display()))?;
        #[cfg(unix)]
        File::open(directory)
            .and_then(|dir| dir.sync_all())
            .with_context(|| format!("工程 {} 已保存，但目录写盘失败", path.display()))?;
        Ok(())
    }
}
