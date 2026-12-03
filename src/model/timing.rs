use super::{BpmEvent, ChartData, TimeSignatureEvent};
use std::{iter, ops::Range};

pub const TICKS_PER_BEAT: i64 = 1920;
pub const DIVISORS: [u32; 8] = [4, 8, 12, 16, 24, 32, 48, 64];
const WHOLE_NOTE_TICKS: i64 = 4 * TICKS_PER_BEAT;
const TICKS_PER_SECOND_AT_ONE_BPM: f64 = TICKS_PER_BEAT as f64 / 60.0;
const TICK_END: u64 = i64::MAX as u64 + 1;
const MAX_GRID_LINES: usize = 65_536;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GridKind {
    Measure(i64),
    Beat,
    Subdivision,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct GridLine {
    pub tick: i64,
    pub kind: GridKind,
}

pub fn snap_ticks(snap_divisor: u32) -> i64 {
    if DIVISORS.contains(&snap_divisor) {
        WHOLE_NOTE_TICKS / i64::from(snap_divisor)
    } else {
        TICKS_PER_BEAT
    }
}

/// Snap to a multiple of the grid interval within the representable chart range.
pub fn snap_tick(raw_tick: f64, snap_divisor: u32) -> i64 {
    let step = snap_ticks(snap_divisor);
    let count = (raw_tick.max(0.0) / step as f64).round() as i64;
    count.min(i64::MAX / step) * step
}

/// A metrical beat uses the note value given by the signature's denominator.
pub fn beat_ticks(denominator: u32) -> i64 {
    match denominator {
        2 | 4 | 8 | 16 => WHOLE_NOTE_TICKS / i64::from(denominator),
        _ => TICKS_PER_BEAT,
    }
}

pub fn measure_ticks(numerator: u32, denominator: u32) -> i64 {
    i64::from(numerator.max(1)) * beat_ticks(denominator)
}

#[derive(Clone, Copy, Debug)]
struct TempoSegment {
    tick: i64,
    elapsed_sec: f64,
    bpm: f64,
}

impl TempoSegment {
    fn elapsed_at(self, tick: i64) -> f64 {
        let delta = (tick - self.tick) as f64 / TICKS_PER_SECOND_AT_ONE_BPM / self.bpm;
        self.elapsed_sec + delta
    }

    fn tick_at(self, sec: f64, offset_sec: f64) -> f64 {
        let delta = sec - (offset_sec + self.elapsed_sec);
        self.tick as f64 + delta * self.bpm * TICKS_PER_SECOND_AT_ONE_BPM
    }
}

fn tempo_segments(events: &[BpmEvent]) -> (TempoSegment, impl Iterator<Item = TempoSegment> + '_) {
    let first = TempoSegment {
        tick: 0,
        elapsed_sec: 0.0,
        bpm: events.first().map_or(120.0, |e| e.bpm),
    };
    let changes = events.iter().skip(1).scan(first, |previous, event| {
        *previous = TempoSegment {
            tick: event.tick,
            elapsed_sec: previous.elapsed_at(event.tick),
            bpm: event.bpm,
        };
        Some(*previous)
    });
    (first, changes)
}

/// Immutable prefix times for bulk note conversion or allocation-free audio thread queries.
/// Build once after a tempo or offset edit. Each lookup is a binary search.
#[derive(Clone, Debug)]
pub struct TempoMap {
    segments: Vec<TempoSegment>,
    offset_sec: f64,
}

impl TempoMap {
    pub fn new(events: &[BpmEvent], offset_ms: f64) -> Self {
        let (first, changes) = tempo_segments(events);
        Self {
            segments: iter::once(first).chain(changes).collect(),
            offset_sec: offset_ms / 1000.0,
        }
    }

    fn segment_at_tick(&self, tick: i64) -> TempoSegment {
        let end = self.segments.partition_point(|s| s.tick <= tick);
        self.segments[end.saturating_sub(1)]
    }

    pub fn tick_to_sec(&self, tick: i64) -> f64 {
        self.offset_sec + self.segment_at_tick(tick).elapsed_at(tick)
    }

    pub fn sec_to_tick_f64(&self, sec: f64) -> f64 {
        let end = self
            .segments
            .partition_point(|s| self.offset_sec + s.elapsed_sec <= sec);
        self.segments[end.saturating_sub(1)].tick_at(sec, self.offset_sec)
    }

    pub fn bpm_at(&self, tick: i64) -> f64 {
        self.segment_at_tick(tick).bpm
    }
}

#[derive(Clone, Copy)]
struct MeterSegment {
    start: u64,
    end: u64,
    first_measure: i64,
    beat_ticks: u64,
    measure_ticks: u64,
}

impl MeterSegment {
    fn position(self, tick: u64) -> (i64, u32) {
        let delta = tick - self.start;
        let measure = self.first_measure + (delta / self.measure_ticks) as i64;
        let beat = (delta % self.measure_ticks / self.beat_ticks) as u32 + 1;
        (measure, beat)
    }

    fn beats(self, window: Range<u64>) -> impl Iterator<Item = GridLine> {
        let local_start = window.start.saturating_sub(self.start);
        let first = self.start + local_start.next_multiple_of(self.beat_ticks);
        (first..window.end.min(self.end))
            .step_by(self.beat_ticks as usize)
            .map(move |tick| {
                let (measure, beat) = self.position(tick);
                let kind = if beat == 1 {
                    GridKind::Measure(measure)
                } else {
                    GridKind::Beat
                };
                GridLine {
                    tick: tick as i64,
                    kind,
                }
            })
    }
}

fn meter_segments(events: &[TimeSignatureEvent]) -> impl Iterator<Item = MeterSegment> + '_ {
    const FOUR_FOUR: TimeSignatureEvent = TimeSignatureEvent {
        tick: 0,
        numerator: 4,
        denominator: 4,
    };
    let (first, changes) = events.split_first().unwrap_or((&FOUR_FOUR, &[]));
    let signatures = iter::once(first).chain(changes);
    let ends = changes
        .iter()
        .map(|e| e.tick as u64)
        .chain(iter::once(TICK_END));
    let mut first_measure = 1;
    signatures.zip(ends).map(move |(event, end)| {
        let segment = MeterSegment {
            start: event.tick as u64,
            end,
            first_measure,
            beat_ticks: beat_ticks(event.denominator) as u64,
            measure_ticks: measure_ticks(event.numerator, event.denominator) as u64,
        };
        // Even a partially played measure consumes its number at a signature change.
        first_measure += (end - segment.start).div_ceil(segment.measure_ticks) as i64;
        segment
    })
}

// Unsigned internal bounds can represent the exclusive end after i64::MAX.
fn tick_window(start: i64, end: i64) -> Range<u64> {
    start.max(0) as u64..u64::try_from(end).map_or(0, |end| end + 1)
}

impl ChartData {
    pub fn tempo_map(&self) -> TempoMap {
        TempoMap::new(&self.bpm_events, self.settings.offset_ms)
    }

    pub fn tick_to_sec(&self, tick: i64) -> f64 {
        let (first, changes) = tempo_segments(&self.bpm_events);
        let segment = changes
            .take_while(|s| s.tick <= tick)
            .last()
            .unwrap_or(first);
        self.settings.offset_ms / 1000.0 + segment.elapsed_at(tick)
    }

    pub fn sec_to_tick_f64(&self, sec: f64) -> f64 {
        let offset_sec = self.settings.offset_ms / 1000.0;
        let (first, changes) = tempo_segments(&self.bpm_events);
        let segment = changes
            .take_while(|s| offset_sec + s.elapsed_sec <= sec)
            .last()
            .unwrap_or(first);
        segment.tick_at(sec, offset_sec)
    }

    pub fn bpm_at(&self, tick: i64) -> f64 {
        let end = self.bpm_events.partition_point(|e| e.tick <= tick);
        self.bpm_events
            .get(end.saturating_sub(1))
            .map_or(120.0, |e| e.bpm)
    }

    /// One-based measure and beat. During audio pre-roll the display stays at (1, 1).
    pub fn measure_beat(&self, tick: i64) -> (i64, u32) {
        let tick = tick.max(0) as u64;
        meter_segments(&self.time_signature_events)
            .find(|s| tick < s.end)
            .map_or((1, 1), |s| s.position(tick))
    }

    /// Only downbeats and metrical beats in the inclusive tick window, for the metronome.
    pub fn beat_lines(&self, start: i64, end: i64) -> impl Iterator<Item = GridLine> + '_ {
        let window = tick_window(start, end);
        let from = window.start;
        let until = window.end;
        meter_segments(&self.time_signature_events)
            .take_while(move |s| s.start < until)
            .filter(move |s| from < s.end)
            .flat_map(move |s| s.beats(window.clone()))
    }

    /// Merge global snap multiples with signature-relative beats in the inclusive window.
    /// A metrical line wins ties, so each tick appears once.
    pub fn grid_lines(
        &self,
        start: i64,
        end: i64,
        snap_divisor: u32,
    ) -> impl Iterator<Item = GridLine> + '_ {
        let window = tick_window(start, end);
        let step = snap_ticks(snap_divisor) as u64;
        let mut snap = window.start.next_multiple_of(step);
        let mut beats = self.beat_lines(start, end).peekable();
        iter::from_fn(move || {
            if let Some(beat) = beats.next_if(|line| line.tick as u64 <= snap) {
                if beat.tick as u64 == snap {
                    snap += step;
                }
                return Some(beat);
            }
            if snap >= window.end {
                return None;
            }
            let tick = snap as i64;
            snap += step;
            Some(GridLine {
                tick,
                kind: GridKind::Subdivision,
            })
        })
    }

    /// Collect up to 65,536 visible grid lines. `grid_lines` streams larger windows in full.
    pub fn grid(&self, start: i64, end: i64, snap_divisor: u32) -> Vec<GridLine> {
        self.grid_lines(start, end, snap_divisor)
            .take(MAX_GRID_LINES)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn signature(tick: i64, numerator: u32, denominator: u32) -> TimeSignatureEvent {
        TimeSignatureEvent {
            tick,
            numerator,
            denominator,
        }
    }

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() < 1e-6,
            "actual {actual}, expected {expected}"
        );
    }

    #[test]
    fn piecewise_tempo_with_preroll_and_signed_offsets() {
        let mut chart = ChartData {
            bpm_events: vec![
                BpmEvent {
                    tick: 0,
                    bpm: 120.0,
                },
                BpmEvent {
                    tick: 3840,
                    bpm: 60.0,
                },
                BpmEvent {
                    tick: 7680,
                    bpm: 240.0,
                },
                BpmEvent {
                    tick: 12_345,
                    bpm: 139.73,
                },
            ],
            ..ChartData::default()
        };
        for offset_ms in [-853.75, 0.0, 321.125] {
            chart.settings.offset_ms = offset_ms;
            let offset = offset_ms / 1000.0;
            let map = chart.tempo_map();
            for (tick, elapsed, bpm) in [
                (-1920, -0.5, 120.0),
                (0, 0.0, 120.0),
                (1920, 0.5, 120.0),
                (3840, 1.0, 60.0),
                (5760, 2.0, 60.0),
                (7680, 3.0, 240.0),
                (9600, 3.25, 240.0),
            ] {
                close(chart.tick_to_sec(tick), offset + elapsed);
                close(chart.sec_to_tick_f64(offset + elapsed), tick as f64);
                assert_eq!(chart.bpm_at(tick), bpm);
                assert_eq!(map.bpm_at(tick), bpm);
            }
            for tick in (-2048..25_000)
                .step_by(29)
                .chain([3839, 3840, 3841, 7679, 7680, 7681, 12_344, 12_345, 12_346])
            {
                let sec = chart.tick_to_sec(tick);
                assert_eq!(map.tick_to_sec(tick), sec);
                close(chart.sec_to_tick_f64(sec), tick as f64);
                close(map.sec_to_tick_f64(sec), tick as f64);
            }
            close(map.sec_to_tick_f64(offset + 1.0 + 0.5 / 1920.0), 3840.5);
        }
    }

    #[test]
    fn snap_uses_quarter_note_ticks_and_rounds_ties_up() {
        for (divisor, step) in DIVISORS
            .into_iter()
            .zip([1920, 960, 640, 480, 320, 240, 160, 120])
        {
            assert_eq!(snap_ticks(divisor), step);
            assert_eq!(snap_tick(-1e9, divisor), 0);
            assert_eq!(snap_tick(1.5 * step as f64 - 0.01, divisor), step);
            assert_eq!(snap_tick(1.5 * step as f64, divisor), 2 * step);
            assert_eq!(snap_tick(f64::INFINITY, divisor), i64::MAX / step * step);
        }
        assert_eq!(snap_tick(f64::NAN, 0), 0);
    }

    #[test]
    fn a_signature_change_closes_a_partial_bar_only_once() {
        let chart = ChartData {
            time_signature_events: vec![
                signature(0, 4, 4),
                signature(2500, 6, 8),
                signature(8260, 3, 4),
                signature(8261, 3, 8),
            ],
            ..ChartData::default()
        };
        assert_eq!(measure_ticks(4, 4), 7680);
        assert_eq!(measure_ticks(3, 4), 5760);
        assert_eq!(measure_ticks(6, 8), 5760);
        for (tick, position) in [
            (-1, (1, 1)),
            (2499, (1, 2)),
            (2500, (2, 1)),
            (3459, (2, 1)),
            (3460, (2, 2)),
            (8259, (2, 6)),
            (8260, (3, 1)),
            (8261, (4, 1)),
            (11_141, (5, 1)),
        ] {
            assert_eq!(chart.measure_beat(tick), position);
        }
        use GridKind::*;
        let grid: Vec<_> = chart
            .grid(2440, 4480, 12)
            .into_iter()
            .map(|l| (l.tick, l.kind))
            .collect();
        assert_eq!(
            grid,
            [
                (2500, Measure(2)),
                (2560, Subdivision),
                (3200, Subdivision),
                (3460, Beat),
                (3840, Subdivision),
                (4420, Beat),
                (4480, Subdivision)
            ]
        );
    }

    #[test]
    fn grid_keeps_beats_with_coarse_snap_and_emits_coincident_lines_once() {
        let chart = ChartData {
            time_signature_events: vec![signature(0, 3, 8)],
            ..ChartData::default()
        };
        use GridKind::*;
        let grid = chart.grid(-300, 2880, 4);
        let lines: Vec<_> = grid.iter().map(|l| (l.tick, l.kind)).collect();
        assert_eq!(
            lines,
            [
                (0, Measure(1)),
                (960, Beat),
                (1920, Beat),
                (2880, Measure(2))
            ]
        );
        assert_eq!(chart.beat_lines(0, 2880).collect::<Vec<_>>(), grid);
        assert!(chart.grid(1, 0, 4).is_empty());
        assert!(chart.grid(i64::MIN, -1, 4).is_empty());
        assert_eq!(
            chart.grid(2880, 2880, 4),
            [GridLine {
                tick: 2880,
                kind: Measure(2)
            }]
        );
    }

    #[test]
    fn extreme_tick_windows_skip_elapsed_bars_and_stop_without_overflow() {
        let chart = ChartData {
            time_signature_events: vec![signature(0, 4, 4), signature(i64::MAX, u32::MAX, 16)],
            ..ChartData::default()
        };
        let number = 1 + (i64::MAX as u64).div_ceil(7680) as i64;
        assert_eq!(chart.measure_beat(i64::MAX), (number, 1));
        let lines = chart.grid(i64::MAX - 119, i64::MAX, 64);
        let last_snap = i64::MAX / 120 * 120;
        assert_eq!(
            lines,
            [
                GridLine {
                    tick: last_snap,
                    kind: GridKind::Subdivision
                },
                GridLine {
                    tick: i64::MAX,
                    kind: GridKind::Measure(number)
                }
            ]
        );
        assert_eq!(chart.grid(0, i64::MAX, 64).len(), MAX_GRID_LINES);
        assert!(chart.tick_to_sec(i64::MIN).is_finite());
    }
}
