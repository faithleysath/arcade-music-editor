use std::{io::Cursor, ops::Range, sync::Arc};

use anyhow::{Context, Result, ensure};
use symphonia::core::{
    audio::{ChannelLabel, Channels, Position},
    codecs::audio::{AudioDecoder, well_known::CODEC_ID_AAC},
    errors::Error,
    formats::{FormatReader, TrackType, probe::Hint, well_known::FORMAT_ID_ISOMP4},
    io::{BufReader, MediaSourceStream, ReadBytes},
    meta::RawValue,
    units::TimeBase,
};

const BASE_FRAMES: usize = 64;
const BRANCHING: usize = 4;

#[derive(Debug)]
pub struct AudioData {
    /// Interleaved left and right samples at the source sample rate.
    pub pcm: Vec<f32>,
    pub sample_rate: u32,
    pub channels: u16,
    pub duration_sec: f64,
    pub peaks: PeakPyramid,
}

#[derive(Debug)]
pub struct PeakPyramid {
    levels: Vec<PeakLevel>,
}

#[derive(Debug)]
pub struct PeakLevel {
    pub frames_per_bucket: usize,
    pub buckets: Vec<Peak>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Peak {
    pub min: f32,
    pub max: f32,
}

impl PeakPyramid {
    fn build(pcm: &[f32]) -> Result<Self> {
        let mut buckets = Vec::with_capacity(pcm.len().div_ceil(BASE_FRAMES * 2));
        for samples in pcm.chunks(BASE_FRAMES * 2) {
            let mut peak = Peak {
                min: samples[0],
                max: samples[0],
            };
            for &sample in samples {
                ensure!(sample.is_finite(), "音频包含非有限的 PCM 采样值");
                peak.min = peak.min.min(sample);
                peak.max = peak.max.max(sample);
            }
            buckets.push(peak);
        }

        let mut levels = vec![PeakLevel {
            frames_per_bucket: BASE_FRAMES,
            buckets,
        }];
        while let Some(level) = levels.last() {
            if level.frames_per_bucket >= 1024 && level.buckets.len() <= 1 {
                break;
            }
            let buckets = level
                .buckets
                .chunks(BRANCHING)
                .map(|group| {
                    group[1..].iter().fold(group[0], |peak, child| Peak {
                        min: peak.min.min(child.min),
                        max: peak.max.max(child.max),
                    })
                })
                .collect();
            levels.push(PeakLevel {
                frames_per_bucket: level.frames_per_bucket * BRANCHING,
                buckets,
            });
        }
        Ok(Self { levels })
    }

    pub fn levels(&self) -> &[PeakLevel] {
        &self.levels
    }
}

/// Visits only the items in incomplete groups at either end. The remaining
/// interval is returned in whole groups and can be queried at the next level.
fn consume_edges(
    mut range: Range<usize>,
    group: usize,
    mut visit: impl FnMut(usize),
) -> Range<usize> {
    while range.start < range.end && !range.start.is_multiple_of(group) {
        visit(range.start);
        range.start += 1;
    }
    while range.start < range.end && !range.end.is_multiple_of(group) {
        range.end -= 1;
        visit(range.end);
    }
    range.start / group..range.end / group
}

impl AudioData {
    pub fn from_stereo(pcm: Vec<f32>, sample_rate: u32) -> Result<Self> {
        ensure!(sample_rate > 0, "音频采样率必须大于 0");
        ensure!(pcm.len().is_multiple_of(2), "双声道 PCM 末尾缺少采样值");
        let peaks = PeakPyramid::build(&pcm)?;
        let duration_sec = (pcm.len() / 2) as f64 / f64::from(sample_rate);
        Ok(Self {
            pcm,
            sample_rate,
            channels: 2,
            duration_sec,
            peaks,
        })
    }

    /// Maximum absolute sample on either channel among frames overlapping
    /// `[from_sec, to_sec)`. Time outside the recording contributes silence.
    pub fn amplitude(&self, from_sec: f64, to_sec: f64) -> f32 {
        if from_sec.is_nan() || to_sec.is_nan() {
            return 0.0;
        }
        let from = from_sec.max(0.0);
        let to = to_sec.min(self.duration_sec);
        if from >= to {
            return 0.0;
        }

        // Compare in seconds so an exact frame boundary (frame / rate) stays
        // exact even when multiplying that time by the rate rounds up or down.
        let rate = f64::from(self.sample_rate);
        let first = (from * rate).round() as usize;
        let first = first - usize::from(first as f64 / rate > from);
        let end = (to * rate).round() as usize;
        let end = end + usize::from((end as f64 / rate) < to);

        let mut peak = 0.0_f32;
        let mut buckets = consume_edges(first..end, BASE_FRAMES, |frame| {
            peak = peak
                .max(self.pcm[2 * frame].abs())
                .max(self.pcm[2 * frame + 1].abs());
        });
        for level in self.peaks.levels() {
            if buckets.is_empty() {
                break;
            }
            buckets = consume_edges(buckets, BRANCHING, |i| {
                let bin = level.buckets[i];
                peak = peak.max(bin.min.abs()).max(bin.max.abs());
            });
        }
        peak
    }
}

fn audio_decoder(format: &dyn FormatReader) -> Result<(u32, Box<dyn AudioDecoder>)> {
    let track = format
        .default_track(TrackType::Audio)
        .context("文件中找不到音轨")?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .context("缺少音轨编码参数")?;
    let decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &Default::default())
        .context("无法创建音频解码器")?;
    Ok((track.id, decoder))
}

/// Fold surround channels into the stereo front pair with common headroom.
/// Standard speaker positions retain their side. LFE is omitted from the mix.
fn surround_weights(channels: &Channels) -> Vec<[f32; 2]> {
    use Position as P;
    use std::f32::consts::FRAC_1_SQRT_2 as side;

    let positioned = |p| match p {
        P::FRONT_LEFT => [1.0, 0.0],
        P::FRONT_RIGHT => [0.0, 1.0],
        P::REAR_LEFT
        | P::SIDE_LEFT
        | P::FRONT_LEFT_CENTER
        | P::TOP_FRONT_LEFT
        | P::TOP_REAR_LEFT
        | P::TOP_SIDE_LEFT
        | P::BOTTOM_FRONT_LEFT
        | P::FRONT_LEFT_WIDE => [side, 0.0],
        P::REAR_RIGHT
        | P::SIDE_RIGHT
        | P::FRONT_RIGHT_CENTER
        | P::TOP_FRONT_RIGHT
        | P::TOP_REAR_RIGHT
        | P::TOP_SIDE_RIGHT
        | P::BOTTOM_FRONT_RIGHT
        | P::FRONT_RIGHT_WIDE => [0.0, side],
        P::LFE1 | P::LFE2 => [0.0, 0.0],
        _ => [side, side],
    };
    let unpositioned = |index| match index {
        0 => [1.0, 0.0],
        1 => [0.0, 1.0],
        _ => [side, side],
    };
    let mut weights: Vec<_> = match channels {
        Channels::Positioned(mask) => mask.iter().map(positioned).collect(),
        Channels::Custom(labels) => labels
            .iter()
            .enumerate()
            .map(|(i, label)| match label {
                ChannelLabel::Positioned(pos) => positioned(*pos),
                _ => unpositioned(i),
            })
            .collect(),
        _ => (0..channels.count()).map(unpositioned).collect(),
    };
    let left: f32 = weights.iter().map(|w| w[0]).sum();
    let right: f32 = weights.iter().map(|w| w[1]).sum();
    let gain = left.max(right).max(1.0).recip();
    for [left, right] in &mut weights {
        *left *= gain;
        *right *= gain;
    }
    weights
}

// Symphonia 0.6.1 exposes the MP4 time bases and sample-table duration, but
// keeps the edit list private. Walk only box headers, skipping mdat by size.
fn mp4_children<'a>(
    mut parent: &'a [u8],
    name: &'static [u8; 4],
) -> impl Iterator<Item = &'a [u8]> {
    std::iter::from_fn(move || {
        loop {
            let (size, rest) = parent.split_first_chunk::<4>()?;
            let (kind, rest) = rest.split_first_chunk::<4>()?;
            let (size, header) = match u32::from_be_bytes(*size) {
                0 => (parent.len(), 8),
                1 => (
                    usize::try_from(u64::from_be_bytes(*rest.first_chunk()?)).ok()?,
                    16,
                ),
                size => (size as usize, 8),
            };
            let payload = parent.get(header..size)?;
            parent = &parent[size..];
            if kind == name {
                return Some(payload);
            }
        }
    })
}

fn mp4_track_id(trak: &[u8]) -> Option<u32> {
    let header = mp4_children(trak, b"tkhd").next()?;
    let offset = match header.first()? {
        0 => 12,
        1 => 20,
        _ => return None,
    };
    Some(u32::from_be_bytes(*header.get(offset..)?.first_chunk()?))
}

/// A single rate-1 edit maps one continuous span of media onto time zero.
/// Its start uses the audio track's time base and its length the movie's.
fn single_mp4_edit(elst: &[u8]) -> Option<(u64, u64)> {
    let mut fields = BufReader::new(elst);
    let version_flags = fields.read_be_u32().ok()?;
    if fields.read_be_u32().ok()? != 1 {
        return None;
    }
    let (duration, start) = match version_flags {
        0 => (
            u64::from(fields.read_be_u32().ok()?),
            i64::from(fields.read_be_i32().ok()?),
        ),
        0x0100_0000 => (fields.read_be_u64().ok()?, fields.read_be_i64().ok()?),
        _ => return None,
    };
    let start = u64::try_from(start).ok()?;
    (duration > 0 && fields.read_be_u32().ok()? == 0x0001_0000).then_some((start, duration))
}

fn frames_from_ticks(ticks: u64, time_base: TimeBase, rate: u32) -> Option<usize> {
    let numerator = u128::from(ticks) * u128::from(time_base.numer.get()) * u128::from(rate);
    let denominator = u128::from(time_base.denom.get());
    usize::try_from((numerator + denominator / 2) / denominator).ok()
}

fn itunes_gapless_range(value: &str, frames: usize) -> Option<Range<usize>> {
    let mut fields = value.split_ascii_whitespace();
    let mut number = || usize::from_str_radix(fields.next()?, 16).ok();
    if number()? != 0 {
        return None;
    }
    let delay = number()?;
    let padding = number()?;
    let original = number()?;
    let end = delay.checked_add(original)?;
    (original > 0 && end.checked_add(padding)? == frames).then_some(delay..end)
}

fn aac_presentation_range(
    bytes: &[u8],
    format: &mut dyn FormatReader,
    id: u32,
    rate: u32,
    frames: usize,
) -> Option<Range<usize>> {
    let moov = mp4_children(bytes, b"moov").next()?;
    if mp4_children(moov, b"mvex").next().is_some() {
        return None;
    }
    let trak = mp4_children(moov, b"trak").find(|trak| mp4_track_id(trak) == Some(id))?;
    if let Some(elst) = mp4_children(trak, b"edts")
        .next()
        .and_then(|edts| mp4_children(edts, b"elst").next())
    {
        let (media_start, movie_duration) = single_mp4_edit(elst)?;
        let track = format.tracks().iter().find(|track| track.id == id)?;
        let track_time = track.time_base?;
        let start = frames_from_ticks(media_start, track_time, rate)?;
        let length = frames_from_ticks(movie_duration, format.media_info().time_base?, rate)?;
        // stts may declare fewer valid samples than the last AAC packet decodes.
        let media_end = frames_from_ticks(track.duration?.get(), track_time, rate)?;
        let end = start.checked_add(length)?.min(media_end);
        return (start <= end && end <= frames).then_some(start..end);
    }

    // Apple's encoder also writes a file-wide iTunSMPB tag without an edit
    // list. Use it only if it identifies the sole audio track and all frames.
    let audio_tracks = format.tracks().iter().filter(|track| {
        track
            .codec_params
            .as_ref()
            .and_then(|p| p.audio())
            .is_some()
    });
    if audio_tracks.count() != 1 {
        return None;
    }
    let mut metadata = format.metadata();
    metadata
        .skip_to_latest()?
        .media
        .tags
        .iter()
        .find_map(|tag| {
            if tag
                .raw
                .key
                .eq_ignore_ascii_case("com.apple.iTunes:iTunSMPB")
                && let RawValue::String(value) = &tag.raw.value
            {
                itunes_gapless_range(value, frames)
            } else {
                None
            }
        })
}

pub fn decode(bytes: impl AsRef<[u8]>, ext: &str) -> Result<Arc<AudioData>> {
    let bytes = bytes.as_ref();
    let stream = MediaSourceStream::new(Box::new(Cursor::new(bytes)), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = ext.rsplit('.').next().filter(|s| !s.is_empty()) {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .probe(&hint, stream, Default::default(), Default::default())
        .context("无法识别音频文件")?;
    let (mut track_id, mut decoder) = audio_decoder(format.as_ref())?;
    let mut pcm = Vec::new();
    let mut packet_pcm = Vec::<f32>::new();
    let mut sample_rate = None;
    let mut surround_layout = Channels::None;
    let mut weights = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(Error::ResetRequired) => {
                // Chained Ogg streams publish fresh tracks at a stream boundary.
                (track_id, decoder) = audio_decoder(format.as_ref())?;
                continue;
            }
            Err(error) => return Err(error).context("读取音频数据包失败"),
        };
        if packet.track_id != track_id {
            continue;
        }
        let block = decoder.decode(&packet).context("解码音频数据包失败")?;
        if block.is_empty() {
            continue;
        }
        let rate = block.spec().rate();
        ensure!(
            *sample_rate.get_or_insert(rate) == rate,
            "音频流中途改变了采样率"
        );
        match block.num_planes() {
            0 => anyhow::bail!("音频缺少声道"),
            1 => {
                block.copy_to_vec_interleaved(&mut packet_pcm);
                pcm.extend(packet_pcm.iter().flat_map(|&sample| [sample, sample]));
            }
            2 => {
                let start = pcm.len();
                pcm.resize(start + block.samples_interleaved(), 0.0);
                block.copy_to_slice_interleaved(&mut pcm[start..]);
            }
            count => {
                let layout = block.spec().channels();
                if *layout != surround_layout {
                    weights = surround_weights(layout);
                    surround_layout = layout.clone();
                }
                block.copy_to_vec_interleaved(&mut packet_pcm);
                for frame in packet_pcm.chunks_exact(count) {
                    let mut pair = [0.0, 0.0];
                    for (&sample, &[left, right]) in frame.iter().zip(&weights) {
                        pair[0] += sample * left;
                        pair[1] += sample * right;
                    }
                    pcm.extend_from_slice(&pair);
                }
            }
        }
    }
    let rate = sample_rate
        .or(decoder.codec_params().sample_rate)
        .context("音轨缺少采样率")?;
    if format.format_info().format == FORMAT_ID_ISOMP4
        && decoder.codec_params().codec == CODEC_ID_AAC
        && let Some(range) =
            aac_presentation_range(bytes, format.as_mut(), track_id, rate, pcm.len() / 2)
    {
        pcm.copy_within(range.start * 2..range.end * 2, 0);
        pcm.truncate(range.len() * 2);
    }
    Ok(Arc::new(AudioData::from_stereo(pcm, rate)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wave(channels: u16, rate: u32, samples: &[i16]) -> Vec<u8> {
        let data_size = (samples.len() * 2) as u32;
        let mut wav = Vec::with_capacity(44 + data_size as usize);
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + data_size).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16_u32.to_le_bytes());
        wav.extend_from_slice(&1_u16.to_le_bytes());
        wav.extend_from_slice(&channels.to_le_bytes());
        wav.extend_from_slice(&rate.to_le_bytes());
        wav.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        wav.extend_from_slice(&(channels * 2).to_le_bytes());
        wav.extend_from_slice(&16_u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&data_size.to_le_bytes());
        for sample in samples {
            wav.extend_from_slice(&sample.to_le_bytes());
        }
        wav
    }

    #[test]
    fn wav_mono_is_duplicated_and_stereo_packets_keep_sample_order() {
        let mono = decode(wave(1, 8000, &[i16::MIN, 0, 16384]), ".wav").unwrap();
        assert_eq!(mono.channels, 2);
        assert_eq!(mono.sample_rate, 8000);
        assert_eq!(mono.duration_sec, 3.0 / 8000.0);
        assert_eq!(mono.pcm, [-1.0, -1.0, 0.0, 0.0, 0.5, 0.5]);

        let samples: Vec<_> = (0..3001).flat_map(|i| [i, -2 * i]).collect();
        let stereo = decode(wave(2, 44100, &samples), "WAV").unwrap();
        let expected: Vec<_> = samples.iter().map(|&s| f32::from(s) / 32768.0).collect();
        assert_eq!(stereo.pcm, expected);
        assert_eq!(stereo.duration_sec, 3001.0 / 44100.0);
        assert_eq!(stereo.amplitude(0.0, stereo.duration_sec), 6000.0 / 32768.0);
    }

    #[test]
    fn flac_decodes_from_memory_without_a_format_hint() {
        // One FLAC frame carrying 32 mono samples at 8000 Hz, all +4096 in 16-bit PCM.
        const FLAC: &[u8] = &[
            0x66, 0x4c, 0x61, 0x43, 0x80, 0x00, 0x00, 0x22, 0x00, 0x20, 0x00, 0x20, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x55, 0x01, 0xf4, 0x00, 0xf0, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
            0xff, 0xf8, 0x64, 0x08, 0x00, 0x1f, 0xbe, 0x01, 0x00, 0x11, 0x49, 0x60,
        ];
        let audio = decode(FLAC, "").unwrap();
        assert_eq!(audio.sample_rate, 8000);
        assert_eq!(audio.duration_sec, 32.0 / 8000.0);
        assert_eq!(audio.pcm, [0.125; 64]);
    }

    #[test]
    fn surround_front_center_reaches_both_stereo_channels() {
        let audio = decode(wave(3, 48000, &[8192, 0, 0, 0, 0, 8192]), "wav").unwrap();
        assert_eq!(audio.channels, 2);
        assert_eq!(audio.pcm.len(), 4);
        assert!(audio.pcm[0] > 0.0);
        assert_eq!(audio.pcm[1], 0.0);
        assert!(audio.pcm[2] > 0.0);
        assert_eq!(audio.pcm[2], audio.pcm[3]);
    }

    #[test]
    fn pyramid_extrema_are_exact_through_full_partial_and_empty_levels() {
        for frames in [
            0_usize, 1, 63, 64, 65, 255, 256, 257, 1023, 1024, 1025, 4097,
        ] {
            let pcm: Vec<_> = (0..frames)
                .flat_map(|frame| {
                    let sign = if frame / 64 % 2 == 0 { 1.0 } else { -1.0 };
                    [sign * (1 + frame % 31) as f32 / 32.0, sign * 0.25]
                })
                .collect();
            let audio = AudioData::from_stereo(pcm, 44100).unwrap();
            let levels = audio.peaks.levels();
            assert!(levels.len() >= 3);
            assert!(levels.last().unwrap().buckets.len() <= 1);
            let mut width = 64;
            for level in levels {
                assert_eq!(level.frames_per_bucket, width);
                assert_eq!(level.buckets.len(), frames.div_ceil(width));
                for (peak, samples) in level.buckets.iter().zip(audio.pcm.chunks(2 * width)) {
                    assert_eq!(peak.min, samples.iter().copied().reduce(f32::min).unwrap());
                    assert_eq!(peak.max, samples.iter().copied().reduce(f32::max).unwrap());
                }
                width *= 4;
            }
        }
    }

    #[test]
    fn waveform_queries_match_exact_frames_across_mip_and_recording_edges() {
        let frames = 8197;
        let mut pcm = vec![0.0; frames * 2];
        let (stereo_frames, _) = pcm.as_chunks_mut::<2>();
        for (i, frame) in stereo_frames.iter_mut().enumerate() {
            let amp = ((i * 17 + 11) % 251) as f32 / 256.0;
            *frame = [amp, -amp];
        }
        pcm[frames * 2 - 1] = -1.0;
        let audio = AudioData::from_stereo(pcm, 44100).unwrap();
        let sec = |frame: usize| frame as f64 / 44100.0;
        for start in [0, 1, 63, 64, 65, 255, 256, 1023, 1024, 1025, 4095, 8196] {
            for length in [1, 5, 63, 64, 65, 255, 256, 1024, 4096, frames] {
                let end = (start + length).min(frames);
                let expected = audio.pcm[start * 2..end * 2]
                    .iter()
                    .map(|s| s.abs())
                    .fold(0.0, f32::max);
                assert_eq!(
                    audio.amplitude(sec(start), sec(end)),
                    expected,
                    "{start}..{end}"
                );
            }
        }
        assert_eq!(audio.amplitude(-2.0, 0.0), 0.0);
        assert_eq!(audio.amplitude(-2.0, sec(1) * 0.25), audio.pcm[0]);
        assert_eq!(audio.amplitude(sec(frames - 1), 1000.0), 1.0);
        assert_eq!(audio.amplitude(audio.duration_sec, 1000.0), 0.0);
        assert_eq!(audio.amplitude(0.1, 0.1), 0.0);
        assert_eq!(audio.amplitude(1.0, 0.1), 0.0);
        assert_eq!(audio.amplitude(f64::NAN, 1.0), 0.0);
        assert_eq!(audio.amplitude(f64::NEG_INFINITY, f64::INFINITY), 1.0);
        let empty = AudioData::from_stereo(vec![], 44100).unwrap();
        assert_eq!(empty.amplitude(-1.0, 1.0), 0.0);
    }

    // AAC-LC in M4A, encoded once from a 1322-frame 44.1 kHz mono tone. The
    // edit covers 30 movie ticks (1 kHz), starting at audio frame 1024. The
    // final compressed packet contains 1024 samples but describes only 298.
    // The equivalent iTunSMPB tag describes 1024 + 1322 + 726 frames.
    const PRIMED_M4A: &[u8] = b"\
            \x00\x00\x00\x1cftypM4A\x20\x00\x00\x02\x00M4A\x20isomiso2\
            \x00\x00\x00\x08free\x00\x00\x00\xd7mdat\x01<O)h\xdd\x1d\x87DW\xdb\xc7\
            ^k\x8c\xeb\x99$\x8b\x91g\x94\x9f\xfb\xd8q\xee3\xca\xba\xef\x8a\xf2\xd8-\x15\xf7\x18\xd5j\
            \xd44\xc6M)dH\xcaM\x194\x0c\x0c\x0c\x0c\x0c\x0c\x0c\x0c\x0cl\x18\x19\x12)A\x8d\x9b\
            7,\xa8\xa5\x96Ye\x96Ye\x96Ye\x96^\xb9\xeb\xae\xb9\xeb.I\xeb.I\xeb.#\
            \xc4\xb8\x8f\x12\xe2;+\x80\x01p\x90\xd99\xb7\x149\x0e_\xe9\xfa\xf5\xadq\xae\xf6\x00\xc5m\
            4\xd0K\x84\xac%\xa2d\xa4K\x9aH'\x0b`C\x07\x91\x22H\xc4c\xa7\xa8\xdf\x14\x01\x5c\
            \x1c\xf1\xf3K\xca\xc3\xf6>\x8e\x87\x1c\xdf\xff\xaf\x93\xb5;\xa0\xe0nf\xb9\xcewq\x88M0\
            R\xaa\x9c\xe79\xdb|r\xd0:4f\xb9\xceuEA\x0b%M5\xc0\x01\x18\x81\xb4p\x00\
            \x00\x03Vmoov\x00\x00\x00lmvhd\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
            \x00\x03\xe8\x00\x00\x00\x1e\x00\x01\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\
            \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00@\
            \x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
            \x00\x00\x02\x00\x00\x021trak\x00\x00\x00\x5ctkhd\x00\x00\x00\x03\x00\x00\x00\x00\x00\
            \x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x1e\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x01\
            \x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\
            \x00\x00\x00\x00\x00\x00\x00@\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00$edts\x00\
            \x00\x00\x1celst\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x1e\x00\x00\x04\x00\x00\x01\x00\x00\x00\
            \x00\x01\xa9mdia\x00\x00\x00\x20mdhd\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
            \x00\xacD\x00\x00\x09*U\xc4\x00\x00\x00\x00\x00-hdlr\x00\x00\x00\x00\x00\x00\x00\x00s\
            oun\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00SoundHandler\x00\
            \x00\x00\x01Tminf\x00\x00\x00\x10smhd\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00$\
            dinf\x00\x00\x00\x1cdref\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x0curl\x20\
            \x00\x00\x00\x01\x00\x00\x01\x18stbl\x00\x00\x00jstsd\x00\x00\x00\x00\x00\x00\x00\x01\
            \x00\x00\x00Zmp4a\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\x00\x00\x00\x00\x00\x00\x00\x01\x00\x10\
            \x00\x00\x00\x00\xacD\x00\x00\x00\x00\x006esds\x00\x00\x00\x00\x03\x80\x80\x80%\x00\x01\x00\
            \x04\x80\x80\x80\x17@\x15\x00\x00\x00\x00\x00y\x99\x00\x00y\x99\x05\x80\x80\x80\x05\x12\x08V\xe5\x00\
            \x06\x80\x80\x80\x01\x02\x00\x00\x00\x20stts\x00\x00\x00\x00\x00\x00\x00\x02\x00\x00\x00\x02\x00\x00\
            \x04\x00\x00\x00\x00\x01\x00\x00\x01*\x00\x00\x00\x1cstsc\x00\x00\x00\x00\x00\x00\x00\x01\x00\x00\
            \x00\x01\x00\x00\x00\x03\x00\x00\x00\x01\x00\x00\x00\x20stsz\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\
            \x00\x03\x00\x00\x00h\x00\x00\x00b\x00\x00\x00\x05\x00\x00\x00\x14stco\x00\x00\x00\x00\x00\x00\
            \x00\x01\x00\x00\x00,\x00\x00\x00\x1asgpd\x01\x00\x00\x00roll\x00\x00\x00\x02\x00\x00\
            \x00\x01\xff\xff\x00\x00\x00\x1csbgp\x00\x00\x00\x00roll\x00\x00\x00\x01\x00\x00\x00\x03\
            \x00\x00\x00\x01\x00\x00\x00\xb1udta\x00\x00\x00\xa9meta\x00\x00\x00\x00\x00\x00\x00!\
            hdlr\x00\x00\x00\x00\x00\x00\x00\x00mdirappl\x00\x00\x00\x00\x00\x00\x00\x00\
            \x00\x00\x00\x00|ilst\x00\x00\x00t----\x00\x00\x00\x1cmean\x00\x00\x00\
            \x00com.apple.iTunes\x00\x00\x00\x14name\x00\x00\x00\
            \x00iTunSMPB\x00\x00\x00<data\x00\x00\x00\x01\x00\x00\x00\x00\x2000\
            000000\x2000000400\x20000002D6\x20000\
            000000000052A";

    #[test]
    fn m4a_edit_selects_the_exact_pcm_start_and_trims_the_short_final_packet() {
        let mut tag_only = PRIMED_M4A.to_vec();
        let edts = tag_only.windows(4).position(|w| w == b"edts").unwrap();
        tag_only[edts..edts + 4].copy_from_slice(b"free");
        let mut unedited = tag_only.clone();
        let smpb = unedited.windows(8).position(|w| w == b"iTunSMPB").unwrap();
        unedited[smpb..smpb + 8].copy_from_slice(b"disabled");
        let raw = decode(&unedited, "m4a").unwrap();
        assert_eq!(raw.pcm.len(), 3072 * 2);

        let audio = decode(PRIMED_M4A, "").unwrap();
        assert_eq!(audio.pcm.len() / 2, 1322);
        assert_eq!(audio.pcm, raw.pcm[1024 * 2..2346 * 2]);
        assert_eq!(audio.duration_sec, 1322.0 / 44100.0);
        assert!(audio.amplitude(0.0, audio.duration_sec) > 0.1);
        assert_eq!(audio.amplitude(audio.duration_sec, 1.0), 0.0);
        assert_eq!(decode(tag_only, "m4a").unwrap().pcm, audio.pcm);

        // Identical track duration and packets, different edit start and length.
        let mut excerpt = PRIMED_M4A.to_vec();
        let elst = excerpt.windows(4).position(|w| w == b"elst").unwrap();
        excerpt[elst + 12..elst + 16].copy_from_slice(&10_u32.to_be_bytes());
        excerpt[elst + 16..elst + 20].copy_from_slice(&1100_u32.to_be_bytes());
        let excerpt = decode(excerpt, "m4a").unwrap();
        assert_eq!(excerpt.pcm, raw.pcm[1100 * 2..1541 * 2]);

        let mut double_speed = PRIMED_M4A.to_vec();
        double_speed[elst + 20..elst + 24].copy_from_slice(&0x0002_0000_u32.to_be_bytes());
        assert_eq!(decode(double_speed, "m4a").unwrap().pcm, raw.pcm);
    }

    #[test]
    fn aac_metadata_accepts_wide_edits_and_rejects_ambiguous_trims() {
        let start = i64::from(u32::MAX) + 3;
        let duration = u64::from(u32::MAX) + 5;
        let mut edit = Vec::from([1, 0, 0, 0, 0, 0, 0, 1]);
        edit.extend_from_slice(&duration.to_be_bytes());
        edit.extend_from_slice(&start.to_be_bytes());
        edit.extend_from_slice(&0x0001_0000_u32.to_be_bytes());
        assert_eq!(single_mp4_edit(&edit), Some((start as u64, duration)));
        edit[7] = 2;
        assert_eq!(single_mp4_edit(&edit), None);
        edit[7] = 1;
        edit[24..].copy_from_slice(&0x0002_0000_u32.to_be_bytes());
        assert_eq!(single_mp4_edit(&edit), None);
        edit[24..].copy_from_slice(&0x0001_0000_u32.to_be_bytes());
        edit[16..24].copy_from_slice(&(-1_i64).to_be_bytes());
        assert_eq!(single_mp4_edit(&edit), None);

        // afconvert wrote this tag for 1207 input frames at 44.1 kHz.
        let tag = " 00000000 00000840 00000309 00000000000004B7";
        assert_eq!(itunes_gapless_range(tag, 4096), Some(2112..3319));
        assert_eq!(itunes_gapless_range(tag, 3072), None);
        assert_eq!(itunes_gapless_range("0 840 corrupt", 4096), None);
    }

    #[test]
    fn invalid_audio_returns_an_error() {
        assert!(decode(b"not an audio file", "wav").is_err());
        assert!(decode(&wave(1, 8000, &[0; 32])[..52], "wav").is_err());
        assert!(AudioData::from_stereo(vec![0.0; 4], 0).is_err());
        assert!(AudioData::from_stereo(vec![0.0; 3], 44100).is_err());
        assert!(AudioData::from_stereo(vec![0.0, f32::NAN], 44100).is_err());
    }
}
