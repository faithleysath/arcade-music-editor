use super::config::{ExportConfig, ResolvedTimeline};
use crate::{
    audio::{AudioData, synth::Sounds},
    model::{ChartData, beat_ticks},
};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{BufWriter, Write},
    path::Path,
    sync::atomic::{AtomicBool, Ordering},
};

/// Mixes the song PCM, arcade hitsounds, and optional metronome across the resolved
/// video timeline into a 16-bit stereo PCM WAV file synchronized with frame timestamps.
pub fn mix_audio_to_wav(
    chart: &ChartData,
    audio: &AudioData,
    config: &ExportConfig,
    timeline: &ResolvedTimeline,
    output_path: &Path,
    cancelled: &AtomicBool,
) -> Result<usize> {
    let mixed = render_mixed_stereo(chart, audio, config, timeline, cancelled)?;
    write_stereo_wav(output_path, config.sample_rate, &mixed)?;
    Ok(mixed.len() / 2)
}

/// Renders interleaved stereo f32 samples at `config.sample_rate` covering
/// `[timeline.video_start_sec, timeline.video_start_sec + total_frames / fps)`.
pub fn render_mixed_stereo(
    chart: &ChartData,
    audio: &AudioData,
    config: &ExportConfig,
    timeline: &ResolvedTimeline,
    cancelled: &AtomicBool,
) -> Result<Vec<f32>> {
    let out_rate = f64::from(config.sample_rate);
    let exact_duration = timeline.total_frames as f64 / f64::from(timeline.fps);
    let total_samples = ((exact_duration * out_rate).round() as usize).max(1);

    let mut buffer = vec![0.0_f32; total_samples * 2];
    let src_rate = f64::from(audio.sample_rate.max(1));
    let (src_stereo, _) = audio.pcm.as_chunks::<2>();
    let src_frames = src_stereo.len();

    // 1. Resample & place song audio within [song_start_sec, song_end_sec).
    if config.bgm_gain > 0.0 && src_frames > 0 {
        let fade_sec = 0.003_f64;
        let fade_in = timeline.song_start_sec > 0.0;
        let fade_out = timeline.song_end_sec < audio.duration_sec - 1e-4;
        let start_idx = (((timeline.song_start_sec - timeline.video_start_sec) * out_rate).floor()
            as isize)
            .max(0) as usize;
        let end_idx = (((timeline.song_end_sec - timeline.video_start_sec) * out_rate).ceil()
            as isize)
            .clamp(0, total_samples as isize) as usize;

        for i in start_idx..end_idx {
            if i.is_multiple_of(16_384) && cancelled.load(Ordering::Relaxed) {
                anyhow::bail!("导出已取消");
            }
            let t = timeline.video_start_sec + i as f64 / out_rate;
            if t < timeline.song_start_sec || t >= timeline.song_end_sec {
                continue;
            }
            let pos = t * src_rate;
            if pos < 0.0 || pos >= src_frames as f64 {
                continue;
            }
            let idx = pos as usize;
            let frac = (pos - idx as f64) as f32;
            let a = src_stereo[idx];
            let b = src_stereo[(idx + 1).min(src_frames - 1)];
            let mut env = config.bgm_gain;
            if fade_in && t - timeline.song_start_sec < fade_sec {
                env *= ((t - timeline.song_start_sec) / fade_sec).clamp(0.0, 1.0) as f32;
            }
            if fade_out && timeline.song_end_sec - t < fade_sec {
                env *= ((timeline.song_end_sec - t) / fade_sec).clamp(0.0, 1.0) as f32;
            }
            buffer[i * 2] = (a[0] * (1.0 - frac) + b[0] * frac) * env;
            buffer[i * 2 + 1] = (a[1] * (1.0 - frac) + b[1] * frac) * env;
        }
    }

    if cancelled.load(Ordering::Relaxed) {
        anyhow::bail!("导出已取消");
    }

    let sounds = Sounds::new(config.sample_rate);
    let tempo = chart.tempo_map();

    // 2. Mix hitsounds at exact note start times, matching engine.rs chord accent math.
    if config.include_hitsound && config.hitsound_gain > 0.0 {
        let hit_wave = if chart.settings.key_count == 6 {
            &sounds.cube_hit
        } else {
            &sounds.hit
        };
        let mut onset_samples: Vec<usize> = chart
            .notes
            .iter()
            .filter_map(|note| {
                let sec = tempo.tick_to_sec(note.start_tick);
                if sec >= timeline.song_start_sec && sec < timeline.song_end_sec {
                    let sample = ((sec - timeline.video_start_sec) * out_rate).round() as isize;
                    (sample >= 0 && (sample as usize) < total_samples).then_some(sample as usize)
                } else {
                    None
                }
            })
            .collect();
        onset_samples.sort_unstable();

        let mut i = 0;
        while i < onset_samples.len() {
            let sample_pos = onset_samples[i];
            let mut heads = 1usize;
            while i + heads < onset_samples.len() && onset_samples[i + heads] == sample_pos {
                heads += 1;
            }
            let gain = (1.0 + 0.22 * (heads - 1).min(3) as f32) * config.hitsound_gain;
            mix_mono_into_stereo(&mut buffer, sample_pos, hit_wave, gain);
            i += heads;
        }
    }

    // 3. Mix optional metronome ticks following chart time signature events.
    if config.include_metronome {
        let max_tick = tempo.sec_to_tick_f64(timeline.song_end_sec).ceil() as i64;
        for (idx, sig) in chart.time_signature_events.iter().enumerate() {
            let sig_start = sig.tick;
            let sig_end = chart
                .time_signature_events
                .get(idx + 1)
                .map_or(max_tick.saturating_add(1), |next| next.tick);
            let step = beat_ticks(sig.denominator).max(1);
            let numerator = i64::from(sig.numerator.max(1));

            let mut beat_index = 0_i64;
            let mut tick = sig_start;
            while tick < sig_end && tick <= max_tick {
                let sec = tempo.tick_to_sec(tick);
                if sec >= timeline.song_end_sec {
                    break;
                }
                if sec >= timeline.song_start_sec {
                    let sample = ((sec - timeline.video_start_sec) * out_rate).round() as isize;
                    if sample >= 0 && (sample as usize) < total_samples {
                        let wave = if beat_index % numerator == 0 {
                            &sounds.strong
                        } else {
                            &sounds.weak
                        };
                        mix_mono_into_stereo(&mut buffer, sample as usize, wave, 1.0);
                    }
                }
                beat_index += 1;
                match tick.checked_add(step) {
                    Some(next) => tick = next,
                    None => break,
                }
            }
        }
    }

    // 4. Hard-bound output samples to [-1.0, 1.0] identically to the live engine.
    for sample in &mut buffer {
        *sample = sample.clamp(-1.0, 1.0);
    }

    Ok(buffer)
}

fn mix_mono_into_stereo(stereo: &mut [f32], start_frame: usize, mono: &[f32], gain: f32) {
    let total_frames = stereo.len() / 2;
    let count = mono.len().min(total_frames.saturating_sub(start_frame));
    for (offset, &sample) in mono[..count].iter().enumerate() {
        let idx = (start_frame + offset) * 2;
        let scaled = sample * gain;
        stereo[idx] += scaled;
        stereo[idx + 1] += scaled;
    }
}

pub fn write_stereo_wav(path: &Path, sample_rate: u32, stereo: &[f32]) -> Result<()> {
    ensure!(
        stereo.len().is_multiple_of(2),
        "立体声 PCM 采样数必须为偶数"
    );
    let data_bytes = stereo.len() * 2;
    ensure!(
        u32::try_from(data_bytes + 36).is_ok(),
        "混音音频超过标准 WAV 4GB 限制"
    );
    let data_size = data_bytes as u32;
    let riff_size = 36 + data_size;
    let byte_rate = sample_rate * 4;

    let file =
        File::create(path).with_context(|| format!("无法创建临时音频文件 {}", path.display()))?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    writer.write_all(b"RIFF")?;
    writer.write_all(&riff_size.to_le_bytes())?;
    writer.write_all(b"WAVEfmt ")?;
    writer.write_all(&16_u32.to_le_bytes())?; // PCM chunk size
    writer.write_all(&1_u16.to_le_bytes())?; // PCM format
    writer.write_all(&2_u16.to_le_bytes())?; // stereo
    writer.write_all(&sample_rate.to_le_bytes())?;
    writer.write_all(&byte_rate.to_le_bytes())?;
    writer.write_all(&4_u16.to_le_bytes())?; // block align (2ch * 16-bit)
    writer.write_all(&16_u16.to_le_bytes())?; // bits per sample
    writer.write_all(b"data")?;
    writer.write_all(&data_size.to_le_bytes())?;

    for &sample in stereo {
        let clamped = sample.clamp(-1.0, 1.0);
        let pcm = (clamped * i16::MAX as f32).round() as i16;
        writer.write_all(&pcm.to_le_bytes())?;
    }
    writer.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{audio::decode, model::Note};
    use tempfile::tempdir;

    #[test]
    fn offline_mix_places_hitsounds_at_exact_timeline_offset_and_decodes_cleanly() {
        let mut chart = ChartData::default();
        chart.notes.push(Note::tap(1, 0, 1920)); // 0.5s at 120 BPM
        chart.notes.push(Note::tap(2, 4, 1920)); // simultaneous chord at 0.5s

        // 2 seconds of silence at 48 kHz so only hitsounds contribute energy.
        let audio = AudioData::from_stereo(vec![0.0; 48_000 * 2 * 2], 48_000).unwrap();
        let mut config = ExportConfig::for_chart(&chart);
        config.lead_in = true;
        config.tail_sec = 0.5;
        config.include_hitsound = true;
        config.include_metronome = false;

        let timeline = config.resolve_timeline(&chart, audio.duration_sec).unwrap();
        let cancel = AtomicBool::new(false);
        let dir = tempdir().unwrap();
        let wav_path = dir.path().join("mix.wav");
        let frames =
            mix_audio_to_wav(&chart, &audio, &config, &timeline, &wav_path, &cancel).unwrap();
        assert!(frames >= 48_000 * 2);

        let bytes = std::fs::read(&wav_path).unwrap();
        let decoded = decode(&bytes, "wav").unwrap();
        assert_eq!(decoded.sample_rate, 48_000);
        assert_eq!(decoded.channels, 2);

        // Before hit (0.0s .. 0.45s in song time) should be silent; right at 0.5s should peak!
        let hit_video_sec = 0.5 - timeline.video_start_sec;
        assert!(decoded.amplitude(0.0, (hit_video_sec - 0.05).max(0.01)) < 1e-4);
        assert!(decoded.amplitude(hit_video_sec, hit_video_sec + 0.05) > 0.25);
    }

    #[test]
    fn offline_mix_triggers_metronome_when_enabled() {
        let chart = ChartData::default(); // 120 BPM => beat every 0.5s
        let audio = AudioData::from_stereo(vec![0.0; 48_000 * 2], 48_000).unwrap();
        let mut config = ExportConfig::for_chart(&chart);
        config.include_hitsound = false;
        config.include_metronome = true;
        config.tail_sec = 0.2;

        let timeline = config.resolve_timeline(&chart, audio.duration_sec).unwrap();
        let cancel = AtomicBool::new(false);
        let mixed = render_mixed_stereo(&chart, &audio, &config, &timeline, &cancel).unwrap();
        // Beat 0 at sample 0 should have strong pulse energy.
        let peak_start = mixed[..2000]
            .iter()
            .map(|s| s.abs())
            .fold(0.0_f32, f32::max);
        assert!(peak_start > 0.2);
    }
}
