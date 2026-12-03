use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::sync::Barrier;
use std::thread;

use anyhow::Result;
use serde_json::Value;
use tempfile::tempdir;
use zip::{CompressionMethod, ZipArchive, ZipWriter, write::SimpleFileOptions};

use super::Project;
use crate::model::{BpmEvent, ChartData, Note, TimeSignatureEvent};

fn sample_project() -> Project {
    let mut chart = ChartData::default();
    chart.metadata.title = "星图 🎵".into();
    chart.metadata.audio_filename = "audio.FLAC".into();
    chart.settings.key_count = 6;
    chart.settings.offset_ms = -123.45678901234567;
    chart.bpm_events.push(BpmEvent {
        tick: 3840,
        bpm: 137.25,
    });
    chart.time_signature_events.push(TimeSignatureEvent {
        tick: 7680,
        numerator: 6,
        denominator: 8,
    });
    chart.notes = vec![Note::tap(1, 0, 1920), Note::hold(2, 5, 1920, 3840)];
    Project {
        chart,
        audio: (0..=u8::MAX).cycle().take(65_537).collect(),
    }
}

#[test]
fn round_trip_preserves_chart_and_audio_in_the_specified_zip_layout() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("星图.arcproj");
    let original = sample_project();
    original.save(&path)?;
    assert_eq!(Project::read(&path)?, original);

    let mut archive = ZipArchive::new(File::open(&path)?)?;
    assert_eq!(archive.len(), 2);
    let chart = archive.by_name("chart.json")?;
    assert_eq!(chart.compression(), CompressionMethod::Deflated);
    let json: Value = serde_json::from_reader(chart)?;
    assert_eq!(json["metadata"]["audio_filename"], "audio.FLAC");
    assert!(json["notes"][0].get("duration_ticks").is_none());
    assert_eq!(json["notes"][1]["duration_ticks"], 3840);
    let audio = archive.by_name("audio.FLAC")?;
    assert_eq!(audio.compression(), CompressionMethod::Stored);
    assert_eq!(audio.compressed_size(), original.audio.len() as u64);
    Ok(())
}

fn write_archive_with_wav(path: &Path, chart: &ChartData) -> Result<()> {
    let mut archive = ZipWriter::new(File::create(path)?);
    let options = SimpleFileOptions::default();
    archive.start_file(
        "chart.json",
        options.compression_method(CompressionMethod::Deflated),
    )?;
    serde_json::to_writer(&mut archive, chart)?;
    archive.start_file(
        "audio.wav",
        options.compression_method(CompressionMethod::Stored),
    )?;
    archive.write_all(b"embedded audio")?;
    archive.finish()?;
    Ok(())
}

#[test]
fn read_requires_the_referenced_audio_and_a_valid_chart() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("invalid.arcproj");
    let mut chart = sample_project().chart;
    write_archive_with_wav(&path, &chart)?;
    assert!(
        Project::read(&path)
            .unwrap_err()
            .to_string()
            .contains("audio.FLAC")
    );

    chart.metadata.audio_filename = "audio.wav".into();
    chart.settings.key_count = 7;
    write_archive_with_wav(&path, &chart)?;
    assert!(Project::read(&path).is_err());
    Ok(())
}

#[test]
fn invalid_save_preserves_the_previous_archive() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("existing.arcproj");
    let mut project = sample_project();
    project.save(&path)?;
    let previous = fs::read(&path)?;
    project.chart.settings.key_count = 7;
    assert!(project.save(&path).is_err());
    assert_eq!(fs::read(&path)?, previous);
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn failed_rename_cleans_up_its_temporary_file() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("existing.arcproj");
    fs::create_dir(&path)?;
    let sentinel = path.join("original");
    fs::write(&sentinel, b"keep")?;
    let error = sample_project().save(&path).unwrap_err();
    assert!(error.to_string().contains("existing.arcproj"));
    assert_eq!(fs::read(sentinel)?, b"keep");
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn readers_see_whole_projects_during_concurrent_saves() -> Result<()> {
    let dir = tempdir()?;
    let path = dir.path().join("shared.arcproj");
    let revisions: Vec<_> = (0..=4_u8)
        .map(|number| {
            let mut chart = ChartData::default();
            chart.metadata.title = format!("revision {number}");
            Project {
                chart,
                audio: vec![number; 128 * 1024],
            }
        })
        .collect();
    revisions[0].save(&path)?;

    let start = Barrier::new(revisions.len());
    thread::scope(|scope| -> Result<()> {
        for project in &revisions[1..] {
            let (path, start) = (&path, &start);
            scope.spawn(move || {
                start.wait();
                #[cfg(unix)]
                project.save(path).unwrap();
                #[cfg(not(unix))]
                if let Err(err) = project.save(path) {
                    // Windows rejects MoveFileExW over a concurrently open destination with
                    // ERROR_ACCESS_DENIED; temporary cleanup must still leave intact revisions.
                    let is_sharing_denied = err
                        .chain()
                        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
                        .any(|io| io.kind() == std::io::ErrorKind::PermissionDenied);
                    assert!(
                        is_sharing_denied,
                        "unexpected concurrent save error: {err:#}"
                    );
                }
            });
        }
        start.wait();
        for _ in 0..12 {
            assert!(revisions.contains(&Project::read(&path)?));
        }
        Ok(())
    })?;
    #[cfg(unix)]
    assert!(revisions[1..].contains(&Project::read(&path)?));
    #[cfg(not(unix))]
    assert!(revisions.contains(&Project::read(&path)?));
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}
