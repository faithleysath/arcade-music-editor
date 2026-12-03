use super::{
    app_view::Editor,
    interaction::PreviewOverlay,
    paint::{Painter, ink, note_color},
    track_canvas::geometry,
};
use crate::model::{NoteColor, NoteIndex, NoteKind, RadialState, RadialTiming, TimedNote, theta};
use gpui::{Context, IntoElement, Styled, canvas};
use std::{collections::HashSet, sync::Arc};

const BACKGROUND: u32 = 0x0B0D12;
const FACE: u32 = 0x181924;
const WHITE: u32 = 0xFFF9FA;
const INVALID_COLOR: u32 = 0xF87171;
const GHOST_ALPHA: f32 = 0.52;
const SPAWN_HINT_ALPHA: f32 = 0.24;
const JUDGE_EPSILON: f64 = 1e-6;
const KEY_LABELS: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];

struct Ray {
    center: [f32; 2],
    dx: f32,
    dy: f32,
}

impl Ray {
    fn point(&self, distance: f32, lateral: f32) -> [f32; 2] {
        [
            self.center[0] + self.dx * distance - self.dy * lateral,
            self.center[1] + self.dy * distance + self.dx * lateral,
        ]
    }
}

pub(super) fn preview_canvas(
    track_now: f64,
    now: f64,
    finished: bool,
    cx: &Context<Editor>,
) -> impl IntoElement {
    let editor = cx.entity();
    canvas(
        move |_, _, cx| {
            let view = editor.read(cx);
            let g = geometry(
                view.track_bounds.get(),
                view.chart.settings.key_count,
                track_now,
                view.pps,
            );
            let overlay = view.preview_overlay(g);
            (
                Arc::clone(&view.index),
                view.chart.settings.key_count,
                view.chart.settings.default_note_speed,
                finished.then_some(view.audio.duration_sec),
                overlay,
            )
        },
        move |bounds, (index, keys, speed, finish_at, overlay), window, cx| {
            let size = [bounds.size.width.into(), bounds.size.height.into()];
            paint_preview(
                &mut Painter::new(bounds, window, cx),
                size,
                &index,
                keys,
                speed,
                now,
                finish_at,
                &overlay,
            );
        },
    )
    .size_full()
}

#[allow(clippy::too_many_arguments)]
fn paint_preview(
    p: &mut Painter<'_>,
    [width, height]: [f32; 2],
    index: &NoteIndex,
    keys: u8,
    speed: f32,
    now: f64,
    finish_at: Option<f64>,
    overlay: &PreviewOverlay,
) {
    let cube = keys == 6;
    // The six receptors sit at the midpoints of the hexagon's sides.
    let judge = width.min(height) * if cube { 0.365 } else { 0.425 };
    if judge <= 0.0 {
        return;
    }
    let center = [width * 0.5, height * 0.5];
    let clear = ink(0, 0.0);
    p.rect(
        [0.0, 0.0, width, height],
        0.0,
        ink(BACKGROUND, 1.0),
        0.0,
        clear,
    );
    paint_stage_with_overlay(
        p,
        center,
        judge,
        index,
        keys,
        speed,
        now,
        finish_at,
        Some(overlay),
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn paint_stage(
    p: &mut Painter<'_>,
    center: [f32; 2],
    judge: f32,
    index: &NoteIndex,
    keys: u8,
    speed: f32,
    now: f64,
    finish_at: Option<f64>,
) {
    paint_stage_with_overlay(p, center, judge, index, keys, speed, now, finish_at, None);
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum GhostVisual {
    /// Note is at or inside the active radial travel, hold, or hit-flash window at `now`.
    Active(RadialState),
    /// Note has not spawned yet at `now` (`start_sec > now + timing.approach`).
    PendingSpawn,
}

fn ghost_visual(entry: &TimedNote, now: f64, timing: RadialTiming) -> Option<GhostVisual> {
    if entry.start_sec > now + timing.approach {
        return Some(GhostVisual::PendingSpawn);
    }
    let progress = |at: f64| (1.0_f64 - (at - now) / timing.approach).clamp(0.0, 1.0);
    match entry.note.kind {
        NoteKind::Tap => {
            if entry.start_sec >= now - JUDGE_EPSILON {
                Some(GhostVisual::Active(RadialState::Tap {
                    progress: progress(entry.start_sec),
                }))
            } else {
                (now < entry.start_sec + timing.afterglow).then(|| {
                    GhostVisual::Active(RadialState::Flash {
                        intensity: (1.0 - (now - entry.start_sec) / timing.afterglow)
                            .clamp(0.0, 1.0),
                    })
                })
            }
        }
        NoteKind::Hold => {
            if entry.end_sec >= now - JUDGE_EPSILON {
                Some(GhostVisual::Active(RadialState::Hold {
                    head: progress(entry.start_sec),
                    tail: progress(entry.end_sec),
                    pressed: now >= entry.start_sec - JUDGE_EPSILON,
                }))
            } else {
                (now < entry.end_sec + timing.afterglow).then(|| {
                    GhostVisual::Active(RadialState::Flash {
                        intensity: (1.0 - (now - entry.end_sec) / timing.afterglow).clamp(0.0, 1.0),
                    })
                })
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_stage_with_overlay(
    p: &mut Painter<'_>,
    center: [f32; 2],
    judge: f32,
    index: &NoteIndex,
    keys: u8,
    speed: f32,
    now: f64,
    finish_at: Option<f64>,
    overlay: Option<&PreviewOverlay>,
) {
    if judge <= 0.0 {
        return;
    }
    let cube = keys == 6;
    let clear = ink(0, 0.0);
    let rays: [Ray; 8] = std::array::from_fn(|lane| {
        let (dy, dx) = theta(lane as u8, keys).sin_cos();
        Ray {
            center,
            dx: dx as f32,
            dy: dy as f32,
        }
    });
    let lanes = &rays[..usize::from(keys)];
    let timing = RadialTiming::new(keys, speed);
    let visible: Vec<_> = visible_states(index, now, timing)
        .filter(|(entry, state)| {
            overlay.is_none_or(|o| !o.erased.contains(&entry.note.id))
                && finish_at.is_none_or(|end| {
                    entry.start_sec < end
                        && entry.end_sec <= end
                        && matches!(state, RadialState::Flash { .. })
                })
        })
        .collect();
    let mut lights = [(WHITE, 0.0); 8];
    for &(entry, state) in &visible {
        let level = match state {
            RadialState::Flash { .. } => 1.0,
            RadialState::Hold { pressed: true, .. } => 0.82,
            _ => continue,
        };
        let light = &mut lights[usize::from(entry.note.lane)];
        if level >= light.1 {
            *light = (note_color(keys, entry.color), level);
        }
    }
    if cube {
        let face: [_; 6] = std::array::from_fn(|lane| {
            rays[lane].point(judge, -judge * std::f32::consts::FRAC_PI_6.tan())
        });
        p.polygon(&face, ink(FACE, 1.0));
    } else {
        p.circle(
            center,
            judge,
            ink(FACE, 1.0),
            (judge * 0.008).max(1.0),
            ink(WHITE, 0.83),
        );
    }
    for (lane, ray) in lanes.iter().enumerate() {
        let (hue, level) = lights[lane];
        if cube {
            paint_hex_side(p, ray, judge, hue, level);
        } else {
            p.circle(
                ray.point(judge, 0.0),
                judge * 0.025,
                ink(WHITE, 0.96),
                0.0,
                clear,
            );
        }
        let label_radius = if cube { 1.095 } else { 1.136 };
        let label_color = if cube && level > 0.55 {
            BACKGROUND
        } else {
            0xD4D6E4
        };
        p.label(
            ray.point(judge * label_radius, 0.0),
            KEY_LABELS[lane],
            (judge * 0.067).clamp(8.0, 16.0),
            ink(label_color, 1.0),
        );
    }

    // All heads on the same tick travel on one guide, including mixed tap/hold chords.
    let mut guides = HashSet::new();
    for &(entry, state) in &visible {
        let ray = &lanes[usize::from(entry.note.lane)];
        let hue = note_color(keys, entry.color);
        match state {
            RadialState::Flash { intensity } => {
                paint_hit(p, ray, judge, hue, intensity as f32, 1.0, cube)
            }
            RadialState::Tap { progress } | RadialState::Hold { head: progress, .. }
                if !cube
                    && entry.color == NoteColor::Yellow
                    && progress < 1.0
                    && guides.insert(entry.note.start_tick) =>
            {
                let distance = timing.radius(progress, f64::from(judge)) as f32;
                let scale = timing.scale(progress) as f32;
                p.circle(
                    center,
                    distance,
                    clear,
                    (judge * 0.005).max(0.8),
                    ink(hue, 0.55 * scale * spawn_opacity(cube, scale)),
                );
            }
            _ => (),
        }
    }
    // Within each lane, draw approaching heads in front of later notes.
    for &(entry, state) in visible.iter().rev() {
        let ray = &lanes[usize::from(entry.note.lane)];
        let hue = note_color(keys, entry.color);
        match state {
            RadialState::Tap { progress } => {
                let distance = timing.radius(progress, f64::from(judge)) as f32;
                let scale = timing.scale(progress) as f32;
                let radius = judge * 0.10 * scale;
                if radius > 0.0 {
                    let color = NoteInk {
                        hue,
                        opacity: spawn_opacity(cube, scale),
                    };
                    paint_ring(p, ray.point(distance, 0.0), radius, color, cube);
                }
            }
            RadialState::Hold {
                head,
                tail,
                pressed,
            } => {
                let distances = [head, tail].map(|p| timing.radius(p, f64::from(judge)) as f32);
                let scale = timing.scale(head) as f32;
                let width = judge * if cube { 0.081 } else { 0.084 } * scale;
                if width > 0.0 {
                    let color = NoteInk {
                        hue,
                        opacity: spawn_opacity(cube, scale),
                    };
                    paint_hold(p, ray, width, distances, color, cube, pressed);
                }
            }
            RadialState::Flash { .. } => (),
        }
    }

    if let Some(overlay) = overlay {
        paint_ghosts(
            p,
            center,
            judge,
            lanes,
            keys,
            timing,
            now,
            overlay,
            &mut guides,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_ghosts(
    p: &mut Painter<'_>,
    center: [f32; 2],
    judge: f32,
    lanes: &[Ray],
    keys: u8,
    timing: RadialTiming,
    now: f64,
    overlay: &PreviewOverlay,
    guides: &mut HashSet<i64>,
) {
    let cube = keys == 6;
    let clear = ink(0, 0.0);
    let spawn_dist = timing.radius(0.0, f64::from(judge)) as f32;
    let mut rendered = Vec::with_capacity(overlay.ghosts.len());
    for entry in &overlay.ghosts {
        if usize::from(entry.note.lane) >= lanes.len() {
            continue;
        }
        let Some(visual) = ghost_visual(entry, now, timing) else {
            continue;
        };
        let ray = &lanes[usize::from(entry.note.lane)];
        let hue = if overlay.invalid {
            INVALID_COLOR
        } else {
            note_color(keys, entry.color)
        };
        if let GhostVisual::Active(
            RadialState::Tap { progress } | RadialState::Hold { head: progress, .. },
        ) = visual
            && !cube
            && !overlay.invalid
            && entry.color == NoteColor::Yellow
            && progress < 1.0
            && guides.insert(entry.note.start_tick)
        {
            let distance = timing.radius(progress, f64::from(judge)) as f32;
            let scale = timing.scale(progress) as f32;
            p.circle(
                center,
                distance,
                clear,
                (judge * 0.005).max(0.8),
                ink(hue, 0.55 * scale * spawn_opacity(cube, scale) * GHOST_ALPHA),
            );
        }
        rendered.push((entry, ray, hue, visual));
    }
    for (entry, ray, hue, visual) in rendered {
        match visual {
            GhostVisual::PendingSpawn => {
                paint_spawn_hint(p, ray, judge, spawn_dist, entry.note.kind, hue, cube);
            }
            GhostVisual::Active(RadialState::Tap { progress }) => {
                let distance = timing.radius(progress, f64::from(judge)) as f32;
                let scale = timing.scale(progress) as f32;
                let radius = judge * 0.10 * scale;
                if radius < 1.5 {
                    paint_spawn_hint(p, ray, judge, spawn_dist, NoteKind::Tap, hue, cube);
                } else {
                    let color = NoteInk {
                        hue,
                        opacity: spawn_opacity(cube, scale) * GHOST_ALPHA,
                    };
                    paint_ring(p, ray.point(distance, 0.0), radius, color, cube);
                }
            }
            GhostVisual::Active(RadialState::Hold {
                head,
                tail,
                pressed,
            }) => {
                let distances = [head, tail].map(|v| timing.radius(v, f64::from(judge)) as f32);
                let scale = timing.scale(head) as f32;
                let width = judge * if cube { 0.081 } else { 0.084 } * scale;
                if width < 1.5 {
                    paint_spawn_hint(p, ray, judge, spawn_dist, NoteKind::Hold, hue, cube);
                } else {
                    let color = NoteInk {
                        hue,
                        opacity: spawn_opacity(cube, scale) * GHOST_ALPHA,
                    };
                    paint_hold(p, ray, width, distances, color, cube, pressed);
                }
            }
            GhostVisual::Active(RadialState::Flash { intensity }) => {
                paint_hit(p, ray, judge, hue, intensity as f32, GHOST_ALPHA, cube);
            }
        }
    }
}

fn paint_spawn_hint(
    p: &mut Painter<'_>,
    ray: &Ray,
    judge: f32,
    spawn_dist: f32,
    kind: NoteKind,
    hue: u32,
    cube: bool,
) {
    let spawn_at = ray.point(spawn_dist, 0.0);
    let judge_at = ray.point(judge, 0.0);
    p.segment(spawn_at, judge_at, (judge * 0.005).max(1.0), ink(hue, 0.14));
    let color = NoteInk {
        hue,
        opacity: SPAWN_HINT_ALPHA,
    };
    match kind {
        NoteKind::Tap => paint_ring(p, spawn_at, judge * 0.042, color, cube),
        NoteKind::Hold => {
            let width = judge * 0.036;
            let head = (spawn_dist + judge * 0.028).min(judge);
            let tail = (spawn_dist - judge * 0.018).max(0.0);
            paint_hold(p, ray, width, [head, tail], color, cube, false);
        }
    }
}

fn paint_hex_side(p: &mut Painter<'_>, ray: &Ray, judge: f32, hue: u32, level: f32) {
    let at = |r: f32, side: f32| ray.point(judge * r, judge * side);
    let half_side = std::f32::consts::FRAC_PI_6.tan();
    let left = at(1.0, -half_side);
    let right = at(1.0, half_side);
    let rim = [
        left,
        at(1.16, -1.16 * half_side),
        at(1.16, 1.16 * half_side),
        right,
    ];
    p.polygon(&rim, ink(0x302E45, 1.0));
    p.polyline(&rim, 1.0, ink(0x80799D, 0.62), true);
    p.segment(left, right, (judge * 0.01).max(1.0), ink(0xC6BEE9, 0.85));
    // Corner lamps frame a separate rectangular key in the middle of each side.
    for sign in [-1.0, 1.0] {
        let strip = [
            at(1.065, sign * 0.21),
            at(1.12, sign * 0.25),
            at(1.12, sign * 0.59),
            at(1.065, sign * 0.56),
        ];
        p.polygon(&strip, ink(0xA694D9, 0.58));
    }
    let pad = [
        at(1.035, -0.13),
        at(1.155, -0.16),
        at(1.155, 0.16),
        at(1.035, 0.13),
    ];
    p.polygon(&pad, ink(0x424054, 1.0));
    if level > 0.0 {
        p.polygon(&pad, ink(hue, level));
    }
    p.polyline(&pad, 1.0, ink(WHITE, 0.24 + 0.65 * level), true);
    p.circle(
        at(1.0, 0.0),
        judge * 0.021,
        ink(WHITE, 0.9),
        0.0,
        ink(0, 0.0),
    );
}

fn visible_states(
    index: &NoteIndex,
    now: f64,
    timing: RadialTiming,
) -> impl Iterator<Item = (&TimedNote, RadialState)> {
    // Round the search outwards. Inverting start - approach at the spawn boundary can lose an ulp.
    let from = (now - timing.afterglow).next_down();
    let through = (now + timing.approach).next_up();
    index.visible(from, through).filter_map(move |entry| {
        let state = timing.state(entry.note.kind, entry.start_sec, entry.end_sec, now)?;
        Some((entry, state))
    })
}

// In the eight-key recording the ring gains most of its contrast by half size.
// Ease the ink in separately from the near-linear growth in diameter.
fn spawn_opacity(cube: bool, scale: f32) -> f32 {
    if cube {
        return 1.0;
    }
    let remaining = (1.0 - 1.5 * scale).max(0.0);
    1.0 - remaining.powi(3)
}

struct NoteInk {
    hue: u32,
    opacity: f32,
}

fn paint_ring(p: &mut Painter<'_>, at: [f32; 2], r: f32, color: NoteInk, cube: bool) {
    let NoteInk { hue, opacity } = color;
    let ink = |hex, alpha| ink(hex, alpha * opacity);
    let clear = ink(0, 0.0);
    p.circle(at, r, ink(FACE, 0.8), (r * 0.12).max(0.7), ink(WHITE, 0.95));
    p.circle(
        at,
        r * 0.90,
        clear,
        r * if cube { 0.17 } else { 0.30 },
        ink(hue, 1.0),
    );
    if cube {
        p.circle(at, r * 0.30, ink(hue, 0.9), 0.0, clear);
    } else {
        p.circle(at, r * 0.61, clear, (r * 0.07).max(0.55), ink(WHITE, 0.8));
    }
}

fn paint_hit(
    p: &mut Painter<'_>,
    ray: &Ray,
    judge: f32,
    hue: u32,
    level: f32,
    opacity: f32,
    cube: bool,
) {
    let age = 1.0 - level;
    let radius = judge * (0.055 + age * if cube { 0.09 } else { 0.16 });
    let at = ray.point(judge, 0.0);
    let clear = ink(0, 0.0);
    if cube {
        p.circle(
            at,
            radius,
            clear,
            judge * 0.009,
            ink(hue, 0.9 * level * opacity),
        );
    } else {
        // Three expanding facets hug the rim; the playfield stays clear ahead of the next hit.
        for (shift, scale) in [(0.0, 0.75), (-0.77, 0.42), (0.77, 0.42)] {
            let corners: [_; 6] = std::array::from_fn(|i| {
                let (s, c) = (i as f32 * std::f32::consts::TAU / 6.0).sin_cos();
                ray.point(judge + c * radius * scale, radius * (shift + s * scale))
            });
            p.polyline(
                &corners,
                (judge * 0.012).max(0.8),
                ink(
                    0xFFE977,
                    (age * 10.0 + 0.45).min(1.0) * (level * 2.5).min(1.0) * opacity,
                ),
                true,
            );
        }
    }
    p.circle(
        at,
        radius * 0.35 * level,
        ink(WHITE, level * opacity),
        0.0,
        clear,
    );
}

/// The ends move independently along the lane. Both use the same lateral offset.
fn hold_rails(ray: &Ray, head: f32, tail: f32, half_width: f32) -> [[f32; 2]; 4] {
    [
        ray.point(tail, -half_width),
        ray.point(head, -half_width),
        ray.point(head, half_width),
        ray.point(tail, half_width),
    ]
}

fn paint_hold(
    p: &mut Painter<'_>,
    ray: &Ray,
    width: f32,
    [head, tail]: [f32; 2],
    color: NoteInk,
    cube: bool,
    pressed: bool,
) {
    let NoteInk { hue, opacity } = color;
    let ink = |hex, alpha| ink(hex, alpha * opacity);
    let head_at = ray.point(head, 0.0);
    let tail_at = ray.point(tail, 0.0);
    let clear = ink(0, 0.0);
    if cube {
        // Open twin rails meet the end rings on their tangents.
        let edge = width * 0.18;
        let rails = hold_rails(ray, head, tail, width - edge * 0.5);
        if head > tail {
            p.polygon(&rails, ink(hue, 0.065));
            p.segment(rails[0], rails[1], edge, ink(hue, 1.0));
            p.segment(rails[3], rails[2], edge, ink(hue, 1.0));
            p.circle(tail_at, width, ink(FACE, 1.0), edge, ink(hue, 1.0));
        }
        p.circle(head_at, width, ink(FACE, 1.0), edge, ink(hue, 1.0));
        if pressed {
            p.circle(head_at, width * 0.66, clear, edge * 0.5, ink(hue, 0.8));
        }
    } else {
        // Inset nested silhouettes keep the white rim on the outside of the color band.
        let outline = |w: f32| {
            let bevel = w * 0.64;
            let rails = hold_rails(ray, head + w * 0.18, tail - w * 0.18, w);
            [
                rails[0],
                rails[1],
                ray.point(head + w, -w + bevel),
                ray.point(head + w, w - bevel),
                rails[2],
                rails[3],
                ray.point(tail - w, w - bevel),
                ray.point(tail - w, -w + bevel),
            ]
        };
        p.polygon(&outline(width), ink(WHITE, 1.0));
        p.polygon(&outline(width * 0.92), ink(hue, 1.0));
        p.polygon(&outline(width * 0.66), ink(FACE, 1.0));
    }
    // Pin lights at the endpoints show the remaining span even over the dark field.
    let mut pin = |at, radius| {
        p.circle(at, radius, ink(hue, 0.12), 0.0, clear);
        p.circle(at, radius * 0.65, ink(hue, 0.38), 0.0, clear);
        p.circle(at, radius * 0.34, ink(hue, 1.0), 0.0, clear);
        p.circle(at, radius * 0.14, ink(WHITE, 1.0), 0.0, clear);
    };
    if head - tail > width {
        pin(tail_at, width * 0.52);
    }
    pin(head_at, width * if pressed { 0.85 } else { 0.62 });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{ChartData, Note};

    #[test]
    fn hold_rails_stay_parallel_from_spawn_through_release_in_both_layouts() {
        for keys in [6, 8] {
            for lane in 0..keys {
                let (dy, dx) = theta(lane, keys).sin_cos();
                let ray = Ray {
                    center: [160.0, 200.0],
                    dx: dx as f32,
                    dy: dy as f32,
                };
                let width = 12.0;
                for (head, tail) in [(20.0, 20.0), (100.0, 20.0), (150.0, 90.0), (150.0, 150.0)] {
                    let corners = hold_rails(&ray, head, tail, width);
                    let lateral = |p: [f32; 2]| {
                        -(p[0] - ray.center[0]) * ray.dy + (p[1] - ray.center[1]) * ray.dx
                    };
                    for (at, expected) in [(0, -width), (1, -width), (2, width), (3, width)] {
                        assert!((lateral(corners[at]) - expected).abs() < 1e-4);
                    }
                }
            }
        }
    }

    #[test]
    fn eight_key_ink_fades_in_before_outward_travel() {
        let t = RadialTiming::new(8, 7.0);
        let frame = |f: u32| spawn_opacity(false, t.scale(f64::from(f) / 60.0 / t.approach) as f32);
        assert_eq!(frame(0), 0.0);
        assert!((0.15..0.4).contains(&frame(1)));
        assert!(frame(6) > 0.8);
        assert_eq!(frame(18), 1.0);
        assert_eq!(frame(36), 1.0);
        assert_eq!(spawn_opacity(true, 0.1), 1.0);
    }

    #[test]
    fn indexed_tap_appears_on_its_exact_spawn_frame() {
        let mut chart = ChartData::default();
        chart.bpm_events[0].bpm = 144.0;
        chart.notes.push(Note::tap(1, 0, 6240));
        let index = NoteIndex::new(&chart);
        let timing = RadialTiming::new(8, 5.5);
        let spawn = index.tempo.tick_to_sec(6240) - timing.approach;
        assert!(
            visible_states(&index, spawn.next_down(), timing)
                .next()
                .is_none()
        );
        assert!(matches!(visible_states(&index, spawn, timing).next(),
            Some((_, RadialState::Tap { progress })) if progress < 1e-12));
    }

    #[test]
    fn ghost_visual_matches_actual_flight_judge_and_pending_spawn_window() {
        for keys in [6, 8] {
            let timing = RadialTiming::new(keys, 7.0);
            let tap = TimedNote {
                note: Note::tap(0, 1, 1920),
                start_sec: 2.0,
                end_sec: 2.0,
                color: NoteColor::Blue,
            };
            // Future beyond approach shows pending center spawn hint.
            assert_eq!(
                ghost_visual(&tap, 2.0 - timing.approach - 0.1, timing),
                Some(GhostVisual::PendingSpawn)
            );
            // Mid-approach matches real radial progress.
            let mid_now = 2.0 - timing.approach * 0.5;
            assert!(matches!(
                ghost_visual(&tap, mid_now, timing),
                Some(GhostVisual::Active(RadialState::Tap { progress })) if (progress - 0.5).abs() < 1e-9
            ));
            // Directly on the judge line stays a full-size Tap ring at progress = 1.0.
            assert_eq!(
                ghost_visual(&tap, 2.0, timing),
                Some(GhostVisual::Active(RadialState::Tap { progress: 1.0 }))
            );
            // Recently passed within afterglow shows hit flash; older disappears.
            assert!(matches!(
                ghost_visual(&tap, 2.0 + timing.afterglow * 0.5, timing),
                Some(GhostVisual::Active(RadialState::Flash { intensity })) if (intensity - 0.5).abs() < 1e-9
            ));
            assert_eq!(ghost_visual(&tap, 2.0 + timing.afterglow, timing), None);

            // Hold note shows pending spawn before approach and pressed state when straddling now.
            let hold = TimedNote {
                note: Note::hold(0, 2, 1920, 1920),
                start_sec: 2.0,
                end_sec: 3.0,
                color: NoteColor::Yellow,
            };
            assert_eq!(
                ghost_visual(&hold, 2.0 - timing.approach - 0.2, timing),
                Some(GhostVisual::PendingSpawn)
            );
            assert!(matches!(
                ghost_visual(&hold, 2.2, timing),
                Some(GhostVisual::Active(RadialState::Hold {
                    head,
                    pressed: true,
                    ..
                })) if (head - 1.0).abs() < 1e-9
            ));
        }
    }
}
