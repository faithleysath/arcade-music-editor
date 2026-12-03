use super::{Note, NoteKind};
use anyhow::{Result, ensure};
use std::{
    collections::{HashMap, HashSet},
    f64::consts::PI,
};

pub fn validate_notes(notes: &[Note], keys: u8) -> Result<()> {
    let mut ids = HashSet::with_capacity(notes.len());
    let mut ordered = Vec::with_capacity(notes.len());
    for n in notes {
        ensure!(ids.insert(n.id), "音符编号重复");
        ensure!(n.lane < keys && n.start_tick >= 0, "音符超出轨道或时间范围");
        ensure!(
            match (n.kind, n.duration_ticks) {
                (NoteKind::Tap, None) => true,
                (NoteKind::Hold, Some(length)) =>
                    length > 0 && n.start_tick.checked_add(length).is_some(),
                _ => false,
            },
            "无效的音符时长"
        );
        ordered.push((n.lane, n.start_tick, n.end_tick()));
    }
    ordered.sort_unstable();
    ensure!(
        ordered
            .windows(2)
            .all(|pair| pair[0].0 != pair[1].0 || pair[0].2 < pair[1].1),
        "同轨音符重叠"
    );
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteColor {
    Blue,
    Yellow,
}
#[derive(Default, Debug)]
pub struct Chords(HashMap<i64, usize>);
impl Chords {
    pub fn new(notes: &[Note]) -> Self {
        let mut counts = HashMap::new();
        for note in notes {
            *counts.entry(note.start_tick).or_insert(0) += 1;
        }
        Self(counts)
    }
    pub fn color(&self, tick: i64) -> NoteColor {
        if self.0.get(&tick).copied().unwrap_or(0) >= 2 {
            NoteColor::Yellow
        } else {
            NoteColor::Blue
        }
    }
}
pub fn theta(lane: u8, keys: u8) -> f64 {
    -PI / 2.0 + PI / f64::from(keys) + f64::from(lane) * 2.0 * PI / f64::from(keys)
}
/// Durations are in song seconds. Both ends of a hold use the same motion law.
#[derive(Clone, Copy, Debug)]
pub struct RadialTiming {
    pub approach: f64,
    pub afterglow: f64,
    grow_fraction: f64,
    spawn_radius: f64,
}
impl RadialTiming {
    pub fn new(keys: u8, speed: f32) -> Self {
        let (reference_speed, grow, travel, spawn_radius, afterglow) = if keys == 6 {
            (8.0, 0.22, 0.30, 0.20, 0.10)
        } else {
            // MEGATON BLAST EXPERT at 7.0, 60 fps: ~18 frames opening in place,
            // then ~18 frames from the spawn ring to the receptor.
            (7.0, 0.30, 0.30, 0.25, 0.40)
        };
        let speed_factor = (reference_speed + 2.0) / (2.0 + f64::from(speed));
        Self {
            approach: (grow + travel) * speed_factor,
            afterglow,
            grow_fraction: grow / (grow + travel),
            spawn_radius,
        }
    }
    pub fn scale(self, progress: f64) -> f64 {
        (progress / self.grow_fraction).clamp(0.0, 1.0)
    }
    pub fn radius(self, progress: f64, judge: f64) -> f64 {
        let travel = ((progress - self.grow_fraction) / (1.0 - self.grow_fraction)).clamp(0.0, 1.0);
        judge * (self.spawn_radius + (1.0 - self.spawn_radius) * travel)
    }
    pub fn state(self, kind: NoteKind, start: f64, end: f64, now: f64) -> Option<RadialState> {
        let progress = |at: f64| (1.0_f64 - (at - now) / self.approach).clamp(0.0, 1.0);
        if now < start - self.approach {
            return None;
        }
        match kind {
            NoteKind::Tap if now < start => Some(RadialState::Tap {
                progress: progress(start),
            }),
            NoteKind::Hold if now < end => Some(RadialState::Hold {
                head: progress(start),
                tail: progress(end),
                pressed: now >= start,
            }),
            _ => {
                let hit = if kind == NoteKind::Hold { end } else { start };
                (now < hit + self.afterglow).then(|| RadialState::Flash {
                    intensity: (1.0 - (now - hit) / self.afterglow).clamp(0.0, 1.0),
                })
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RadialState {
    Tap { progress: f64 },
    Flash { intensity: f64 },
    Hold { head: f64, tail: f64, pressed: bool },
}

// The original public helpers describe the default eight-key layout.
pub fn approach_time(speed: f32) -> f64 {
    RadialTiming::new(8, speed).approach
}
pub fn flight(target: f64, now: f64, speed: f32) -> f64 {
    1.0 - (target - now) / approach_time(speed)
}
pub fn flight_scale(p: f64) -> f64 {
    RadialTiming::new(8, 8.0).scale(p)
}
pub fn flight_radius(p: f64, judge: f64) -> f64 {
    RadialTiming::new(8, 8.0).radius(p, judge)
}
pub fn radial_state(
    kind: NoteKind,
    start: f64,
    end: f64,
    now: f64,
    speed: f32,
) -> Option<RadialState> {
    RadialTiming::new(8, speed).state(kind, start, end, now)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn closed_intervals() {
        let h = Note::hold(1, 0, 100, 100);
        for n in [
            Note::tap(2, 0, 100),
            Note::tap(2, 0, 200),
            Note::tap(2, 0, 150),
            Note::hold(2, 0, 20, 80),
            Note::hold(2, 0, 150, 100),
        ] {
            assert!(validate_notes(&[h, n], 8).is_err());
        }
        assert!(validate_notes(&[h, Note::tap(2, 0, 201), Note::tap(3, 1, 200)], 8).is_ok());
        assert!(validate_notes(&[Note::tap(1, 0, 0), Note::tap(2, 0, 0)], 8).is_err());
    }
    #[test]
    fn chords_follow_heads_and_deletions() {
        let mut notes = vec![
            Note::hold(1, 0, 0, 100),
            Note::tap(2, 1, 100),
            Note::tap(3, 2, 0),
        ];
        let colors = Chords::new(&notes);
        assert_eq!(colors.color(0), NoteColor::Yellow);
        assert_eq!(colors.color(100), NoteColor::Blue);
        notes.pop();
        assert_eq!(Chords::new(&notes).color(0), NoteColor::Blue);
    }
    #[test]
    fn lifetimes_include_the_hit_and_exclude_the_end_of_feedback() {
        for keys in [6, 8] {
            for speed in [1.0, 3.0, 8.0, 10.0] {
                let timing = RadialTiming::new(keys, speed);
                let at = |kind, t| timing.state(kind, 2.0, 4.0, t);
                let spawn = 2.0 - timing.approach;
                assert_eq!(at(NoteKind::Tap, spawn.next_down()), None);
                assert!(matches!(
                    at(NoteKind::Tap, spawn),
                    Some(RadialState::Tap { .. })
                ));
                for (kind, hit) in [(NoteKind::Tap, 2.0), (NoteKind::Hold, 4.0)] {
                    assert_eq!(at(kind, hit), Some(RadialState::Flash { intensity: 1.0 }));
                    assert_eq!(at(kind, hit + timing.afterglow), None);
                }
                assert!(matches!(
                    at(NoteKind::Hold, 2.0),
                    Some(RadialState::Hold {
                        head: 1.0,
                        pressed: true,
                        ..
                    })
                ));
            }
        }
    }
    #[test]
    fn reference_motion_has_stationary_growth_and_constant_flight_speed() {
        for (keys, speed, grow, travel, radius) in
            [(6, 8.0, 0.22, 0.30, 0.20), (8, 7.0, 0.30, 0.30, 0.25)]
        {
            let t = RadialTiming::new(keys, speed);
            let part = grow / t.approach;
            assert!((t.approach - grow - travel).abs() < 1e-10);
            assert_eq!(t.radius(0.0, 1.0), radius);
            assert_eq!(t.radius(part, 1.0), radius);
            assert!((t.scale(part / 2.0) - 0.5).abs() < 1e-10);
            assert_eq!(t.scale(part), 1.0);
            assert!((t.radius((1.0 + part) / 2.0, 1.0) - (1.0 + radius) / 2.0).abs() < 1e-10);
            assert!(RadialTiming::new(keys, speed - 0.5).approach > t.approach);
            assert!((theta(0, keys).cos() + theta(keys - 1, keys).cos()).abs() < 1e-12);
        }
    }
}
