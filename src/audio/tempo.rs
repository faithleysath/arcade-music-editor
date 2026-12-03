use super::AudioData;

// Analyze up to eight 16-second excerpts spread across the recording. This bounds
// background work for long sets and includes material beyond a quiet intro.
const WINDOW_SECONDS: usize = 16;
const MAX_WINDOWS: usize = 8;
const MIN_BPM: f64 = 40.0;
const MAX_BPM: f64 = 240.0;

/// Approximate pulse rates in descending order of rhythmic support. Half and
/// double time can both be musically plausible, so keep separate local peaks.
pub fn estimate_tempos(audio: &AudioData) -> Vec<f64> {
    let rate = audio.sample_rate as usize;
    let hop = (rate / 100).max(1);
    let hz = rate as f64 / hop as f64;
    summary_candidates(audio.pcm.len() / (2 * hop), hz, |range, sums| {
        let pcm = &audio.pcm[2 * hop * range.start..2 * hop * range.end];
        let onsets = onset_envelope(pcm, rate, hop, &|| false).unwrap();
        accumulate_correlations(&onsets, sums)
    })
}

#[derive(Debug)]
pub struct TempoSection {
    pub start_sec: f64,
    pub end_sec: f64,
    pub candidates: Vec<f64>,
}

#[derive(Debug)]
pub struct TempoAnalysis {
    pub overall: Vec<f64>,
    pub sections: Vec<TempoSection>,
}

/// Scan the complete track for local tempo. The caller may cancel on modal dismissal.
pub fn analyze_tempo(audio: &AudioData, cancelled: impl Fn() -> bool) -> Option<TempoAnalysis> {
    let rate = audio.sample_rate as usize;
    let hop = (rate / 100).max(1);
    let hz = rate as f64 / hop as f64;
    let onsets = onset_envelope(&audio.pcm, rate, hop, &cancelled)?;
    let overall = summary_candidates(onsets.len(), hz, |range, sums| {
        accumulate_correlations(&onsets[range], sums)
    });
    let sections = local_sections(&onsets, hz, audio.duration_sec, &cancelled)?;
    Some(TempoAnalysis { overall, sections })
}

fn correlation_bins(hz: f64) -> usize {
    2 * (60.0 * hz / MIN_BPM).ceil() as usize + 3
}

fn summary_candidates(
    len: usize,
    hz: f64,
    mut add_window: impl FnMut(std::ops::Range<usize>, &mut [f64]) -> bool,
) -> Vec<f64> {
    let window = ((WINDOW_SECONDS as f64 * hz).round() as usize).min(len);
    if (window as f64) < (4.0 * hz).floor() {
        return Vec::new();
    }
    let count = len.div_ceil(window).min(MAX_WINDOWS);
    let mut correlation = vec![0.0; correlation_bins(hz)];
    let mut usable = 0;
    for i in 0..count {
        let start = i * (len - window) / (count - 1).max(1);
        usable += usize::from(add_window(start..start + window, &mut correlation));
    }
    ranked_candidates(&correlation, hz, usable)
}

fn ranked_candidates(correlation: &[f64], envelope_hz: f64, usable: usize) -> Vec<f64> {
    if usable == 0 {
        return Vec::new();
    }
    let first_lag = (60.0 * envelope_hz / MAX_BPM).floor().max(2.0) as usize;
    let last_lag = (60.0 * envelope_hz / MIN_BPM).ceil() as usize;
    let mut peaks = Vec::new();
    for lag in first_lag..=last_lag {
        let [left, center, right] = [correlation[lag - 1], correlation[lag], correlation[lag + 1]];
        if center <= left || center < right || center / (usable as f64) < 0.16 {
            continue;
        }
        let period = refine_period(correlation, lag);
        let twice = (period * 2.0).round() as usize;
        let bpm = 60.0 * envelope_hz / period;
        if !(MIN_BPM - 0.5..=MAX_BPM + 0.5).contains(&bpm) {
            continue;
        }
        // Break close harmonic ties in favor of a common counting tempo.
        let weight = 1.0 - 0.14 * (bpm / 120.0).log2().abs();
        // A beat between two envelope bins splits its peak, whereas its half-time
        // pulse may land exactly on a bin. Rank by support across both bins.
        let support =
            |i: usize| correlation[i] + 0.85 * correlation[i - 1].max(correlation[i + 1]).max(0.0);
        let score = (support(lag) + 0.35 * support(twice).max(0.0)) * weight;
        peaks.push((score, (bpm.clamp(MIN_BPM, MAX_BPM) * 10.0).round() / 10.0));
    }
    peaks.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut candidates = Vec::<f64>::new();
    for (_, bpm) in peaks {
        if candidates
            .iter()
            .all(|&other| (bpm / other - 1.0).abs() > 0.035)
        {
            candidates.push(bpm);
            if candidates.len() == 3 {
                break;
            }
        }
    }
    candidates
}

struct SectionRun {
    start_sec: f64,
    anchor_bpm: Option<f64>,
    sums: Vec<f64>,
    windows: usize,
}

impl SectionRun {
    fn matches(&self, bpm: Option<f64>) -> bool {
        match (self.anchor_bpm, bpm) {
            (None, None) => true,
            (Some(anchor), Some(next)) => (next / anchor - 1.0).abs() <= 0.015,
            _ => false,
        }
    }

    fn finish(self, end_sec: f64, hz: f64) -> TempoSection {
        TempoSection {
            start_sec: self.start_sec,
            end_sec,
            candidates: ranked_candidates(&self.sums, hz, self.windows),
        }
    }
}

fn local_sections(
    onsets: &[f64],
    hz: f64,
    duration: f64,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<TempoSection>> {
    let mut sections = Vec::new();
    if duration == 0.0 {
        return Some(sections);
    }
    // Report on a two-second grid using up to four seconds of context either side.
    // Absorb a sub-second tail into the final cell instead of fabricating a new tempo there.
    let cells = (duration / 2.0).round().max(1.0) as usize;
    let bin = |seconds: f64| ((seconds * hz).round() as usize).min(onsets.len());
    let mut run: Option<SectionRun> = None;
    let mut correlation = vec![0.0; correlation_bins(hz)];
    for i in 0..cells {
        if cancelled() {
            return None;
        }
        let start = 2.0 * i as f64;
        let end = if i + 1 == cells {
            duration
        } else {
            start + 2.0
        };
        let mid = (start + end) * 0.5;
        let window = &onsets[bin(mid - 4.0)..bin(mid + 4.0)];
        let cell = &onsets[bin(start)..bin(end)];
        let strongest = window.iter().copied().fold(1e-6_f64, f64::max);
        // Nearby drums can explain a transition, but must not fill a silent break.
        let active = cell.iter().any(|&v| v > (strongest * 0.025).max(1e-6));
        correlation.fill(0.0);
        let measurable =
            duration >= 4.0 && active && accumulate_correlations(window, &mut correlation);
        let bpm = ranked_candidates(&correlation, hz, usize::from(measurable))
            .first()
            .copied();
        if run.as_ref().is_some_and(|r| !r.matches(bpm)) {
            sections.push(run.take().unwrap().finish(start, hz));
        }
        let current = run.get_or_insert_with(|| SectionRun {
            start_sec: start,
            anchor_bpm: bpm,
            sums: vec![0.0; correlation.len()],
            windows: 0,
        });
        if bpm.is_some() {
            current.windows += 1;
            for (sum, value) in current.sums.iter_mut().zip(&correlation) {
                *sum += value;
            }
        }
    }
    if let Some(run) = run {
        sections.push(run.finish(duration, hz));
    }
    Some(sections)
}

// At high tempos, one 10 ms bin can span several BPM. Fit multiple observed
// repetition peaks to the same period to reduce rounding bias in the result.
fn refine_period(correlation: &[f64], lag: usize) -> f64 {
    let interpolate = |i: usize| {
        let (a, b, c) = (correlation[i - 1], correlation[i], correlation[i + 1]);
        i as f64 + (0.5 * (a - c) / (a - 2.0 * b + c)).clamp(-0.5, 0.5)
    };
    let mut weighted_sum = interpolate(lag);
    let mut weight = 1.0;
    for multiple in 2..=correlation.len() / lag {
        let predicted = (weighted_sum / weight * multiple as f64).round() as usize;
        if predicted + 3 >= correlation.len() {
            break;
        }
        let i = (predicted - 2..=predicted + 2)
            .max_by(|&a, &b| correlation[a].total_cmp(&correlation[b]))
            .unwrap();
        let strength = correlation[i] / correlation[lag];
        if strength > 0.4
            && correlation[i] > correlation[i - 1]
            && correlation[i] >= correlation[i + 1]
        {
            weighted_sum += strength * multiple as f64 * interpolate(i);
            weight += strength * (multiple * multiple) as f64;
        }
    }
    weighted_sum / weight
}

fn onset_envelope(
    pcm: &[f32],
    rate: usize,
    hop: usize,
    cancelled: &impl Fn() -> bool,
) -> Option<Vec<f64>> {
    let mut bass = [0.0; 2];
    let alpha = 1.0 - (-std::f32::consts::TAU * 180.0 / rate as f32).exp();
    let mut previous = [0.0_f32; 2];
    let mut onsets = Vec::with_capacity(pcm.len() / (2 * hop));
    for (i, block) in pcm.chunks_exact(hop * 2).enumerate() {
        if i % 128 == 0 && cancelled() {
            return None;
        }
        let mut energy = [0.0; 2];
        for stereo in block.as_chunks::<2>().0 {
            for (low, sample) in bass.iter_mut().zip(stereo) {
                *low += alpha * (sample - *low);
                energy[0] += *low * *low;
                energy[1] += (sample - *low).powi(2);
            }
        }
        let mut rise = 0.0;
        for (sum, last) in energy.into_iter().zip(&mut previous) {
            let level = (sum / hop as f32).sqrt();
            rise += (level - *last * 1.12).max(0.0);
            *last = level;
        }
        onsets.push(f64::from(rise));
    }
    if let Some(first) = onsets.first_mut() {
        *first = 0.0;
    }
    Some(onsets)
}

fn accumulate_correlations(onsets: &[f64], totals: &mut [f64]) -> bool {
    let mean = onsets.iter().sum::<f64>() / onsets.len() as f64;
    if onsets.iter().filter(|&&v| v > mean && v > 1e-6).count() < 4 {
        return false;
    }
    let centered: Vec<_> = onsets.iter().map(|x| x - mean).collect();
    let energy = centered.iter().map(|x| x * x).sum::<f64>();
    for (lag, total) in totals
        .iter_mut()
        .enumerate()
        .skip(1)
        .take(centered.len() / 2)
    {
        let dot = centered[lag..]
            .iter()
            .zip(&centered)
            .map(|(a, b)| a * b)
            .sum::<f64>();
        *total += dot / energy;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ranks_the_practice_track_and_recovers_fractional_tempo_after_silence() {
        let demo = crate::audio::decode(crate::audio::synth::practice_wav(), "wav").unwrap();
        let candidates = estimate_tempos(&demo);
        assert!((candidates[0] - 120.0).abs() < 0.6, "{candidates:?}");
        let rate = 11025;
        let mut pcm = vec![0.0; rate * 32 * 2];
        for beat in 0..32 {
            let start =
                16 * rate + (rate as f64 * (0.07 + 60.0 * beat as f64 / 137.5)).round() as usize;
            for i in 0..160 {
                // Opposite stereo polarity must not cancel out the beat.
                let pulse = (-0.025 * i as f32).exp() * (i as f32 * 0.29).sin();
                pcm[2 * (start + i)] = pulse;
                pcm[2 * (start + i) + 1] = -pulse;
            }
        }
        let candidates = estimate_tempos(&AudioData::from_stereo(pcm, rate as u32).unwrap());
        assert!((candidates[0] - 137.5).abs() < 1.0, "{candidates:?}");
    }

    #[test]
    fn localizes_tempo_changes_and_leaves_breaks_unassigned() {
        let rate = 8000;
        let mut pcm = vec![0.0; 2 * (rate * 43 + 177)];
        for (from, to, bpm) in [(6.0, 21.0, 96.0), (21.0, 38.0, 150.0)] {
            let mut beat = from;
            while beat < to {
                let start = (beat * rate as f64).round() as usize;
                for i in 0..150 {
                    let kick = (i as f32 * 0.3).sin() * (-0.025 * i as f32).exp();
                    pcm[(start + i) * 2..(start + i) * 2 + 2].fill(kick);
                }
                beat += 60.0 / bpm;
            }
        }
        let audio = AudioData::from_stereo(pcm, rate as u32).unwrap();
        let analysis = analyze_tempo(&audio, || false).unwrap();
        let sections = analysis.sections;
        assert_eq!(sections[0].start_sec, 0.0);
        assert_eq!(sections.last().unwrap().end_sec, audio.duration_sec);
        assert!(sections.windows(2).all(|w| w[0].end_sec == w[1].start_sec));
        let at = |seconds| {
            sections
                .iter()
                .find(|s| s.start_sec <= seconds && seconds < s.end_sec)
                .unwrap()
        };
        for (time, expected) in [(13., 96.), (31., 150.)] {
            assert!(
                (at(time).candidates[0] - expected).abs() < 1.,
                "{sections:?}"
            );
        }
        assert!((at(31.).start_sec - 21.).abs() <= 2., "{sections:?}");
        assert!(
            at(2.).candidates.is_empty() && at(42.).candidates.is_empty(),
            "{sections:?}"
        );
        assert!(analyze_tempo(&audio, || true).is_none());
    }

    #[test]
    fn steady_tempo_has_one_section_and_short_tracks_keep_their_full_extent() {
        let demo = crate::audio::decode(crate::audio::synth::practice_wav(), "wav").unwrap();
        let analysis = analyze_tempo(&demo, || false).unwrap();
        assert_eq!(analysis.sections.len(), 1, "{:?}", analysis.sections);
        assert!((analysis.sections[0].candidates[0] - 120.).abs() < 0.6);
        assert_eq!(analysis.sections[0].end_sec, demo.duration_sec);
        let short = AudioData::from_stereo(vec![0.; 600], 8000).unwrap();
        let short_result = analyze_tempo(&short, || false).unwrap();
        assert_eq!(short_result.sections.len(), 1);
        assert_eq!(short_result.sections[0].end_sec, short.duration_sec);
        assert!(short_result.sections[0].candidates.is_empty());
    }

    #[test]
    fn short_and_silent_audio_have_no_candidates() {
        for secs in [1, 10] {
            let audio = AudioData::from_stereo(vec![0.0; secs * 16000], 8000).unwrap();
            assert!(estimate_tempos(&audio).is_empty());
        }
    }
}
