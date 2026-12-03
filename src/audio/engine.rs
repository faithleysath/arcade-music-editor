use super::{AudioData, playhead::Playhead, synth::Sounds};
use crate::model::{ChartData, TempoMap, beat_ticks};
use arc_swap::ArcSwap;
use cpal::{
    Device, Error, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::sync::{
    Arc, OnceLock,
    atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
};

#[derive(Clone, Copy, PartialEq)]
struct LoopRange {
    start: f64,
    end: f64,
}

impl LoopRange {
    // The mixer and DAC clock run monotonically across wraps, including when a
    // hardware buffer contains several trips through a short loop.
    fn song_frame(self, frame: f64) -> f64 {
        if frame < self.end {
            frame
        } else {
            self.start + (frame - self.end) % (self.end - self.start)
        }
    }
    fn turns(self, frame: f64) -> u64 {
        ((frame - self.start) / (self.end - self.start)).floor() as u64
    }
}

#[derive(Clone, Copy, PartialEq)]
struct ScrubTarget {
    from: f64,
    target: f64,
}

/// A seek or transport command installs a new clock. An in-flight callback can
/// only publish to the clock it started with, including when it reaches EOF.
struct Clock {
    source_frame: AtomicU64,
    audible: Playhead,
    region: Option<LoopRange>,
    playing: AtomicBool,
    scrub: Option<ScrubTarget>,
    scrub_consumed: AtomicBool,
}

impl Clock {
    fn new(frame: f64, playing: bool, region: Option<LoopRange>) -> Self {
        let frame = match region {
            Some(r) if playing && !(r.start..r.end).contains(&frame) => r.start,
            _ => frame,
        };
        Self {
            region,
            source_frame: AtomicU64::new(frame.to_bits()),
            audible: Playhead::new(frame),
            playing: AtomicBool::new(playing),
            scrub: None,
            scrub_consumed: AtomicBool::new(false),
        }
    }

    fn scrub(from: f64, target: f64, region: Option<LoopRange>) -> Self {
        Self {
            region,
            source_frame: AtomicU64::new(target.to_bits()),
            audible: Playhead::new(target),
            playing: AtomicBool::new(false),
            scrub: Some(ScrubTarget { from, target }),
            scrub_consumed: AtomicBool::new(false),
        }
    }

    fn frame(&self) -> f64 {
        f64::from_bits(self.source_frame.load(Ordering::Acquire))
    }

    fn publish(&self, frame: f64, at_end: bool) {
        self.source_frame.store(frame.to_bits(), Ordering::Release);
        if at_end {
            self.playing.store(false, Ordering::Release);
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq, Debug)]
struct Onsets {
    hits: usize,
    strong: u64,
    weak: u64,
}

struct Meter {
    start: u64,
    beat_ticks: u64,
    numerator: u64,
    prior_strong: u64,
    prior_weak: u64,
}

impl Meter {
    fn counts_before(&self, exclusive_tick: u64) -> (u64, u64) {
        let beats = (exclusive_tick - self.start).div_ceil(self.beat_ticks);
        let downbeats = beats.div_ceil(self.numerator);
        (
            self.prior_strong + downbeats,
            self.prior_weak + (beats - downbeats),
        )
    }
}

/// Prefix counts let a sample interval contain any number of beats without
/// visiting each one. A signature change starts a new measure at its own tick.
struct Schedule {
    key_count: u8,
    note_frames: Vec<f64>,
    source_rate: f64,
    tempo: TempoMap,
    meters: Vec<Meter>,
}

// Preserve integer frame boundaries expressed as seconds. At 44.1 kHz, for
// example, (15.0 / rate) * rate rounds down to the preceding float.
fn source_frame(sec: f64, rate: f64) -> f64 {
    let frame = sec * rate;
    let nearest = frame.round();
    if nearest / rate == sec {
        nearest
    } else {
        frame
    }
}

impl Schedule {
    fn new(chart: &ChartData, source_rate: f64) -> Self {
        let tempo = chart.tempo_map();
        let mut note_frames: Vec<_> = chart
            .notes
            .iter()
            .map(|n| source_frame(tempo.tick_to_sec(n.start_tick), source_rate))
            .collect();
        note_frames.sort_unstable_by(f64::total_cmp);
        let mut meters = Vec::<Meter>::with_capacity(chart.time_signature_events.len());
        for signature in &chart.time_signature_events {
            let start = signature.tick as u64;
            let (prior_strong, prior_weak) =
                meters.last().map_or((0, 0), |m| m.counts_before(start));
            meters.push(Meter {
                start,
                beat_ticks: beat_ticks(signature.denominator) as u64,
                numerator: u64::from(signature.numerator.max(1)),
                prior_strong,
                prior_weak,
            });
        }
        Self {
            key_count: chart.settings.key_count,
            note_frames,
            source_rate,
            tempo,
            meters,
        }
    }

    /// First representable chart tick at or after `frame`, or one past i64::MAX.
    /// Verify the inverse against the forward map at exact event boundaries.
    /// The bounded binary search also handles many ticks rounding to one time.
    fn first_tick_at(&self, frame: f64) -> u64 {
        const END: u64 = i64::MAX as u64 + 1;
        let guess = (self.tempo.sec_to_tick_f64(frame / self.source_rate).ceil() as u64).min(END);
        let before =
            |tick: u64| source_frame(self.tempo.tick_to_sec(tick as i64), self.source_rate) < frame;
        let (mut low, mut high) = if guess < END && before(guess) {
            (guess + 1, END)
        } else if guess > 0 && !before(guess - 1) {
            (0, guess - 1)
        } else {
            return guess;
        };
        while low < high {
            let mid = low + (high - low) / 2;
            if before(mid) {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        low
    }

    fn before(&self, frame: f64, hitsound: bool, metronome: bool) -> Onsets {
        let hits = if hitsound {
            self.note_frames.partition_point(|&at| at < frame)
        } else {
            0
        };
        let (strong, weak) = if metronome {
            let tick = self.first_tick_at(frame);
            let idx = self.meters.partition_point(|m| m.start < tick);
            self.meters[..idx]
                .last()
                .map_or((0, 0), |m| m.counts_before(tick))
        } else {
            (0, 0)
        };
        Onsets { hits, strong, weak }
    }
}

struct Shared {
    source_rate: f64,
    frames: usize,
    clock: ArcSwap<Clock>,
    schedule: ArcSwap<Schedule>,
    rate: AtomicU32,
    // Bit zero enables the effect. A change also invalidates any queued tail,
    // even if a switch is turned off and back on between callbacks.
    hitsound: AtomicU64,
    metronome: AtomicU64,
    error: OnceLock<Error>,
}

impl Shared {
    fn new(source_rate: u32, frames: usize, chart: &ChartData) -> Self {
        let source_rate = f64::from(source_rate.max(1));
        Self {
            source_rate,
            frames,
            clock: ArcSwap::from_pointee(Clock::new(0.0, false, None)),
            schedule: ArcSwap::from_pointee(Schedule::new(chart, source_rate)),
            rate: AtomicU32::new(1.0_f32.to_bits()),
            hitsound: AtomicU64::new(1),
            metronome: AtomicU64::new(0),
            error: OnceLock::new(),
        }
    }

    fn fail(&self, error: Error) {
        let _ = self.error.set(error);
        self.clock.load().playing.store(false, Ordering::Release);
    }
}

pub struct Engine {
    // Dropping the stream stops its callback and releases the audio buffer.
    stream: Option<Stream>,
    shared: Arc<Shared>,
}

impl Engine {
    pub fn new(audio: Arc<AudioData>, chart: &ChartData) -> Self {
        Self::with_device(audio, chart, cpal::default_host().default_output_device())
    }

    /// Construct a seekable editing clock when no output device is available.
    pub fn without_device(audio: Arc<AudioData>, chart: &ChartData) -> Self {
        Self::with_device(audio, chart, None)
    }

    fn with_device(audio: Arc<AudioData>, chart: &ChartData, device: Option<Device>) -> Self {
        let shared = Arc::new(Shared::new(audio.sample_rate, audio.pcm.len() / 2, chart));
        let stream = device
            .ok_or_else(|| Error::from(ErrorKind::DeviceNotAvailable))
            .and_then(|device| open_stream(&device, audio, Arc::clone(&shared)));
        let stream = match stream {
            Ok(stream) => Some(stream),
            Err(error) => {
                shared.fail(error);
                None
            }
        };
        Self { stream, shared }
    }

    fn position(&self, clock: &Clock) -> (f64, Option<f64>) {
        let mixed = clock.frame();
        self.stream.as_ref().map_or((mixed, None), |s| {
            clock.audible.position(
                s.now(),
                mixed >= self.shared.frames as f64 && !clock.playing.load(Ordering::Acquire),
                mixed,
            )
        })
    }

    /// Song time at the DAC and, after natural EOF, time for the last judgement to fade.
    pub fn playback_time(&self) -> (f64, Option<f64>) {
        let clock = self.shared.clock.load();
        let (frame, tail) = self.position(&clock);
        let frame = self.song_frame(&clock, frame);
        (
            frame / self.shared.source_rate,
            tail.map(|t| t / self.shared.source_rate),
        )
    }

    pub fn time(&self) -> f64 {
        self.playback_time().0
    }

    fn song_frame(&self, clock: &Clock, frame: f64) -> f64 {
        match clock.region {
            Some(r) if clock.playing.load(Ordering::Acquire) => r.song_frame(frame),
            _ => frame,
        }
    }

    pub fn set_loop(&self, bounds: Option<(f64, f64)>) {
        let frame = |s: f64| {
            (s * self.shared.source_rate)
                .round()
                .clamp(0.0, self.shared.frames as f64)
        };
        let region = bounds
            .map(|(a, b)| LoopRange {
                start: frame(a),
                end: frame(b),
            })
            .filter(|r| r.start < r.end);
        if self.shared.clock.load().region == region {
            return;
        }
        self.shared.clock.rcu(|old| {
            Clock::new(
                self.song_frame(old, self.position(old).0),
                self.playing(old),
                region,
            )
        });
    }

    fn playing(&self, clock: &Clock) -> bool {
        clock.playing.load(Ordering::Acquire) || self.position(clock).0 < clock.frame()
    }

    pub fn is_playing(&self) -> bool {
        self.shared.error.get().is_none() && self.playing(&self.shared.clock.load())
    }

    pub fn toggle(&self) {
        self.toggle_with_lead_in(0.0);
    }

    pub fn toggle_with_lead_in(&self, approach_sec: f64) {
        if self.shared.error.get().is_some() || self.shared.frames == 0 {
            return;
        }
        self.shared.clock.rcu(|old| {
            let playing = !self.playing(old);
            let mut frame = self.song_frame(old, self.position(old).0);
            if playing
                && old.region.is_none()
                && (frame == 0.0 || frame >= self.shared.frames as f64)
            {
                let schedule = self.shared.schedule.load();
                let first = schedule.note_frames.partition_point(|&at| at < 0.0);
                frame = schedule
                    .note_frames
                    .get(first)
                    .filter(|&&at| at < self.shared.frames as f64)
                    .map_or(0.0, |at| {
                        (at - approach_sec * self.shared.source_rate).min(0.0)
                    });
            }
            Clock::new(frame, playing, old.region)
        });
    }

    pub fn pause(&self) {
        self.shared.clock.rcu(|old| {
            Clock::new(
                self.song_frame(old, self.position(old).0),
                false,
                old.region,
            )
        });
    }

    pub fn seek(&self, sec: f64) {
        let Some(frame) = self.clamp_frame(sec) else {
            return;
        };
        let end = self.shared.frames as f64;
        self.shared.clock.rcu(|old| {
            Clock::new(
                frame,
                (old.region.is_some() || frame < end) && self.playing(old),
                old.region,
            )
        });
    }

    /// Seek the playhead and, while paused, drive forward/reverse audio scrubbing
    /// across the traversed span. While playing, behaves identically to `seek`.
    pub fn scrub_to(&self, sec: f64) {
        let Some(frame) = self.clamp_frame(sec) else {
            return;
        };
        let end = self.shared.frames as f64;
        let has_error = self.shared.error.get().is_some();
        self.shared.clock.rcu(|old| {
            if self.playing(old) {
                return Clock::new(frame, old.region.is_some() || frame < end, old.region);
            }
            let old_frame = self.song_frame(old, self.position(old).0);
            if has_error || self.shared.frames == 0 || (frame - old_frame).abs() < 1e-9 {
                return Clock::new(frame, false, old.region);
            }
            let from = match old.scrub {
                Some(prev) if !old.scrub_consumed.load(Ordering::Acquire) => prev.from,
                _ => old_frame.max(0.0),
            };
            if (frame - from).abs() < 1e-9 {
                Clock::new(frame, false, old.region)
            } else {
                Clock::scrub(from, frame, old.region)
            }
        });
    }

    fn clamp_frame(&self, sec: f64) -> Option<f64> {
        if sec.is_nan() {
            return None;
        }
        let end = self.shared.frames as f64;
        let frame = if sec >= end / self.shared.source_rate {
            end
        } else {
            source_frame(sec, self.shared.source_rate).clamp(0.0, end)
        };
        Some(frame)
    }

    pub fn set_rate(&self, rate: f32) {
        if matches!(rate, 0.25 | 0.5 | 0.75 | 1.0) {
            self.shared.rate.store(rate.to_bits(), Ordering::Release);
        }
    }

    pub fn set_hitsound(&self, enabled: bool) {
        set_switch(&self.shared.hitsound, enabled);
    }

    pub fn set_metronome(&self, enabled: bool) {
        set_switch(&self.shared.metronome, enabled);
    }

    pub fn update_chart(&self, chart: &ChartData) {
        self.shared
            .schedule
            .store(Arc::new(Schedule::new(chart, self.shared.source_rate)));
    }

    pub fn device_error(&self) -> Option<String> {
        self.shared.error.get().map(ToString::to_string)
    }
}

fn set_switch(switch: &AtomicU64, enabled: bool) {
    let mut state = switch.load(Ordering::Relaxed);
    while state & 1 != u64::from(enabled) {
        match switch.compare_exchange_weak(
            state,
            state.wrapping_add(1),
            Ordering::Release,
            Ordering::Relaxed,
        ) {
            Ok(_) => break,
            Err(current) => state = current,
        }
    }
}

fn open_stream(
    device: &Device,
    audio: Arc<AudioData>,
    shared: Arc<Shared>,
) -> Result<Stream, Error> {
    let supported = device.default_output_config()?;
    let config = supported.config();
    if config.sample_rate == 0 || config.channels == 0 {
        return Err(ErrorKind::UnsupportedConfig.into());
    }
    match supported.sample_format() {
        SampleFormat::F32 => build_stream::<f32>(device, config, audio, shared),
        SampleFormat::F64 => build_stream::<f64>(device, config, audio, shared),
        SampleFormat::I8 => build_stream::<i8>(device, config, audio, shared),
        SampleFormat::I16 => build_stream::<i16>(device, config, audio, shared),
        SampleFormat::I24 => build_stream::<cpal::I24>(device, config, audio, shared),
        SampleFormat::I32 => build_stream::<i32>(device, config, audio, shared),
        SampleFormat::I64 => build_stream::<i64>(device, config, audio, shared),
        SampleFormat::U8 => build_stream::<u8>(device, config, audio, shared),
        SampleFormat::U16 => build_stream::<u16>(device, config, audio, shared),
        SampleFormat::U24 => build_stream::<cpal::U24>(device, config, audio, shared),
        SampleFormat::U32 => build_stream::<u32>(device, config, audio, shared),
        SampleFormat::U64 => build_stream::<u64>(device, config, audio, shared),
        format => Err(Error::with_message(
            ErrorKind::UnsupportedConfig,
            format!("不支持的音频输出格式 {format}"),
        )),
    }
}

fn build_stream<T: SizedSample + FromSample<f32>>(
    device: &Device,
    config: StreamConfig,
    audio: Arc<AudioData>,
    shared: Arc<Shared>,
) -> Result<Stream, Error> {
    let mut mixer = Mixer::new(
        config.sample_rate,
        usize::from(config.channels),
        Sounds::new(config.sample_rate),
    );
    let errors = Arc::clone(&shared);
    let stream = device.build_output_stream(
        config,
        move |output: &mut [T], info| {
            mixer.render_block(&shared, &audio.pcm, output, Some(info.timestamp()))
        },
        move |error| match error.kind() {
            ErrorKind::Xrun | ErrorKind::DeviceChanged | ErrorKind::RealtimeDenied => (),
            _ => errors.fail(error),
        },
        None,
    )?;
    stream.play()?;
    Ok(stream)
}

/// Circular accumulation in output frames. Coincident starts add a scaled
/// waveform once, and overlapping sounds retain every sample across callbacks.
struct OneShot {
    sound: Vec<f32>,
    tail: Vec<f32>,
    head: usize,
    remaining: usize,
}

impl OneShot {
    fn new(sound: Vec<f32>) -> Self {
        Self {
            tail: vec![0.0; sound.len()],
            sound,
            head: 0,
            remaining: 0,
        }
    }

    fn trigger(&mut self, gain: f32) {
        if gain == 0.0 {
            return;
        }
        let (front, back) = self.tail.split_at_mut(self.head);
        let (first, rest) = self.sound.split_at(back.len());
        for (buffer, sound) in [(back, first), (front, rest)] {
            for (out, sample) in buffer.iter_mut().zip(sound) {
                *out += gain * sample;
            }
        }
        self.remaining = self.sound.len();
    }

    fn next(&mut self) -> f32 {
        if self.remaining == 0 {
            return 0.0;
        }
        let sample = std::mem::take(&mut self.tail[self.head]);
        self.remaining -= 1;
        self.head += 1;
        if self.head == self.tail.len() {
            self.head = 0;
        }
        sample
    }

    fn clear(&mut self) {
        if self.remaining != 0 {
            self.tail.fill(0.0);
            self.remaining = 0;
        }
    }
}

const SCRUB_WINDOW_SEC: f64 = 0.075;
const SCRUB_MIN_SPEED: f64 = 0.35;
const SCRUB_MAX_SPEED: f64 = 3.0;
const SCRUB_MAX_LAG_SEC: f64 = 0.35;
const SCRUB_ATTACK_SEC: f64 = 0.004;
const SCRUB_RELEASE_SEC: f64 = 0.006;
const SCRUB_VEL_SLEW_SEC: f64 = 0.004;

#[derive(Default)]
struct ScrubState {
    active: bool,
    releasing: bool,
    pos: f64,
    target: f64,
    vel: f64,
    gain: f32,
}

impl ScrubState {
    fn reset(&mut self) {
        *self = Self::default();
    }

    fn update_target(&mut self, scrub: ScrubTarget, source_rate: f64) {
        if !self.active {
            self.active = true;
            self.releasing = false;
            self.pos = scrub.from;
            self.target = scrub.target;
            self.vel = 0.0;
            self.gain = 0.0;
        } else {
            self.target = scrub.target;
            self.releasing = false;
        }
        let max_lag = SCRUB_MAX_LAG_SEC * source_rate;
        let diff = self.target - self.pos;
        if diff.abs() > max_lag {
            self.pos = self.target - diff.signum() * max_lag;
        }
    }
}

struct Mixer {
    output_rate: f64,
    channels: usize,
    clock: Option<Arc<Clock>>,
    hit_switch: u64,
    meter_switch: u64,
    hit: OneShot,
    cube_hit: OneShot,
    strong: OneShot,
    weak: OneShot,
    scrub: ScrubState,
}

impl Mixer {
    fn new(output_rate: u32, channels: usize, sounds: Sounds) -> Self {
        Self {
            output_rate: f64::from(output_rate),
            channels,
            clock: None,
            hit_switch: 0,
            meter_switch: 0,
            hit: OneShot::new(sounds.hit),
            cube_hit: OneShot::new(sounds.cube_hit),
            strong: OneShot::new(sounds.strong),
            weak: OneShot::new(sounds.weak),
            scrub: ScrubState::default(),
        }
    }

    #[cfg(test)]
    fn render<T: SizedSample + FromSample<f32>>(
        &mut self,
        shared: &Shared,
        pcm: &[f32],
        output: &mut [T],
    ) {
        self.render_block(shared, pcm, output, None);
    }

    fn render_block<T: SizedSample + FromSample<f32>>(
        &mut self,
        shared: &Shared,
        pcm: &[f32],
        output: &mut [T],
        stamp: Option<cpal::OutputStreamTimestamp>,
    ) {
        let clock = shared.clock.load();
        let changed = self
            .clock
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(old, &clock));
        if changed {
            self.clock = Some(Arc::clone(&clock));
        }
        let hit_switch = shared.hitsound.load(Ordering::Acquire);
        let meter_switch = shared.metronome.load(Ordering::Acquire);
        let schedule = shared.schedule.load();
        let (hit, inactive) = if schedule.key_count == 6 {
            (&mut self.cube_hit, &mut self.hit)
        } else {
            (&mut self.hit, &mut self.cube_hit)
        };
        inactive.clear();
        let playing = clock.playing.load(Ordering::Acquire);
        let continuing_scrub = !playing && clock.scrub.is_some();
        if changed {
            if let Some(scrub) = clock.scrub {
                clock.scrub_consumed.store(true, Ordering::Release);
                self.scrub.update_target(scrub, shared.source_rate);
            } else {
                self.scrub.reset();
            }
        }
        if (changed && !continuing_scrub) || self.hit_switch != hit_switch {
            hit.clear();
        }
        if (changed && !continuing_scrub) || self.meter_switch != meter_switch {
            self.strong.clear();
            self.weak.clear();
        }
        self.hit_switch = hit_switch;
        self.meter_switch = meter_switch;
        if shared.error.get().is_some() {
            self.scrub.reset();
            output.fill(T::EQUILIBRIUM);
            return;
        }
        let ringing = hit.remaining != 0 || self.strong.remaining != 0 || self.weak.remaining != 0;
        if !playing && self.scrub.active {
            Self::render_scrub(
                &mut self.scrub,
                self.output_rate,
                self.channels,
                shared,
                &clock,
                &schedule,
                hit_switch & 1 != 0,
                hit,
                &mut self.strong,
                &mut self.weak,
                pcm,
                output,
            );
            return;
        }
        if !playing && !ringing {
            output.fill(T::EQUILIBRIUM);
            return;
        }

        let start = clock.frame();
        let speed = f32::from_bits(shared.rate.load(Ordering::Acquire));
        let step = f64::from(speed) * shared.source_rate / self.output_rate;
        let end_frame = shared.frames as f64;
        let region = clock.region.filter(|_| playing);
        let position = |i: usize| {
            let raw = start + i as f64 * step;
            if region.is_some() {
                raw
            } else {
                raw.min(end_frame)
            }
        };
        let end = if playing {
            position(output.len() / self.channels)
        } else {
            start
        };
        let song_counts =
            |pos: f64| schedule.before(pos.max(0.0), hit_switch & 1 != 0, meter_switch & 1 != 0);
        let per_turn = region.map(|r| {
            let a = song_counts(r.start);
            let b = song_counts(r.end);
            Onsets {
                hits: b.hits - a.hits,
                strong: b.strong - a.strong,
                weak: b.weak - a.weak,
            }
        });
        let counts = |pos| {
            if let (Some(r), Some(c)) = (region, per_turn) {
                let turns = r.turns(pos);
                let current = song_counts(r.song_frame(pos));
                Onsets {
                    hits: current
                        .hits
                        .saturating_add(c.hits.saturating_mul(turns as usize)),
                    strong: current
                        .strong
                        .saturating_add(c.strong.saturating_mul(turns)),
                    weak: current.weak.saturating_add(c.weak.saturating_mul(turns)),
                }
            } else {
                song_counts(pos)
            }
        };
        let mut onsets = counts(start);
        let through = counts(end);
        // dasp's 24-bit integer conversion expects an exclusive upper bound.
        let ceiling = if T::FORMAT.is_float() {
            1.0
        } else {
            1.0_f32.next_down()
        };
        let (stereo, _) = pcm.as_chunks::<2>();
        let mut frames = output.chunks_exact_mut(self.channels);
        for (i, frame) in frames.by_ref().enumerate() {
            if onsets != through {
                let next = counts(position(i + 1));
                let heads = next.hits - onsets.hits;
                if heads > 0 {
                    // Accent simultaneous heads without multiplying the transient by eight.
                    hit.trigger(1.0 + 0.22 * (heads - 1).min(3) as f32);
                }
                self.strong.trigger((next.strong - onsets.strong) as f32);
                self.weak.trigger((next.weak - onsets.weak) as f32);
                onsets = next;
            }
            let effect = hit.next() + self.strong.next() + self.weak.next();
            let raw = position(i);
            let pos = region.map_or(raw, |r| r.song_frame(raw));
            let (left, right) = if playing && (0.0..end_frame).contains(&pos) {
                stereo_at(stereo, pos, region)
            } else {
                (0.0, 0.0)
            };
            let output_sample = |s: f32| T::from_sample((s + effect).clamp(-1.0, ceiling));
            if frame.len() == 1 {
                frame[0] = output_sample(0.5 * left + 0.5 * right);
            } else {
                frame[0] = output_sample(left);
                frame[1] = output_sample(right);
                frame[2..].fill(T::EQUILIBRIUM);
            }
        }
        frames.into_remainder().fill(T::EQUILIBRIUM);
        if !Arc::ptr_eq(&clock, &shared.clock.load()) || shared.error.get().is_some() {
            output.fill(T::EQUILIBRIUM);
        } else if playing {
            if let Some(stamp) = stamp {
                clock
                    .audible
                    .queue(stamp, start, end, shared.source_rate * f64::from(speed));
            }
            clock.publish(end, region.is_none() && end >= end_frame);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_scrub<T: SizedSample + FromSample<f32>>(
        scrub: &mut ScrubState,
        output_rate: f64,
        channels: usize,
        shared: &Shared,
        clock: &Arc<Clock>,
        schedule: &Schedule,
        hitsound_enabled: bool,
        hit: &mut OneShot,
        strong: &mut OneShot,
        weak: &mut OneShot,
        pcm: &[f32],
        output: &mut [T],
    ) {
        let ceiling = if T::FORMAT.is_float() {
            1.0
        } else {
            1.0_f32.next_down()
        };
        let end_frame = shared.frames as f64;
        let ratio = shared.source_rate / output_rate;
        let min_step = SCRUB_MIN_SPEED * ratio;
        let max_step = SCRUB_MAX_SPEED * ratio;
        let window_frames = (SCRUB_WINDOW_SEC * output_rate).max(1.0);
        let attack_step = (1.0 / (SCRUB_ATTACK_SEC * output_rate).max(1.0)) as f32;
        let release_step = (1.0 / (SCRUB_RELEASE_SEC * output_rate).max(1.0)) as f32;
        let slew = 1.0 - (-1.0 / (SCRUB_VEL_SLEW_SEC * output_rate).max(1.0)).exp();
        let (stereo, _) = pcm.as_chunks::<2>();
        let mut frames = output.chunks_exact_mut(channels);
        for frame in frames.by_ref() {
            let mut sample_pos = None;
            if scrub.active {
                let diff = scrub.target - scrub.pos;
                if !scrub.releasing {
                    if diff.abs() <= min_step * 0.5 {
                        scrub.pos = scrub.target;
                        scrub.releasing = true;
                        scrub.gain = (scrub.gain - release_step).max(0.0);
                        sample_pos = Some(scrub.pos);
                        if scrub.gain == 0.0 {
                            scrub.active = false;
                            scrub.vel = 0.0;
                        }
                    } else {
                        let raw = diff / window_frames;
                        let desired = raw.signum() * raw.abs().clamp(min_step, max_step);
                        if scrub.gain == 0.0 {
                            scrub.vel = desired;
                        } else {
                            scrub.vel += (desired - scrub.vel) * slew;
                        }
                        let old_pos = scrub.pos;
                        let mut next_pos = (old_pos + scrub.vel).clamp(0.0, end_frame);
                        if (diff > 0.0 && scrub.vel > 0.0 && next_pos >= scrub.target)
                            || (diff < 0.0 && scrub.vel < 0.0 && next_pos <= scrub.target)
                        {
                            next_pos = scrub.target;
                            scrub.releasing = true;
                        }
                        if hitsound_enabled && (next_pos - old_pos).abs() > 0.0 {
                            let lo = old_pos.min(next_pos).max(0.0);
                            let hi = old_pos.max(next_pos).max(0.0);
                            let heads = schedule
                                .before(hi, true, false)
                                .hits
                                .saturating_sub(schedule.before(lo, true, false).hits);
                            if heads > 0 {
                                hit.trigger(1.0 + 0.22 * (heads - 1).min(3) as f32);
                            }
                        }
                        sample_pos = Some(if scrub.vel < 0.0 { next_pos } else { old_pos });
                        scrub.pos = next_pos;
                        scrub.gain = (scrub.gain + attack_step).min(1.0);
                    }
                } else {
                    scrub.gain = (scrub.gain - release_step).max(0.0);
                    sample_pos = Some(scrub.pos);
                    if scrub.gain == 0.0 {
                        scrub.active = false;
                        scrub.vel = 0.0;
                    }
                }
            }
            let effect = hit.next() + strong.next() + weak.next();
            let (left, right) = if scrub.gain > 0.0 && !stereo.is_empty() {
                sample_pos
                    .filter(|pos| (0.0..=end_frame).contains(pos))
                    .map_or((0.0, 0.0), |pos| {
                        let max_index = (stereo.len() - 1) as f64;
                        let clamped = pos.clamp(0.0, max_index);
                        let (l, r) = stereo_at(stereo, clamped, None);
                        (l * scrub.gain, r * scrub.gain)
                    })
            } else {
                (0.0, 0.0)
            };
            let output_sample = |s: f32| T::from_sample((s + effect).clamp(-1.0, ceiling));
            if frame.len() == 1 {
                frame[0] = output_sample(0.5 * left + 0.5 * right);
            } else {
                frame[0] = output_sample(left);
                frame[1] = output_sample(right);
                frame[2..].fill(T::EQUILIBRIUM);
            }
        }
        frames.into_remainder().fill(T::EQUILIBRIUM);
        let latest = shared.clock.load();
        if shared.error.get().is_some() || (!Arc::ptr_eq(clock, &latest) && latest.scrub.is_none())
        {
            scrub.reset();
            output.fill(T::EQUILIBRIUM);
        }
    }
}

fn stereo_at(pcm: &[[f32; 2]], pos: f64, region: Option<LoopRange>) -> (f32, f32) {
    let index = pos as usize;
    let fraction = (pos - index as f64) as f32;
    let a = pcm[index];
    let next = region.map_or((index + 1).min(pcm.len() - 1), |r| {
        if index + 1 >= r.end as usize {
            r.start as usize
        } else {
            index + 1
        }
    });
    let b = pcm[next];
    let interpolate = |ch: usize| a[ch] * (1.0 - fraction) + b[ch] * fraction;
    (interpolate(0), interpolate(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BpmEvent, GridKind, Note, TICKS_PER_BEAT, TimeSignatureEvent};

    // Tests drive the same callback as CPAL, advancing only when they supply frames.
    fn engine(chart: &ChartData, rate: u32, frames: usize) -> Engine {
        Engine {
            stream: None,
            shared: Arc::new(Shared::new(rate, frames, chart)),
        }
    }

    fn pulses() -> Sounds {
        Sounds {
            hit: vec![0.1],
            cube_hit: vec![0.15],
            strong: vec![0.4],
            weak: vec![0.2],
        }
    }

    fn signature(tick: i64, numerator: u32, denominator: u32) -> TimeSignatureEvent {
        TimeSignatureEvent {
            tick,
            numerator,
            denominator,
        }
    }

    fn samples(actual: &[f32], expected: &[f32]) {
        assert_eq!(actual.len(), expected.len());
        for (i, (actual, expected)) in actual.iter().zip(expected).enumerate() {
            assert!(
                (actual - expected).abs() < 1e-6,
                "frame {i}: {actual} != {expected}"
            );
        }
    }

    #[test]
    fn missing_device_preserves_the_editing_clock() {
        let chart = ChartData::default();
        let audio = Arc::new(AudioData::from_stereo(vec![0.0; 8], 4).unwrap());
        let engine = Engine::with_device(audio, &chart, None);
        assert!(engine.device_error().is_some());
        engine.seek(0.3125);
        engine.toggle();
        engine.set_rate(0.25);
        engine.set_metronome(true);
        engine.set_hitsound(false);
        engine.update_chart(&chart);
        assert!(!engine.is_playing());
        assert_eq!(engine.time(), 0.3125);
        engine.seek(f64::NAN);
        assert_eq!(engine.time(), 0.3125);
        engine.seek(f64::INFINITY);
        assert_eq!(engine.time(), 1.0);
        engine.seek(-10.0);
        engine.pause();
        assert_eq!(engine.time(), 0.0);
    }

    #[test]
    fn interpolation_and_clock_follow_the_source_and_output_rates() {
        let engine = engine(&ChartData::default(), 4, 4);
        let mut mixer = Mixer::new(8, 2, pulses());
        let pcm = [0.0, 0.5, 0.25, 0.25, 0.5, 0.0, 0.75, -0.25];
        for speed in [0.25, 0.5, 0.75, 1.0] {
            engine.seek(0.125);
            engine.set_rate(speed);
            engine.toggle();
            let mut output = [0.0_f32; 6];
            mixer.render(&engine.shared, &pcm, &mut output);
            for (i, frame) in output.as_chunks::<2>().0.iter().enumerate() {
                let left = (0.5 + i as f32 * 0.5 * speed) / 4.0;
                samples(frame, &[left, 0.5 - left]);
            }
            engine.pause();
            assert_eq!(engine.time(), 0.125 + 3.0 * f64::from(speed) / 8.0);
            mixer.render(&engine.shared, &pcm, &mut output);
            assert_eq!(output, [0.0; 6]);
            assert_eq!(engine.time(), 0.125 + 3.0 * f64::from(speed) / 8.0);
        }
    }

    #[test]
    fn overlapping_hits_span_callbacks_and_ring_out_after_the_last_source_frame() {
        let mut chart = ChartData::default();
        chart.settings.offset_ms = 125.0;
        chart.notes = vec![
            Note::tap(4, 3, 960), // Exactly at EOF, outside the last interval.
            Note::hold(1, 0, 0, 1920),
            Note::tap(2, 1, 0),
            Note::tap(3, 2, 480),
        ];
        let engine = engine(&chart, 8, 3);
        let mut sounds = pulses();
        sounds.hit = vec![0.10, 0.06, 0.02];
        let mut mixer = Mixer::new(8, 1, sounds);
        engine.toggle();
        let pcm = [0.0; 6];
        let mut out = [0.0_f32; 6];
        mixer.render(&engine.shared, &pcm, &mut out[..1]);
        mixer.render(&engine.shared, &pcm, &mut out[1..3]);
        assert!(!engine.is_playing());
        assert_eq!(engine.time(), 0.375);
        mixer.render(&engine.shared, &pcm, &mut out[3..]);
        samples(&out, &[0.0, 0.122, 0.1732, 0.0844, 0.02, 0.0]);
        engine.toggle();
        assert_eq!(engine.time(), 0.0);
        assert!(engine.is_playing());
    }

    #[test]
    fn metronome_follows_partial_bars_new_denominators_and_tempo_changes() {
        let mut chart = ChartData::default();
        chart.settings.offset_ms = 125.0;
        chart.time_signature_events.push(signature(2400, 3, 8));
        chart.bpm_events.push(BpmEvent {
            tick: 3360,
            bpm: 60.0,
        });
        let engine = engine(&chart, 8, 20);
        let mut mixer = Mixer::new(8, 1, pulses());
        engine.set_metronome(true);
        engine.toggle();
        let mut out = [0.0_f32; 18];
        mixer.render(&engine.shared, &[0.0; 40], &mut out[..6]);
        mixer.render(&engine.shared, &[0.0; 40], &mut out[6..]);
        let mut expected = [0.0; 18];
        for i in [1, 6, 16] {
            expected[i] = 0.4;
        }
        for i in [5, 8, 12] {
            expected[i] = 0.2;
        }
        samples(&out, &expected);
    }

    #[test]
    fn half_open_meter_counts_agree_with_the_chart_grid_at_roundoff_boundaries() {
        let mut chart = ChartData::default();
        chart.settings.offset_ms = -173.125;
        chart.bpm_events = vec![
            BpmEvent {
                tick: 0,
                bpm: 137.75,
            },
            BpmEvent {
                tick: 2533,
                bpm: 99.9,
            },
        ];
        chart.time_signature_events = vec![
            signature(0, 7, 16),
            signature(1201, 6, 8),
            signature(8349, 3, 2),
        ];
        let schedule = Schedule::new(&chart, 1.0);
        let reference: Vec<_> = chart
            .beat_lines(0, 32_000)
            .map(|line| {
                (
                    chart.tick_to_sec(line.tick),
                    matches!(line.kind, GridKind::Measure(_)),
                )
            })
            .collect();
        for &(time, _) in &reference {
            for sec in [time.next_down(), time, time.next_up()] {
                let counts = schedule.before(sec, false, true);
                let strong = reference
                    .iter()
                    .filter(|&&(t, accent)| t < sec && accent)
                    .count();
                let weak = reference
                    .iter()
                    .filter(|&&(t, accent)| t < sec && !accent)
                    .count();
                assert_eq!((counts.strong, counts.weak), (strong as u64, weak as u64));
            }
        }
    }

    #[test]
    fn seek_to_an_onset_and_exact_44100_hz_frame_boundaries_are_inclusive() {
        let rate = 44_100;
        let mut chart = ChartData::default();
        chart.notes.push(Note::tap(1, 0, 0));
        chart.settings.offset_ms = 14.25;
        let sec = chart.tick_to_sec(0);
        assert!(sec * f64::from(rate) / f64::from(rate) > sec);
        let engine = engine(&chart, rate, 1000);
        let mut mixer = Mixer::new(rate, 1, pulses());
        let pcm = [0.0; 2000];
        engine.seek(sec);
        engine.set_metronome(true);
        engine.toggle();
        let mut onset = [0.0_f32];
        mixer.render(&engine.shared, &pcm, &mut onset);
        samples(&onset, &[0.5]);

        chart.settings.offset_ms = (15.0 / f64::from(rate)) * 1000.0;
        assert!(chart.tick_to_sec(0) * f64::from(rate) < 15.0);
        engine.update_chart(&chart);
        engine.seek(0.0);
        let mut before = [0.0_f32; 15];
        mixer.render(&engine.shared, &pcm, &mut before);
        samples(&before, &[0.0; 15]);
        mixer.render(&engine.shared, &pcm, &mut onset);
        samples(&onset, &[0.5]);
    }

    #[test]
    fn a_trillion_beats_in_one_second_does_not_starve_the_next_measure() {
        let beats = 1_000_000_000_000_i64;
        let change = beats * TICKS_PER_BEAT;
        let mut chart = ChartData::default();
        chart.bpm_events[0].bpm = 60.0 * beats as f64;
        chart.bpm_events.push(BpmEvent {
            tick: change,
            bpm: 60.0,
        });
        chart.time_signature_events.push(signature(change, 3, 8));
        let engine = engine(&chart, 8, 16);
        let counts = engine.shared.schedule.load().before(8.0, false, true);
        assert_eq!(counts.strong, beats as u64 / 4);
        assert_eq!(counts.weak, beats as u64 * 3 / 4);
        engine.set_metronome(true);
        engine.toggle();
        let mut mixer = Mixer::new(8, 1, pulses());
        let mut out = [0.0_f32; 16];
        mixer.render(&engine.shared, &[0.0; 32], &mut out);
        samples(&out[..8], &[1.0; 8]);
        samples(&out[8..], &[0.4, 0.0, 0.0, 0.0, 0.2, 0.0, 0.0, 0.0]);
        assert_eq!(engine.time(), 2.0);
    }

    #[test]
    fn stale_callback_cannot_overwrite_a_seek_pause_or_restarted_clock() {
        let engine = engine(&ChartData::default(), 8, 16);
        engine.toggle();
        let in_flight = engine.shared.clock.load_full();
        engine.seek(0.625);
        in_flight.publish(16.0, true);
        assert!(engine.is_playing());
        assert_eq!(engine.time(), 0.625);
        let in_flight = engine.shared.clock.load_full();
        engine.pause();
        engine.toggle();
        in_flight.publish(12.0, false);
        assert_eq!(engine.time(), 0.625);
        assert!(engine.is_playing());
        engine.shared.fail(ErrorKind::DeviceNotAvailable.into());
        engine.seek(0.25);
        engine.toggle();
        assert!(!engine.is_playing());
        assert_eq!(engine.time(), 0.25);
        assert!(engine.device_error().is_some());
    }

    #[test]
    fn loop_wraps_inside_buffers_and_retriggers_only_half_open_onsets() {
        let mut chart = ChartData::default();
        chart
            .notes
            .extend([Note::tap(1, 0, 960), Note::tap(2, 0, 2400)]);
        let engine = engine(&chart, 8, 8);
        let mut mixer = Mixer::new(8, 1, pulses());
        let pcm: Vec<_> = (0..8).flat_map(|i| [i as f32 * 0.05; 2]).collect();
        engine.set_loop(Some((0.25, 0.625)));
        engine.toggle();
        let mut out = [0_f32; 8];
        mixer.render(&engine.shared, &pcm, &mut out);
        samples(&out, &[0.2, 0.15, 0.2, 0.2, 0.15, 0.2, 0.2, 0.15]);
        assert_eq!(engine.time(), 0.5);
        assert!(engine.is_playing());
        engine.pause();
        assert_eq!(engine.time(), 0.5);
        engine.set_rate(0.5);
        engine.toggle();
        mixer.render(&engine.shared, &pcm, &mut out[..4]);
        samples(&out[..4], &[0.2, 0.15, 0.2, 0.125]);
        engine.set_loop(None);
        assert_eq!(engine.time(), 0.375);
        mixer.render(&engine.shared, &pcm, &mut [0_f32; 12]);
        assert!(!engine.is_playing());
        assert_eq!(engine.time(), 1.);
    }

    #[test]
    fn switches_and_transport_discard_only_their_pending_tails() {
        let mut chart = ChartData::default();
        chart.notes.push(Note::tap(1, 0, 0));
        let engine = engine(&chart, 8, 16);
        let sounds = Sounds {
            hit: vec![0.1, 0.08, 0.06],
            cube_hit: vec![0.15],
            strong: vec![0.4, 0.3, 0.2],
            weak: vec![0.2],
        };
        let mut mixer = Mixer::new(8, 1, sounds);
        let mut next = || {
            let mut out = [0.0_f32];
            mixer.render(&engine.shared, &[0.0; 32], &mut out);
            out[0]
        };
        engine.set_metronome(true);
        engine.toggle();
        samples(&[next()], &[0.5]);
        engine.set_hitsound(false);
        engine.set_hitsound(true);
        samples(&[next()], &[0.3]);
        engine.pause();
        engine.toggle();
        samples(&[next()], &[0.0]);
        engine.seek(0.0);
        samples(&[next()], &[0.5]);
        engine.set_metronome(false);
        engine.set_metronome(true);
        samples(&[next()], &[0.08]);
        engine.seek(0.375);
        samples(&[next()], &[0.0]);
        engine.set_metronome(false);
        chart.notes = vec![Note::hold(4, 1, 1920, 480)];
        engine.update_chart(&chart);
        samples(&[next(), next(), next(), next()], &[0.1, 0.08, 0.06, 0.0]);
    }

    #[test]
    fn opening_lead_in_runs_silently_until_pcm_and_first_head_start_together() {
        let chart = ChartData {
            notes: vec![Note::tap(1, 0, 0)],
            ..Default::default()
        };
        let engine = engine(&chart, 8, 16);
        let mut mixer = Mixer::new(8, 1, pulses());
        engine.toggle_with_lead_in(0.5);
        assert_eq!(engine.time(), -0.5);
        let mut out = [0.0; 6];
        mixer.render(&engine.shared, &[0.3; 32], &mut out);
        samples(&out, &[0.0, 0.0, 0.0, 0.0, 0.4, 0.3]);
        engine.pause();
        engine.toggle_with_lead_in(0.5);
        assert_eq!(engine.time(), 0.25);
    }

    #[test]
    fn key_count_edit_changes_hit_voice_and_discards_the_old_tail() {
        let mut chart = ChartData {
            notes: vec![Note::tap(1, 0, 0), Note::tap(2, 1, 960)],
            ..Default::default()
        };
        let engine = engine(&chart, 8, 8);
        let mut sounds = pulses();
        sounds.hit = vec![0.1; 4];
        let mut mixer = Mixer::new(8, 1, sounds);
        let mut out = [0.0; 4];
        engine.toggle();
        mixer.render(&engine.shared, &[0.0; 16], &mut out[..1]);
        chart.settings.key_count = 6;
        engine.update_chart(&chart);
        mixer.render(&engine.shared, &[0.0; 16], &mut out[1..]);
        samples(&out, &[0.1, 0.0, 0.15, 0.0]);
    }

    #[test]
    fn output_handles_mono_extra_channels_and_unsigned_pcm_silence() {
        let chart = ChartData::default();
        let engine = engine(&chart, 8, 1);
        let mut mono = Mixer::new(8, 1, pulses());
        engine.toggle();
        let pcm = [-0.5, 0.25];
        let mut out = [0.0_f32];
        mono.render(&engine.shared, &pcm, &mut out);
        samples(&out, &[-0.125]);
        let mut surround = Mixer::new(8, 4, pulses());
        let mut out = [0_u16; 9];
        engine.toggle();
        surround.render(&engine.shared, &pcm, &mut out);
        assert_eq!(
            out,
            [
                16384, 40960, 32768, 32768, 32768, 32768, 32768, 32768, 32768
            ]
        );
    }

    #[test]
    fn paused_scrub_plays_forward_and_reverse_audio_and_triggers_hitsounds() {
        let rate = 44_100;
        let frames = rate as usize;
        let mut chart = ChartData::default();
        chart.notes.push(Note::tap(1, 0, 960)); // 0.25s at 120 BPM
        let engine = engine(&chart, rate, frames);
        let mut sounds = pulses();
        sounds.hit = vec![0.25; 8];
        let mut mixer = Mixer::new(rate, 1, sounds);
        // Linear ramp so forward samples strictly increase and reverse samples strictly decrease.
        let pcm: Vec<f32> = (0..frames)
            .flat_map(|i| {
                let v = i as f32 / frames as f32 * 0.5;
                [v, v]
            })
            .collect();

        // Coalesce two scrub steps before the audio callback runs: 0.10s -> 0.20s -> 0.30s.
        engine.seek(0.10);
        engine.scrub_to(0.20);
        engine.scrub_to(0.30);
        assert!(!engine.is_playing());
        assert!((engine.time() - 0.30).abs() < 1e-6);

        let mut forward = vec![0.0_f32; (rate as usize) / 2];
        mixer.render(&engine.shared, &pcm, &mut forward);
        // Hitsound at 0.25s was crossed, so peak exceeds max ramp value at 0.30s (0.15).
        let peak = forward.iter().copied().fold(0.0_f32, f32::max);
        assert!(
            peak > 0.25,
            "expected hitsound during forward scrub, got peak {peak}"
        );
        // Once settled, subsequent output is silent.
        let mut tail = vec![0.0_f32; 512];
        mixer.render(&engine.shared, &pcm, &mut tail);
        assert!(tail.iter().all(|&s| s == 0.0));

        // Disable hitsound and compare steady-region slopes for forward vs reverse scrub.
        engine.set_hitsound(false);
        engine.seek(0.20);
        engine.scrub_to(0.35);
        let mut fwd = vec![0.0_f32; 4096];
        mixer.render(&engine.shared, &pcm, &mut fwd);
        // After the ~4ms (176-sample) attack ramp, samples strictly increase.
        assert!(fwd[1500] > fwd[400] && fwd[400] > 0.0);

        engine.seek(0.35);
        engine.scrub_to(0.20);
        assert!(!engine.is_playing());
        assert!((engine.time() - 0.20).abs() < 1e-6);
        let mut rev = vec![0.0_f32; 4096];
        mixer.render(&engine.shared, &pcm, &mut rev);
        // After the ~4ms attack ramp, reverse scrub walks backward down the ramp.
        assert!(rev[400] > rev[1500] && rev[1500] > 0.0);

        // Non-scrub seek or pause immediately silences an active scrub.
        engine.seek(0.20);
        let mut silent = vec![0.0_f32; 256];
        mixer.render(&engine.shared, &pcm, &mut silent);
        assert!(silent.iter().all(|&s| s == 0.0));

        // While playing, scrub_to preserves playback just like seek.
        engine.toggle();
        assert!(engine.is_playing());
        engine.scrub_to(0.40);
        assert!(engine.is_playing());
        assert!((engine.time() - 0.40).abs() < 1e-6);
    }
}
