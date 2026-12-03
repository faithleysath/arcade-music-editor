use super::{
    app_view::Editor,
    paint::{Painter, ink, note_color},
};
use crate::{
    audio::AudioData,
    model::{ChartData, GridKind, GridLine, NoteKind, TempoMap, TimedNote, beat_ticks, snap_ticks},
};
use gpui::{
    Bounds, ContentMask, Context, Hsla, IntoElement, Pixels, Point, Styled, canvas, point, px, size,
};
use std::sync::Arc;

const GUTTER: f32 = 48.0;
const HEADER: f32 = 24.0;
const NOTE_INSET: f32 = 3.0;
const HALF_TAP: f32 = 6.0;
const HALF_HOLD_CAP: f32 = 4.0;
const SELECTION_BORDER: f32 = 2.0;
const RULE: u32 = 0x3A4154;

#[derive(Clone, Copy)]
pub(super) struct TrackGeometry {
    width: f32,
    pub(super) height: f32,
    pub(super) gutter: f32,
    pub(super) header: f32,
    keys: u8,
    judge: f32,
    now: f64,
    pps: f32,
}

/// Coordinates are local to the canvas. The fixed header is outside the scrolling viewport.
pub(super) fn geometry(bounds: Bounds<Pixels>, keys: u8, now: f64, pps: f32) -> TrackGeometry {
    let width = f32::from(bounds.size.width);
    let height = f32::from(bounds.size.height);
    let header = HEADER.min(height);
    TrackGeometry {
        width,
        height,
        gutter: GUTTER.min(width),
        header,
        keys,
        judge: header + 0.8 * (height - header),
        now,
        pps,
    }
}

impl TrackGeometry {
    pub(super) fn lane_edge(self, lane: u8) -> f32 {
        self.gutter + (self.width - self.gutter) * (f32::from(lane) / f32::from(self.keys))
    }

    pub(super) fn y_at(self, sec: f64) -> f32 {
        self.judge - ((sec - self.now) * f64::from(self.pps)) as f32
    }

    pub(super) fn time_at(self, y: f32) -> f64 {
        self.now + (f64::from(self.judge) - f64::from(y)) / f64::from(self.pps)
    }

    pub(super) fn lane_at(self, pos: Point<f32>) -> Option<u8> {
        if pos.x < self.gutter || pos.x >= self.width || pos.y < self.header || pos.y >= self.height
        {
            return None;
        }
        (0..self.keys).find(|lane| pos.x < self.lane_edge(lane + 1))
    }

    pub(super) fn note_x(self, lane: u8) -> (f32, f32) {
        let x = self.lane_edge(lane) + NOTE_INSET;
        (x, self.lane_edge(lane + 1) - NOTE_INSET - x)
    }

    pub(super) fn note_bounds(self, note: &TimedNote) -> Bounds<f32> {
        let (left, width) = self.note_x(note.note.lane);
        let cap = half_cap(note.note.kind);
        let top = (self.y_at(note.end_sec) - cap).max(self.header - cap);
        let bottom = (self.y_at(note.start_sec) + cap).min(self.height + cap);
        Bounds::new(
            point(left, top),
            size(width.max(0.0), (bottom - top).max(0.0)),
        )
    }

    pub(super) fn note_window(self) -> (f64, f64) {
        let margin = HALF_TAP + SELECTION_BORDER;
        (
            self.time_at(self.height + margin),
            self.time_at(self.header - margin),
        )
    }
}

fn fill(p: &mut Painter<'_>, bounds: [f32; 4], color: Hsla) {
    p.rect(bounds, 0.0, color, 0.0, color);
}

/// About one logical pixel per row, aligned to whole mip buckets whenever they fit.
/// `amplitude` combines those cached peaks and resolves partial buckets at sample precision.
fn waveform_rows(
    audio: &AudioData,
    g: TrackGeometry,
) -> impl Iterator<Item = (f32, f32, f32)> + '_ {
    let rate = f64::from(audio.sample_rate);
    let frames_per_pixel = rate / f64::from(g.pps);
    let bucket = audio
        .peaks
        .levels()
        .iter()
        .rev()
        .find(|level| level.frames_per_bucket as f64 <= frames_per_pixel)
        .map_or(1, |level| level.frames_per_bucket);
    let stride = bucket * (frames_per_pixel / bucket as f64).round().max(1.0) as usize;
    let first_sec = g.time_at(g.height).clamp(0.0, audio.duration_sec);
    let last_sec = g.time_at(g.header).clamp(0.0, audio.duration_sec);
    let first = (first_sec * rate / stride as f64).floor() as usize;
    let end = (last_sec * rate / stride as f64).ceil() as usize;

    (first..end).filter_map(move |row| {
        let start = (row * stride) as f64 / rate;
        let end = (((row + 1) * stride) as f64 / rate).min(audio.duration_sec);
        let top = g.y_at(end).max(g.header);
        let bottom = g.y_at(start).min(g.height);
        if bottom <= top {
            return None;
        }
        let peak = audio.amplitude(start, end).min(1.0);
        (peak > 0.0).then_some((top, bottom, peak))
    })
}

fn visible_grid(
    chart: &ChartData,
    tempo: &TempoMap,
    g: TrackGeometry,
    snap: u32,
) -> Vec<(f32, GridLine)> {
    let first = tempo.sec_to_tick_f64(g.time_at(g.height + 1.0)).floor() as i64;
    let last = tempo.sec_to_tick_f64(g.time_at(g.header - 1.0)).ceil() as i64;
    let smallest_step = snap_ticks(snap).min(beat_ticks(16));
    if last.saturating_sub(first.max(0)) / smallest_step <= 4 * g.height.ceil() as i64 {
        return chart
            .grid_lines(first, last, snap)
            .map(|line| (g.y_at(tempo.tick_to_sec(line.tick)), line))
            .collect();
    }

    // Very high BPM can put millions of lines on one pixel. Keep the strongest
    // line in each such row, including measure boundaries at signature changes.
    let mut lines = Vec::new();
    let mut from = first.max(0);
    for row in (g.header.floor() as i32..g.height.ceil() as i32).rev() {
        let through = tempo.sec_to_tick_f64(g.time_at(row as f32)).floor() as i64;
        if through < from {
            continue;
        }
        let previous = chart.measure_beat(from.saturating_sub(1));
        let current = chart.measure_beat(through);
        let line = if from == 0 || previous.0 != current.0 {
            Some(GridLine {
                tick: through,
                kind: GridKind::Measure(current.0),
            })
        } else if previous.1 != current.1 {
            Some(GridLine {
                tick: through,
                kind: GridKind::Beat,
            })
        } else {
            chart.grid_lines(from, through, snap).next()
        };
        if let Some(line) = line {
            lines.push((row as f32 + 0.5, line));
        }
        let Some(next) = through.checked_add(1) else {
            break;
        };
        from = next;
    }
    lines
}

fn grid_style(line: GridLine) -> (f32, Hsla) {
    match line.kind {
        GridKind::Measure(_) => (2.0, ink(0x64748B, 1.0)),
        GridKind::Beat => (1.0, ink(0x475569, 1.0)),
        GridKind::Subdivision => {
            let color = if line.tick % snap_ticks(8) == 0 {
                ink(0xA5B4CF, 0.32)
            } else if line.tick % snap_ticks(12) == 0 {
                ink(0xC4B5D8, 0.28)
            } else if line.tick % snap_ticks(16) == 0 {
                ink(0x94BECF, 0.22)
            } else {
                ink(0x94A3B8, 0.15)
            };
            (1.0, color)
        }
    }
}

fn paint_header(p: &mut Painter<'_>, g: TrackGeometry) {
    fill(p, [0.0, 0.0, g.width, g.header], ink(0x1B1E27, 1.0));
    for lane in 0..g.keys {
        let left = g.lane_edge(lane);
        let right = g.lane_edge(lane + 1);
        fill(p, [left, 0.0, 1.0, g.header], ink(RULE, 1.0));
        if right - left >= 8.0 {
            p.label(
                [(left + right) * 0.5, g.header * 0.5],
                (lane + 1).to_string(),
                12.0,
                ink(0xE2E8F0, 1.0),
            );
        }
    }
    fill(p, [0.0, g.header - 1.0, g.width, 1.0], ink(RULE, 1.0));
}

fn paint_ruler(p: &mut Painter<'_>, g: TrackGeometry, grid: &[(f32, GridLine)]) {
    fill(
        p,
        [0.0, g.header, g.gutter, g.height - g.header],
        ink(0x161922, 1.0),
    );
    let mut labels = Vec::<f32>::new();
    for &(y, line) in grid {
        if let GridKind::Measure(number) = line.kind {
            fill(p, [g.gutter - 7.0, y - 1.0, 7.0, 2.0], ink(0x64748B, 1.0));
            let center = y - 7.0;
            if center >= g.header + 6.0
                && center <= g.height - 6.0
                && labels.last().is_none_or(|last| last - center >= 14.0)
            {
                p.label(
                    [g.gutter * 0.5, center],
                    format!("M{number}"),
                    11.0,
                    ink(0xD2DAE8, 1.0),
                );
                labels.push(center);
            }
        }
    }
    let first = g.time_at(g.height).ceil() as i64;
    let last = g.time_at(g.header).floor() as i64;
    for second in first..=last {
        let y = g.y_at(second as f64);
        fill(p, [g.gutter - 4.0, y, 4.0, 1.0], ink(0x788499, 1.0));
        let center = y + 7.0;
        if center < g.header + 6.0
            || center > g.height - 6.0
            || labels.iter().any(|label| (label - center).abs() < 13.0)
        {
            continue;
        }
        let absolute = second.unsigned_abs();
        let sign = if second < 0 { "−" } else { "" };
        let text = format!("{sign}{}:{:02}", absolute / 60, absolute % 60);
        p.label([g.gutter * 0.5, center], text, 10.0, ink(0x94A3B8, 1.0));
    }
}

fn half_cap(kind: NoteKind) -> f32 {
    match kind {
        NoteKind::Tap => HALF_TAP,
        NoteKind::Hold => HALF_HOLD_CAP,
    }
}

#[derive(Clone, Copy)]
enum NoteStyle {
    Normal,
    Selected,
    EraseHover,
    Ghost { invalid: bool },
}

fn paint_note(p: &mut Painter<'_>, g: TrackGeometry, entry: &TimedNote, style: NoteStyle) {
    let (x, width) = g.note_x(entry.note.lane);
    if width <= 0.0 {
        return;
    }
    let head = g.y_at(entry.start_sec);
    let tail = g.y_at(entry.end_sec);
    let alpha = if matches!(style, NoteStyle::Ghost { .. }) {
        0.52
    } else {
        1.0
    };
    let hue = note_color(g.keys, entry.color);
    let color = ink(hue, alpha);
    let outline = ink(0xFFFFFF, alpha);
    let half_cap = half_cap(entry.note.kind);
    if entry.note.kind == NoteKind::Hold {
        let top = tail.max(g.header);
        let bottom = head.min(g.height);
        fill(p, [x, top, width, bottom - top], ink(hue, 0.40 * alpha));
    }
    let mut cap = |y: f32| {
        if y + half_cap >= g.header && y - half_cap <= g.height {
            p.rect(
                [x, y - half_cap, width, half_cap * 2.0],
                3.0,
                color,
                1.0,
                outline,
            );
        }
    };
    cap(head);
    if entry.note.kind == NoteKind::Hold {
        cap(tail);
    }
    let border = match style {
        NoteStyle::Selected => Some(0x22C55E),
        NoteStyle::EraseHover | NoteStyle::Ghost { invalid: true } => Some(0xF87171),
        _ => None,
    };
    if let Some(border) = border {
        // Keep a long hold's sides visible without inventing endcaps at viewport edges.
        let top = (tail - half_cap - SELECTION_BORDER).max(g.header - 8.0);
        let bottom = (head + half_cap + SELECTION_BORDER).min(g.height + 8.0);
        p.rect(
            [
                x - SELECTION_BORDER,
                top,
                width + 2.0 * SELECTION_BORDER,
                bottom - top,
            ],
            4.0,
            ink(0, 0.0),
            SELECTION_BORDER,
            ink(border, 1.0),
        );
    }
}

pub(super) fn track_canvas(view: &Editor, now: f64, cx: &Context<Editor>) -> impl IntoElement {
    let editor = cx.entity();
    let audio = Arc::clone(&view.audio);
    canvas(
        move |bounds, _, cx| {
            let view = editor.read(cx);
            view.track_bounds.set(bounds);
            let g = geometry(bounds, view.chart.settings.key_count, now, view.pps);
            let (from, through) = g.note_window();
            let overlay = view.track_overlay(g);
            let notes: Vec<_> = view
                .index
                .visible(from, through)
                .filter(|n| !overlay.erased.contains(&n.note.id))
                .map(|n| {
                    let in_box = overlay
                        .marquee
                        .is_some_and(|rect| g.note_bounds(n).intersects(&rect));
                    let style = if overlay.erase_hover == Some(n.note.id) {
                        NoteStyle::EraseHover
                    } else if in_box
                        || (!overlay.replace_selection && view.selected.contains(&n.note.id))
                    {
                        NoteStyle::Selected
                    } else {
                        NoteStyle::Normal
                    };
                    (*n, style)
                })
                .collect();
            let grid = visible_grid(&view.chart, &view.index.tempo, g, view.snap);
            (g, notes, grid, overlay)
        },
        move |bounds, (g, notes, grid, overlay), window, cx| {
            let mask = |x, y, w, h| {
                Some(ContentMask {
                    bounds: Bounds::new(bounds.origin + point(px(x), px(y)), size(px(w), px(h))),
                })
            };
            window.with_content_mask(mask(0.0, 0.0, g.width, g.header), |window| {
                paint_header(&mut Painter::new(bounds, window, cx), g);
            });
            let height = g.height - g.header;
            if height <= 0.0 {
                return;
            }
            window.with_content_mask(mask(0.0, g.header, g.gutter, height), |window| {
                paint_ruler(&mut Painter::new(bounds, window, cx), g, &grid);
            });
            let width = g.width - g.gutter;
            if width <= 0.0 {
                return;
            }
            window.with_content_mask(mask(g.gutter, g.header, width, height), |window| {
                let mut p = Painter::new(bounds, window, cx);
                for lane in 0..g.keys {
                    let left = g.lane_edge(lane);
                    let shade = if lane % 2 == 0 { 0x161922 } else { 0x191D28 };
                    fill(
                        &mut p,
                        [left, g.header, g.lane_edge(lane + 1) - left, height],
                        ink(shade, 1.0),
                    );
                }
                let center = g.gutter + width * 0.5;
                for (top, bottom, peak) in waveform_rows(&audio, g) {
                    let span = peak * width;
                    fill(
                        &mut p,
                        [center - span * 0.5, top, span, bottom - top],
                        ink(0x64B4FF, 0.22),
                    );
                }
                for lane in 0..g.keys {
                    fill(
                        &mut p,
                        [g.lane_edge(lane), g.header, 1.0, height],
                        ink(RULE, 1.0),
                    );
                }
                for (y, line) in grid {
                    let (weight, color) = grid_style(line);
                    fill(&mut p, [g.gutter, y - weight * 0.5, width, weight], color);
                }
                for (note, style) in &notes {
                    paint_note(&mut p, g, note, *style);
                }
                for note in &overlay.ghosts {
                    paint_note(
                        &mut p,
                        g,
                        note,
                        NoteStyle::Ghost {
                            invalid: overlay.invalid,
                        },
                    );
                }
                if let Some((lane, sec)) = overlay.handle {
                    let (left, width) = g.note_x(lane);
                    fill(
                        &mut p,
                        [left + width * 0.2, g.y_at(sec) - 1.0, width * 0.6, 2.0],
                        ink(0xFFFFFF, 1.0),
                    );
                }
                if let Some(area) = overlay.marquee {
                    p.rect(
                        [area.left(), area.top(), area.size.width, area.size.height],
                        0.0,
                        ink(0x22C55E, 0.12),
                        1.0,
                        ink(0x22C55E, 0.88),
                    );
                }
                fill(
                    &mut p,
                    [g.gutter, g.judge - 1.0, width, 2.0],
                    ink(0xEF4444, 1.0),
                );
            });
        },
    )
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BpmEvent, Note, NoteIndex};

    fn layout(w: f32, h: f32, keys: u8, now: f64, pps: f32) -> TrackGeometry {
        geometry(
            Bounds::new(point(px(17.0), px(44.0)), size(px(w), px(h))),
            keys,
            now,
            pps,
        )
    }

    #[test]
    fn lanes_share_edges_and_judge_stays_at_eighty_percent_of_the_body() {
        for keys in [6, 8] {
            for pps in [80.0, 300.0, 1200.0] {
                let g = layout(649.5, 524.0, keys, 123.5, pps);
                assert_eq!(
                    (g.gutter, g.header, g.lane_edge(0), g.lane_edge(keys)),
                    (48.0, 24.0, 48.0, 649.5)
                );
                for lane in 0..keys {
                    let width = g.lane_edge(lane + 1) - g.lane_edge(lane);
                    assert!((width - (649.5 - 48.0) / f32::from(keys)).abs() < 0.0001);
                }
                assert_eq!(g.y_at(123.5), 424.0);
                assert_eq!(g.y_at(123.75), 424.0 - pps * 0.25);
                assert!((g.time_at(g.y_at(123.75)) - 123.75).abs() < 1e-8);
                let later = layout(649.5, 524.0, keys, 123.75, pps);
                assert_eq!(later.judge, g.judge);
                assert_eq!(later.y_at(123.75) - g.y_at(123.75), 0.25 * pps);
            }
        }
        let collapsed = layout(20.0, 10.0, 8, 0.0, 80.0);
        assert_eq!((collapsed.header, collapsed.judge), (10.0, 10.0));
        assert_eq!(collapsed.lane_edge(0), collapsed.lane_edge(8));
    }

    #[test]
    fn waveform_uses_recording_time_and_clips_the_final_partial_row() {
        let rate = 10_240;
        let mut stereo = vec![0.0; 259 * 2];
        stereo[2 * 128 + 1] = -0.75;
        stereo[2 * 258] = 1.2;
        let audio = AudioData::from_stereo(stereo, rate).unwrap();
        let g = layout(648.0, 424.0, 8, 0.0, 80.0);
        let rows: Vec<_> = waveform_rows(&audio, g).collect();
        assert_eq!(
            rows,
            [
                (g.y_at(256.0 / 10_240.0), g.y_at(128.0 / 10_240.0), 0.75),
                (g.y_at(audio.duration_sec), g.y_at(256.0 / 10_240.0), 1.0),
            ]
        );
        let zoomed = layout(648.0, 424.0, 8, 0.0, 1200.0);
        let last = waveform_rows(&audio, zoomed).last().unwrap();
        assert_eq!(last.0, zoomed.y_at(audio.duration_sec));
        assert!(last.1 < zoomed.y_at(250.0 / 10_240.0));
        for now in [-20.0, 20.0] {
            assert_eq!(
                waveform_rows(&audio, layout(648.0, 424.0, 8, now, 80.0)).count(),
                0
            );
        }
    }

    #[test]
    fn note_window_keeps_crossing_holds_and_partially_visible_taps() {
        let g = layout(648.0, 424.0, 8, 2.0, 320.0);
        let chart = ChartData {
            notes: vec![
                Note::hold(1, 0, 0, 19_200),
                Note::tap(2, 1, 11_580),
                Note::tap(3, 2, 11_760),
            ],
            ..ChartData::default()
        };
        let index = NoteIndex::new(&chart);
        let (from, through) = g.note_window();
        let visible: Vec<_> = index.visible(from, through).map(|n| n.note.id).collect();
        assert_eq!(visible, [1, 2]);
    }

    #[test]
    fn extreme_tempo_grid_is_bounded_by_viewport_pixels() {
        let chart = ChartData {
            bpm_events: vec![BpmEvent { tick: 0, bpm: 1e15 }],
            ..ChartData::default()
        };
        let g = layout(648.0, 424.0, 8, 3.0, 80.0);
        let lines = visible_grid(&chart, &chart.tempo_map(), g, 64);
        assert_eq!(lines.len(), 400);
        assert!(
            lines
                .iter()
                .all(|(_, line)| matches!(line.kind, GridKind::Measure(_)))
        );
    }
}
