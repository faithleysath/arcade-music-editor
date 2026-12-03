use std::f32::consts::TAU;

/// Mono one-shots at the output sample rate. Playback rate changes the chart clock,
/// while these sounds keep their pitch and duration on the output timeline.
pub struct Sounds {
    pub hit: Vec<f32>,
    pub cube_hit: Vec<f32>,
    pub strong: Vec<f32>,
    pub weak: Vec<f32>,
}
impl Sounds {
    pub fn new(rate: u32) -> Self {
        fn pulse(
            rate: u32,
            milliseconds: u32,
            frequency: f32,
            gain: f32,
            overtone: f32,
        ) -> Vec<f32> {
            let frames = (u64::from(rate) * u64::from(milliseconds)).div_ceil(1000) as usize;
            (0..frames)
                .map(|i| {
                    let t = i as f32 / rate as f32;
                    let phase = TAU * frequency * t;
                    let attack = (t / 0.0006).min(1.0);
                    let envelope = attack * (-6.0 * i as f32 / frames as f32).exp();
                    gain * envelope * (phase.sin() + overtone * (2.71 * phase).sin())
                })
                .collect()
        }
        Self {
            hit: arcade_hit(rate, false),
            cube_hit: arcade_hit(rate, true),
            strong: pulse(rate, 15, 1000.0, 0.36, 0.0),
            weak: pulse(rate, 15, 750.0, 0.26, 0.0),
        }
    }
}

// A brief contact transient excites different resonances in each key layout.
// Synthesize once at stream creation so the callback only mixes prepared samples.
fn arcade_hit(rate: u32, cube: bool) -> Vec<f32> {
    let duration_ms = if cube { 78 } else { 55 };
    let frames = (u64::from(rate) * duration_ms).div_ceil(1000) as usize;
    let mut seed = 0x19AB_72E3_u32;
    let mut previous = 0.0;
    (0..frames)
        .map(|i| {
            let t = i as f32 / rate as f32;
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let noise = (seed >> 8) as f32 / 8388608.0 - 1.0;
            let snap = (noise - previous) * 0.5;
            previous = noise;
            let tone = |hz: f32, decay: f32| (TAU * hz * t).sin() * (-t / decay).exp();
            let sample = if cube {
                0.18 * tone(215.0, 0.013)
                    + 0.16 * tone(465.0, 0.012)
                    + 0.22 * tone(742.0, 0.014)
                    + 0.16 * snap * (-t / 0.0035).exp()
            } else {
                0.24 * tone(1490.0, 0.009)
                    + 0.13 * tone(3210.0, 0.0065)
                    + 0.23 * snap * (-t / 0.006).exp()
            };
            sample * (t / 0.0007).min(1.0)
        })
        .collect()
}

/// A short original practice loop in the same WAV representation as an imported file.
/// Keeping its encoded bytes lets the example use the regular decoder and save workflow.
pub fn practice_wav() -> Vec<u8> {
    let rate = 22_050_u32;
    let frames = rate * 16;
    let mut bytes = Vec::with_capacity(44 + frames as usize * 2);
    bytes.extend_from_slice(b"RIFF");
    bytes.extend_from_slice(&(36 + frames * 2).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt ");
    bytes.extend_from_slice(&16_u32.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&1_u16.to_le_bytes());
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(rate * 2).to_le_bytes());
    bytes.extend_from_slice(&2_u16.to_le_bytes());
    bytes.extend_from_slice(&16_u16.to_le_bytes());
    bytes.extend_from_slice(b"data");
    bytes.extend_from_slice(&(frames * 2).to_le_bytes());
    for i in 0..frames {
        let t = i as f32 / rate as f32;
        let eighth = (i * 4 / rate) as usize;
        let within = t - (eighth as f32) * 0.25;
        let root = [130.8128, 103.8262, 155.5635, 116.5409][eighth / 16 % 4];
        let arp = root * [1.0, 1.5, 2.0, 1.1892, 1.5, 2.3784, 2.0, 1.5][eighth % 8];
        let phase = TAU * arp * within;
        let pluck = (phase.sin() + 0.23 * (phase * 2.0).sin())
            * (-15.0 * within).exp()
            * (within * 300.0).min(1.0);
        let beat = t - (i * 2 / rate) as f32 * 0.5;
        let kick_phase = TAU * (49.0 * beat + 2.7 * (1.0 - (-30.0 * beat).exp()));
        let kick = kick_phase.sin() * (-18.0 * beat).exp();
        let fade = ((16.0 - t) * 12.0).min(1.0);
        let sample = ((0.21 * pluck + 0.29 * kick) * fade * i16::MAX as f32) as i16;
        bytes.extend_from_slice(&sample.to_le_bytes());
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn synth_has_bounded_decaying_one_shots_at_device_rate() {
        let s = Sounds::new(48000);
        assert_eq!(s.hit.len(), 2640);
        assert_eq!(s.cube_hit.len(), 3744);
        assert_ne!(s.hit[..960], s.cube_hit[..960]);
        assert_eq!(s.strong.len(), 720);
        assert_eq!(s.weak.len(), 720);
        for samples in [&s.hit, &s.cube_hit, &s.strong, &s.weak] {
            assert!(samples.iter().all(|s| s.is_finite() && s.abs() < 1.0));
            assert!(samples.iter().any(|s| s.abs() > 0.1));
            assert!(samples.last().unwrap().abs() < 0.003);
        }
        assert_ne!(s.strong, s.weak);
    }
    #[test]
    fn practice_clip_uses_the_import_decoder() {
        let audio = crate::audio::decode(practice_wav(), "wav").unwrap();
        assert_eq!(audio.channels, 2);
        assert_eq!(audio.duration_sec, 16.0);
        assert!(audio.amplitude(0.0, 0.5) > 0.1);
    }
}
