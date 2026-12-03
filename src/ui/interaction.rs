use super::{
    app_view::Editor,
    track_canvas::{TrackGeometry, geometry},
};
use crate::model::{
    Chords, Note, NoteIndex, NoteKind, TimedNote, snap_tick, snap_ticks, validate_notes,
};
use gpui::{
    Bounds, Context, CursorStyle, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, ScrollWheelEvent, Window, point, px,
};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Tool {
    #[default]
    Select,
    SelectForward,
    Tap,
    Hold,
    Eraser,
}

#[derive(Default)]
pub(super) struct PointerState {
    cursor: Option<Point<Pixels>>,
    drag: Option<Drag>,
    modifiers: Modifiers,
}

impl PointerState {
    pub(super) fn cancel_drag(&mut self) -> bool {
        self.drag.take().is_some()
    }

    pub(super) fn at(position: Point<Pixels>) -> Self {
        Self {
            cursor: Some(position),
            drag: None,
            modifiers: Modifiers::none(),
        }
    }
}

#[derive(Clone, Copy)]
struct Target {
    pos: Point<f32>,
    lane: u8,
    raw_tick: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Part {
    Body,
    Head,
    Tail,
}

#[derive(Clone, Copy)]
struct Hit {
    note: Note,
    part: Part,
}

const HIT_TOLERANCE: f32 = 6.0;

fn hit_test(index: &NoteIndex, g: TrackGeometry, target: Target) -> Option<Hit> {
    let (left, width) = g.note_x(target.lane);
    if target.pos.x < left || target.pos.x > left + width {
        return None;
    }
    let y = target.pos.y;
    // Index times are f64 but the painted cap was rounded to an f32 pixel.
    // Fetch nearby candidates generously, then hit-test the exact drawn coordinates.
    index
        .visible(
            g.time_at(y + HIT_TOLERANCE + 1.0),
            g.time_at(y - HIT_TOLERANCE - 1.0),
        )
        .filter(|entry| entry.note.lane == target.lane)
        .filter_map(|entry| {
            let head = g.y_at(entry.start_sec);
            let tail = g.y_at(entry.end_sec);
            let dh = (head - y).abs();
            let dt = (tail - y).abs();
            let (distance, part) = match entry.note.kind {
                NoteKind::Tap if dh <= HIT_TOLERANCE => (dh, Part::Body),
                NoteKind::Hold if dh.min(dt) <= HIT_TOLERANCE => {
                    if dh <= dt {
                        (dh, Part::Head)
                    } else {
                        (dt, Part::Tail)
                    }
                }
                NoteKind::Hold if y >= tail && y <= head => (0.0, Part::Body),
                _ => return None,
            };
            Some((
                distance,
                Hit {
                    note: entry.note,
                    part,
                },
            ))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, hit)| hit)
}

fn segment_intersects_rect(a: Point<f32>, b: Point<f32>, rect: Bounds<f32>) -> bool {
    let min_x = rect.left();
    let max_x = rect.right();
    let min_y = rect.top();
    let max_y = rect.bottom();
    if max_x < min_x || max_y < min_y {
        return false;
    }
    let mut t0 = 0.0_f32;
    let mut t1 = 1.0_f32;
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    for (p, q) in [
        (-dx, a.x - min_x),
        (dx, max_x - a.x),
        (-dy, a.y - min_y),
        (dy, max_y - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return false;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return false;
                }
                t0 = t0.max(r);
            } else {
                if r < t0 {
                    return false;
                }
                t1 = t1.min(r);
            }
        }
    }
    t0 <= t1
}

fn sweep_erase(
    index: &NoteIndex,
    g: TrackGeometry,
    from_pos: Point<f32>,
    to_pos: Point<f32>,
    erased: &mut HashSet<u64>,
) -> bool {
    let min_y = from_pos.y.min(to_pos.y);
    let max_y = from_pos.y.max(to_pos.y);
    let from_time = g.time_at(max_y + HIT_TOLERANCE + 1.0);
    let through_time = g.time_at(min_y - HIT_TOLERANCE - 1.0);
    let mut changed = false;
    for entry in index.visible(from_time, through_time) {
        if erased.contains(&entry.note.id) {
            continue;
        }
        let (left, width) = g.note_x(entry.note.lane);
        if width <= 0.0 {
            continue;
        }
        let top = (g.y_at(entry.end_sec) - HIT_TOLERANCE).max(g.header);
        let bottom = (g.y_at(entry.start_sec) + HIT_TOLERANCE).min(g.height);
        if bottom < top {
            continue;
        }
        let rect = Bounds::new(point(left, top), gpui::size(width, bottom - top));
        if segment_intersects_rect(from_pos, to_pos, rect) {
            changed |= erased.insert(entry.note.id);
        }
    }
    changed
}

fn assign_note_ids(existing: &[Note], inserted: &mut [Note]) {
    let max = existing.iter().map(|n| n.id).max().unwrap_or(0);
    let mut id = max.wrapping_add(1);
    let occupied = max
        .checked_add(inserted.len() as u64)
        .is_none()
        .then(|| existing.iter().map(|n| n.id).collect::<HashSet<_>>());
    for note in inserted {
        while occupied.as_ref().is_some_and(|ids| ids.contains(&id)) {
            id = id.wrapping_add(1);
        }
        note.id = id;
        id = id.wrapping_add(1);
    }
}

struct Draft {
    notes: Vec<TimedNote>,
    valid: bool,
}

impl Draft {
    fn invalid_at(&self, duration: f64) -> bool {
        !self.valid || self.notes.iter().any(|n| n.exceeds_audio(duration))
    }

    /// A preview needs only the proposed notes, their chord partners and the intervals
    /// they could intersect. The final commit validates the whole chart again.
    fn new(index: &NoteIndex, keys: u8, mut proposed: Vec<Note>, insert: bool) -> Self {
        let replaced: HashSet<_> = if insert {
            HashSet::new()
        } else {
            proposed.iter().map(|n| n.id).collect()
        };
        let mut neighbors = HashMap::new();
        for note in &proposed {
            let start = index.tempo.tick_to_sec(note.start_tick);
            let end = index.tempo.tick_to_sec(note.end_tick());
            for entry in index.visible(start, end) {
                let n = entry.note;
                if (n.lane == note.lane || n.start_tick == note.start_tick)
                    && !replaced.contains(&n.id)
                {
                    neighbors.insert(n.id, n);
                }
            }
        }
        let mut neighborhood: Vec<_> = neighbors.into_values().collect();
        if insert {
            assign_note_ids(&neighborhood, &mut proposed);
        }
        neighborhood.extend_from_slice(&proposed);
        let valid = validate_notes(&neighborhood, keys).is_ok();
        let chords = Chords::new(&neighborhood);
        let notes = proposed
            .into_iter()
            .map(|note| TimedNote {
                start_sec: index.tempo.tick_to_sec(note.start_tick),
                end_sec: index.tempo.tick_to_sec(note.end_tick()),
                color: chords.color(note.start_tick),
                note,
            })
            .collect();
        Self { notes, valid }
    }
}

enum Action {
    Box {
        add: bool,
    },
    Hold {
        start: i64,
    },
    Notes {
        hit: Hit,
        originals: Vec<Note>,
    },
    Erase {
        button: MouseButton,
        erased: HashSet<u64>,
        last_pos: Point<f32>,
    },
}

impl Action {
    fn button(&self) -> MouseButton {
        match self {
            Self::Erase { button, .. } => *button,
            _ => MouseButton::Left,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Delta {
    ticks: i64,
    lanes: i16,
}

impl Delta {
    fn translate(self, originals: &[Note]) -> Option<Vec<Note>> {
        originals
            .iter()
            .map(|n| {
                Some(Note {
                    lane: u8::try_from(i16::from(n.lane) + self.lanes).unwrap_or(u8::MAX),
                    start_tick: n.start_tick.checked_add(self.ticks)?,
                    ..*n
                })
            })
            .collect()
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Time,
    Lane,
}

struct Drag {
    origin: Target,
    action: Action,
    remove_on_click: bool,
    locked_axis: Option<Axis>,
    moved: bool,
    last_delta: Option<(Delta, u32, bool)>,
    draft: Option<Draft>,
}

impl Drag {
    fn new(origin: Target, action: Action) -> Self {
        Self {
            origin,
            action,
            remove_on_click: false,
            locked_axis: None,
            moved: false,
            last_delta: None,
            draft: None,
        }
    }

    fn update(
        &mut self,
        target: Target,
        index: &NoteIndex,
        keys: u8,
        snap: u32,
        modifiers: Modifiers,
    ) {
        let offset = target.pos - self.origin.pos;
        let snapped = snap_tick(target.raw_tick, snap);
        self.moved |= offset.x.hypot(offset.y) >= 3.0
            || target.lane != self.origin.lane
            || (offset.y != 0.0 && snapped != snap_tick(self.origin.raw_tick, snap));
        if !self.moved {
            return;
        }
        let copying = modifiers.alt && matches!(self.action, Action::Notes { .. });
        let mut trim = None;
        let delta = match &self.action {
            Action::Box { .. } | Action::Erase { .. } => return,
            Action::Hold { start } => Delta {
                ticks: snapped - start,
                lanes: 0,
            },
            Action::Notes { hit, originals }
                if !copying && originals.len() == 1 && hit.part != Part::Body =>
            {
                trim = Some(hit.part);
                let edge = if hit.part == Part::Head {
                    hit.note.start_tick
                } else {
                    hit.note.end_tick()
                };
                Delta {
                    ticks: snapped - edge,
                    lanes: 0,
                }
            }
            Action::Notes { hit, .. } => {
                if modifiers.shift {
                    self.locked_axis
                        .get_or_insert(if offset.x.abs() >= offset.y.abs() {
                            Axis::Lane
                        } else {
                            Axis::Time
                        });
                } else {
                    self.locked_axis = None;
                }
                let ticks = if offset.y == 0.0 || self.locked_axis == Some(Axis::Lane) {
                    0
                } else {
                    snap_tick(
                        hit.note.start_tick as f64 + (target.raw_tick - self.origin.raw_tick),
                        snap,
                    ) - hit.note.start_tick
                };
                let lanes = if self.locked_axis == Some(Axis::Time) {
                    0
                } else {
                    i16::from(target.lane) - i16::from(self.origin.lane)
                };
                Delta { ticks, lanes }
            }
        };
        if self.last_delta == Some((delta, snap, copying)) {
            return;
        }
        self.last_delta = Some((delta, snap, copying));
        let notes = match &self.action {
            Action::Hold { start } if delta.ticks >= snap_ticks(snap) => {
                Some(vec![Note::hold(0, self.origin.lane, *start, delta.ticks)])
            }
            Action::Notes { hit, .. } if trim.is_some() && delta.ticks != 0 => {
                let (start, end) = if trim == Some(Part::Head) {
                    (snapped, hit.note.end_tick())
                } else {
                    (hit.note.start_tick, snapped)
                };
                (start < end)
                    .then(|| vec![Note::hold(hit.note.id, hit.note.lane, start, end - start)])
            }
            Action::Notes { originals, .. } if delta.ticks != 0 || delta.lanes != 0 => {
                delta.translate(originals)
            }
            _ => None,
        };
        let insert = copying || matches!(self.action, Action::Hold { .. });
        self.draft = notes.map(|notes| Draft::new(index, keys, notes, insert));
    }

    fn marquee(&self, target: Target) -> Option<Bounds<f32>> {
        (self.moved && matches!(self.action, Action::Box { .. })).then(|| {
            let a = self.origin.pos;
            let b = target.pos;
            Bounds::from_corners(
                point(a.x.min(b.x), a.y.min(b.y)),
                point(a.x.max(b.x), a.y.max(b.y)),
            )
        })
    }
}

#[derive(Default)]
pub(super) struct TrackOverlay {
    pub(super) ghosts: Vec<TimedNote>,
    pub(super) invalid: bool,
    pub(super) marquee: Option<Bounds<f32>>,
    pub(super) handle: Option<(u8, f64)>,
    pub(super) replace_selection: bool,
    pub(super) erased: HashSet<u64>,
    pub(super) erase_hover: Option<u64>,
}

#[derive(Default)]
pub(super) struct PreviewOverlay {
    pub(super) ghosts: Vec<TimedNote>,
    pub(super) invalid: bool,
    pub(super) erased: HashSet<u64>,
}

impl Editor {
    fn track_geometry(&self) -> TrackGeometry {
        geometry(
            self.track_bounds.get(),
            self.chart.settings.key_count,
            self.engine.time(),
            self.pps,
        )
    }

    fn target(&self, g: TrackGeometry, position: Point<Pixels>) -> Option<Target> {
        let bounds = self.track_bounds.get();
        let mut pos = (position - bounds.origin).map(f32::from);
        if self
            .pointer
            .drag
            .as_ref()
            .is_some_and(|d| matches!(d.action, Action::Box { .. }))
        {
            let right = f32::from(bounds.size.width).next_down();
            let bottom = f32::from(bounds.size.height).next_down();
            if right < g.gutter || bottom < g.header {
                return None;
            }
            pos.x = pos.x.clamp(g.gutter, right);
            pos.y = pos.y.clamp(g.header, bottom);
        }
        let lane = g.lane_at(pos)?;
        Some(Target {
            pos,
            lane,
            raw_tick: self.index.tempo.sec_to_tick_f64(g.time_at(pos.y)),
        })
    }

    pub(super) fn track_cursor(&self) -> CursorStyle {
        let mods = self.pointer.modifiers;
        if let Some(drag) = &self.pointer.drag {
            if drag
                .draft
                .as_ref()
                .is_some_and(|d| d.invalid_at(self.audio.duration_sec))
            {
                return CursorStyle::OperationNotAllowed;
            }
            return match &drag.action {
                Action::Notes { .. } if mods.alt => CursorStyle::DragCopy,
                Action::Notes { originals, hit }
                    if originals.len() == 1 && hit.part != Part::Body =>
                {
                    CursorStyle::ResizeUpDown
                }
                Action::Notes { .. } => CursorStyle::ClosedHand,
                _ => CursorStyle::Crosshair,
            };
        }
        let g = self.track_geometry();
        if let Some(target) = self.pointer.cursor.and_then(|pos| self.target(g, pos)) {
            if self.tool != Tool::Select {
                return CursorStyle::Crosshair;
            }
            if let Some(hit) = hit_test(&self.index, g, target) {
                if mods.alt {
                    return CursorStyle::DragCopy;
                }
                if hit.part != Part::Body
                    && !(self.selected.len() > 1 && self.selected.contains(&hit.note.id))
                {
                    return CursorStyle::ResizeUpDown;
                }
                return CursorStyle::OpenHand;
            }
        }
        CursorStyle::Arrow
    }

    pub(super) fn track_modifiers(&mut self, mods: Modifiers, cx: &mut Context<Self>) {
        if mods == self.pointer.modifiers {
            return;
        }
        self.pointer.modifiers = mods;
        let target = self
            .pointer
            .cursor
            .and_then(|p| self.target(self.track_geometry(), p));
        if let (Some(target), Some(drag)) = (target, &mut self.pointer.drag) {
            drag.update(
                target,
                &self.index,
                self.chart.settings.key_count,
                self.snap,
                mods,
            );
        }
        cx.notify();
    }

    fn hover_draft(&self, target: Target) -> Draft {
        let tick = snap_tick(target.raw_tick, self.snap);
        let n = if self.tool == Tool::Tap {
            Note::tap(0, target.lane, tick)
        } else {
            Note::hold(0, target.lane, tick, snap_ticks(self.snap))
        };
        Draft::new(&self.index, self.chart.settings.key_count, vec![n], true)
    }

    pub(super) fn preview_overlay(&self, g: TrackGeometry) -> PreviewOverlay {
        let mut overlay = PreviewOverlay::default();
        if self.files.busy || self.dialog.is_some() {
            return overlay;
        }
        if let Some(drag) = &self.pointer.drag {
            if let Action::Erase { erased, .. } = &drag.action {
                overlay.erased = erased.clone();
                return overlay;
            }
            if let Some(draft) = &drag.draft {
                overlay.invalid = draft.invalid_at(self.audio.duration_sec);
                overlay.ghosts.extend(
                    draft
                        .notes
                        .iter()
                        .filter(|n| n.note.lane < self.chart.settings.key_count)
                        .copied(),
                );
            } else if let Action::Hold { start } = drag.action {
                let head = Note::tap(0, drag.origin.lane, start);
                let draft =
                    Draft::new(&self.index, self.chart.settings.key_count, vec![head], true);
                overlay.invalid = draft.invalid_at(self.audio.duration_sec);
                overlay.ghosts = draft.notes;
            }
            return overlay;
        }
        if matches!(self.tool, Tool::Tap | Tool::Hold)
            && let Some(target) = self.pointer.cursor.and_then(|pos| self.target(g, pos))
        {
            let draft = self.hover_draft(target);
            overlay.invalid = draft.invalid_at(self.audio.duration_sec);
            overlay.ghosts = draft.notes;
        }
        overlay
    }

    pub(super) fn track_overlay(&self, g: TrackGeometry) -> TrackOverlay {
        let mut overlay = TrackOverlay::default();
        if let Some(drag) = &self.pointer.drag
            && let Action::Erase { erased, .. } = &drag.action
        {
            overlay.erased = erased.clone();
            return overlay;
        }
        let Some(target) = self.pointer.cursor.and_then(|pos| self.target(g, pos)) else {
            return overlay;
        };
        if let Some(drag) = &self.pointer.drag {
            overlay.marquee = drag.marquee(target);
            overlay.replace_selection = matches!(drag.action, Action::Box { add: false });
            if let Some(draft) = &drag.draft {
                let (from, through) = g.note_window();
                overlay.invalid = draft.invalid_at(self.audio.duration_sec);
                overlay.ghosts.extend(
                    draft
                        .notes
                        .iter()
                        .filter(|n| {
                            n.note.lane < self.chart.settings.key_count
                                && n.end_sec >= from
                                && n.start_sec <= through
                        })
                        .copied(),
                );
            } else if let Action::Hold { start } = drag.action {
                let head = Note::tap(0, drag.origin.lane, start);
                let draft =
                    Draft::new(&self.index, self.chart.settings.key_count, vec![head], true);
                overlay.invalid = draft.invalid_at(self.audio.duration_sec);
                overlay.ghosts = draft.notes;
            }
            return overlay;
        }
        if matches!(self.tool, Tool::Tap | Tool::Hold) {
            let draft = self.hover_draft(target);
            overlay.invalid = draft.invalid_at(self.audio.duration_sec);
            overlay.ghosts = draft.notes;
        } else if self.tool == Tool::Eraser {
            overlay.erase_hover = hit_test(&self.index, g, target).map(|hit| hit.note.id);
        } else if self.tool == Tool::Select
            && !self.pointer.modifiers.alt
            && let Some(hit) = hit_test(&self.index, g, target)
            && !(self.selected.len() > 1 && self.selected.contains(&hit.note.id))
        {
            let tick = match hit.part {
                Part::Head => hit.note.start_tick,
                Part::Tail => hit.note.end_tick(),
                Part::Body => return overlay,
            };
            overlay.handle = Some((hit.note.lane, self.index.tempo.tick_to_sec(tick)));
        }
        overlay
    }

    pub(super) fn paste_notes(&mut self, cx: &mut Context<Self>) {
        let Some(first) = self.copied_notes.iter().map(|n| n.start_tick).min() else {
            return;
        };
        let delta = Delta {
            ticks: self.playhead_tick() - first,
            lanes: 0,
        };
        let Some(notes) = delta.translate(&self.copied_notes) else {
            self.message = Some("粘贴位置超出 tick 范围".into());
            return;
        };
        self.insert_notes(notes, true, cx);
    }

    fn insert_notes(&mut self, mut notes: Vec<Note>, select: bool, cx: &mut Context<Self>) {
        assign_note_ids(&self.chart.notes, &mut notes);
        let mut chart = (*self.chart).clone();
        chart.notes.extend_from_slice(&notes);
        if self.commit_chart(chart, cx) && select {
            self.selected = notes.iter().map(|n| n.id).collect();
            self.tool = Tool::Select;
        }
    }

    fn edit_notes(&mut self, notes: Vec<Note>, cx: &mut Context<Self>) {
        let edits: HashMap<_, _> = notes.into_iter().map(|n| (n.id, n)).collect();
        let mut chart = (*self.chart).clone();
        for note in &mut chart.notes {
            if let Some(edited) = edits.get(&note.id) {
                *note = *edited;
            }
        }
        self.commit_chart(chart, cx);
    }

    pub(super) fn delete_selected(&mut self, cx: &mut Context<Self>) {
        let mut chart = (*self.chart).clone();
        chart.notes.retain(|n| !self.selected.contains(&n.id));
        self.commit_chart(chart, cx);
    }

    fn commit_erased(&mut self, erased: HashSet<u64>, cx: &mut Context<Self>) {
        if erased.is_empty() {
            return;
        }
        let mut chart = (*self.chart).clone();
        chart.notes.retain(|n| !erased.contains(&n.id));
        self.commit_chart(chart, cx);
    }

    pub(super) fn selected_notes(&self) -> Vec<Note> {
        self.chart
            .notes
            .iter()
            .filter(|n| self.selected.contains(&n.id))
            .copied()
            .collect()
    }

    pub(super) fn nudge_notes(&mut self, cells: i64, lanes: i16, cx: &mut Context<Self>) {
        if self.selected.is_empty() {
            return;
        }
        let delta = Delta {
            ticks: cells * snap_ticks(self.snap),
            lanes,
        };
        if let Some(notes) = delta.translate(&self.selected_notes()) {
            self.edit_notes(notes, cx);
        } else {
            self.message = Some("移动位置超出 tick 范围".into());
        }
    }

    pub(super) fn track_down(
        &mut self,
        e: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(e.button, MouseButton::Left | MouseButton::Right) {
            return;
        }
        let mut g = self.track_geometry();
        let local = (e.position - self.track_bounds.get().origin).map(f32::from);
        if e.button == MouseButton::Left
            && local.x >= 0.0
            && local.x < g.gutter
            && local.y >= g.header
        {
            let tick = snap_tick(
                self.index.tempo.sec_to_tick_f64(g.time_at(local.y)),
                self.snap,
            );
            self.engine.pause();
            self.engine.seek(self.index.tempo.tick_to_sec(tick));
            self.focus.focus(window);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(mut target) = self.target(g, e.position) else {
            return;
        };
        self.focus.focus(window);
        if e.button == MouseButton::Left
            && matches!(self.tool, Tool::Select | Tool::SelectForward | Tool::Hold)
            && self.engine.is_playing()
        {
            self.engine.pause();
            g = self.track_geometry();
            target.raw_tick = self.index.tempo.sec_to_tick_f64(g.time_at(target.pos.y));
        }
        self.pointer = PointerState::at(e.position);
        self.pointer.modifiers = e.modifiers;
        cx.stop_propagation();
        match (e.button, self.tool) {
            (MouseButton::Right, _) | (_, Tool::Eraser) => {
                let mut erased = HashSet::new();
                if let Some(hit) = hit_test(&self.index, g, target) {
                    erased.insert(hit.note.id);
                }
                self.pointer.drag = Some(Drag::new(
                    target,
                    Action::Erase {
                        button: e.button,
                        erased,
                        last_pos: target.pos,
                    },
                ));
            }
            (_, Tool::Tap) => self.insert_notes(
                vec![Note::tap(
                    0,
                    target.lane,
                    snap_tick(target.raw_tick, self.snap),
                )],
                false,
                cx,
            ),
            (_, Tool::SelectForward) => {
                let tick = hit_test(&self.index, g, target).map_or_else(
                    || snap_tick(target.raw_tick, self.snap),
                    |h| h.note.start_tick,
                );
                self.selected = self
                    .chart
                    .notes
                    .iter()
                    .filter(|n| {
                        n.start_tick >= tick && (!e.modifiers.shift || n.lane == target.lane)
                    })
                    .map(|n| n.id)
                    .collect();
                self.tool = Tool::Select;
            }
            (_, Tool::Hold) => {
                self.pointer.drag = Some(Drag::new(
                    target,
                    Action::Hold {
                        start: snap_tick(target.raw_tick, self.snap),
                    },
                ));
            }
            (_, Tool::Select) => {
                self.begin_selection(target, hit_test(&self.index, g, target), e.modifiers.shift)
            }
        }
        cx.notify();
    }

    fn begin_selection(&mut self, target: Target, hit: Option<Hit>, shift: bool) {
        let Some(hit) = hit else {
            self.pointer.drag = Some(Drag::new(target, Action::Box { add: shift }));
            return;
        };
        let was_selected = self.selected.contains(&hit.note.id);
        if !shift && !was_selected {
            self.selected.clear();
        }
        self.selected.insert(hit.note.id);
        let originals = if self.selected.len() == 1 {
            vec![hit.note]
        } else {
            self.selected_notes()
        };
        let mut drag = Drag::new(target, Action::Notes { hit, originals });
        drag.remove_on_click = shift && was_selected;
        self.pointer.drag = Some(drag);
    }

    pub(super) fn track_move(
        &mut self,
        e: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let g = self.track_geometry();
        let target = self.target(g, e.position);
        let cursor = target.map(|_| e.position);
        let previous = self.pointer.cursor;
        self.pointer.cursor = cursor;
        let changed_modifiers = self.pointer.modifiers != e.modifiers;
        self.pointer.modifiers = e.modifiers;
        let had_drag = self.pointer.drag.is_some();
        let drag_matches = self
            .pointer
            .drag
            .as_ref()
            .is_some_and(|drag| e.pressed_button == Some(drag.action.button()));
        let mut erased_changed = false;
        if !drag_matches {
            if let Some(drag) = self.pointer.drag.take()
                && let Action::Erase { erased, .. } = drag.action
            {
                self.commit_erased(erased, cx);
            }
        } else if let Some(drag) = &mut self.pointer.drag {
            if let Action::Erase {
                erased, last_pos, ..
            } = &mut drag.action
            {
                let local = (e.position - self.track_bounds.get().origin).map(f32::from);
                erased_changed = sweep_erase(&self.index, g, *last_pos, local, erased);
                *last_pos = local;
            } else if let Some(target) = target {
                drag.update(
                    target,
                    &self.index,
                    self.chart.settings.key_count,
                    self.snap,
                    e.modifiers,
                );
            }
        }
        if previous != cursor || had_drag || changed_modifiers || erased_changed {
            cx.notify();
        }
    }

    pub(super) fn track_up(
        &mut self,
        e: &MouseUpEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(e.button, MouseButton::Left | MouseButton::Right) {
            return;
        }
        if self
            .pointer
            .drag
            .as_ref()
            .is_none_or(|drag| drag.action.button() != e.button)
        {
            return;
        }
        let g = self.track_geometry();
        let target = self.target(g, e.position);
        let Some(mut drag) = self.pointer.drag.take() else {
            return;
        };
        self.pointer.modifiers = e.modifiers;
        self.pointer.cursor = target.map(|_| e.position);
        cx.notify();
        if let Action::Erase {
            mut erased,
            last_pos,
            ..
        } = drag.action
        {
            let local = (e.position - self.track_bounds.get().origin).map(f32::from);
            if (local.x - last_pos.x).hypot(local.y - last_pos.y) > 0.0 {
                sweep_erase(&self.index, g, last_pos, local, &mut erased);
            }
            self.commit_erased(erased, cx);
            return;
        }
        let Some(target) = target else { return };
        drag.update(
            target,
            &self.index,
            self.chart.settings.key_count,
            self.snap,
            e.modifiers,
        );
        if matches!(drag.action, Action::Box { add: false }) {
            self.selected.clear();
        }
        if !drag.moved {
            if let Action::Notes { hit, .. } = drag.action {
                if drag.remove_on_click {
                    self.selected.remove(&hit.note.id);
                } else if !e.modifiers.shift && !e.modifiers.alt {
                    self.selected = HashSet::from([hit.note.id]);
                }
            }
            return;
        }
        if let Some(area) = drag.marquee(target) {
            let from = g.time_at(area.bottom() + 6.0);
            let through = g.time_at(area.top() - 6.0);
            self.selected.extend(
                self.index
                    .visible(from, through)
                    .filter(|entry| g.note_bounds(entry).intersects(&area))
                    .map(|e| e.note.id),
            );
        } else if let Some(draft) = drag.draft {
            let draw = matches!(drag.action, Action::Hold { .. });
            let notes = draft.notes.into_iter().map(|n| n.note).collect();
            if draw || e.modifiers.alt {
                self.insert_notes(notes, !draw, cx);
            } else {
                self.edit_notes(notes, cx);
            }
        }
    }

    pub(super) fn track_wheel(
        &mut self,
        e: &ScrollWheelEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.track_bounds.get().contains(&e.position) {
            return;
        }
        cx.stop_propagation();
        if self.pointer.drag.is_some() {
            return;
        }
        let dy = f32::from(e.delta.pixel_delta(px(40.0)).y);
        if !dy.is_finite() || dy == 0.0 {
            return;
        }
        if e.modifiers.control || e.modifiers.platform {
            self.pps = (self.pps * (dy / 240.0).exp2()).clamp(80.0, 1200.0);
        } else {
            self.engine
                .scrub_to(self.engine.time() + f64::from(dy) / f64::from(self.pps));
        }
        self.pointer.cursor = Some(e.position);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{BpmEvent, ChartData, NoteColor};
    use gpui::size;

    #[test]
    fn ghost_chords_use_heads_and_validate_the_proposed_group_together() {
        let chart = ChartData {
            notes: vec![
                Note::hold(0, 0, 480, 480),
                Note::tap(u64::MAX, 1, 1920),
                Note::tap(4, 2, 1920),
            ],
            ..ChartData::default()
        };
        let index = NoteIndex::new(&chart);
        let ghost = |lane, tick| Draft::new(&index, 8, vec![Note::tap(0, lane, tick)], true);
        let at_head = ghost(3, 480);
        assert!(at_head.valid);
        assert_eq!(at_head.notes[0].color, NoteColor::Yellow);
        let at_tail = ghost(3, 960);
        assert!(at_tail.valid);
        assert_eq!(at_tail.notes[0].color, NoteColor::Blue);
        assert!(!ghost(0, 960).valid);
        let exchange = Draft::new(
            &index,
            8,
            vec![Note::tap(4, 1, 1920), Note::tap(u64::MAX, 2, 1920)],
            false,
        );
        assert!(exchange.valid);
        assert!(exchange.notes.iter().all(|n| n.color == NoteColor::Yellow));
        let mut copies = [Note::tap(0, 0, 0); 2];
        assign_note_ids(&chart.notes, &mut copies);
        assert_eq!(copies.map(|n| n.id), [1, 2]);
    }

    #[test]
    fn a_whole_snap_cell_can_be_dragged_even_when_it_is_smaller_than_three_pixels() {
        let chart = ChartData::default();
        let index = NoteIndex::new(&chart);
        let origin = Target {
            pos: point(200.0, 200.0),
            lane: 2,
            raw_tick: 480.0,
        };
        let mut drag = Drag::new(origin, Action::Hold { start: 480 });
        drag.update(origin, &index, 8, 64, Modifiers::none());
        assert!(drag.draft.is_none());
        let end = Target {
            pos: point(200.0, 197.5),
            raw_tick: 600.0,
            ..origin
        };
        drag.update(end, &index, 8, 64, Modifiers::none());
        let hold = drag.draft.as_ref().unwrap().notes[0].note;
        assert_eq!(hold, Note::hold(hold.id, 2, 480, 120));
        drag.update(origin, &index, 8, 64, Modifiers::none());
        assert!(drag.draft.is_none());
    }

    #[test]
    fn hit_testing_uses_the_painted_cap_and_the_lane_insets_at_fractional_coordinates() {
        let chart = ChartData {
            bpm_events: vec![BpmEvent {
                tick: 0,
                bpm: 137.73,
            }],
            notes: vec![Note::hold(1, 1, 1423, 1703)],
            ..ChartData::default()
        };
        let index = NoteIndex::new(&chart);
        let g = geometry(
            Bounds::new(point(px(7.0), px(44.0)), size(px(691.0), px(560.0))),
            8,
            0.3842,
            333.3,
        );
        let (left, width) = g.note_x(1);
        let x = left + 0.5 * width;
        let pick = |x, y| {
            hit_test(
                &index,
                g,
                Target {
                    pos: point(x, y),
                    lane: 1,
                    raw_tick: 0.0,
                },
            )
        };
        let head = g.y_at(index.tempo.tick_to_sec(1423));
        let tail = g.y_at(index.tempo.tick_to_sec(3126));
        assert!(matches!(
            pick(x, head + 6.0),
            Some(Hit {
                part: Part::Head,
                ..
            })
        ));
        assert!(matches!(
            pick(x, tail - 6.0),
            Some(Hit {
                part: Part::Tail,
                ..
            })
        ));
        assert!(pick(x, head + 6.1).is_none());
        assert!(pick(left - 0.5, head).is_none());
        assert!(matches!(
            pick(x, (head + tail) * 0.5),
            Some(Hit {
                part: Part::Body,
                ..
            })
        ));
        assert_eq!(g.lane_at(point(g.lane_edge(1), head)), Some(1));
        assert_eq!(g.lane_at(point(g.lane_edge(8), head)), None);
        assert_eq!(g.lane_at(point(x, g.header - 0.1)), None);
    }

    #[gpui::test]
    fn marquee_intersects_hold_bodies_and_shift_preserves_the_previous_selection(
        cx: &mut gpui::TestAppContext,
    ) {
        use crate::audio::Engine;
        use gpui::Modifiers;

        let (mut project, audio) = Editor::demo_song().unwrap();
        project.chart.notes = vec![
            Note::hold(11, 2, 240, 3840),
            Note::tap(12, 3, 1440),
            Note::tap(13, 7, 1440),
            Note::tap(14, 0, 1440),
        ];
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (view, cx) = cx
            .add_window_view(|window, cx| Editor::with_engine(project, audio, engine, window, cx));
        cx.simulate_resize(size(px(1200.0), px(700.0)));
        cx.run_until_parked();
        let [start, end, outside] = view.read_with(cx, |v, _| {
            let g = v.track_geometry();
            [(1, 960), (4, 1920), (7, 1440)].map(|(lane, tick)| {
                let x = (g.lane_edge(lane) + g.lane_edge(lane + 1)) * 0.5;
                let y = g.y_at(v.index.tempo.tick_to_sec(tick));
                v.track_bounds.get().origin + point(px(x), px(y))
            })
        });
        cx.simulate_click(outside, Modifiers::none());
        for (from, to, modifiers, expected) in [
            (start, end, Modifiers::shift(), HashSet::from([11, 12, 13])),
            (end, start, Modifiers::none(), HashSet::from([11, 12])),
        ] {
            cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
            cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
            assert!(view.read_with(cx, |v, _| {
                v.track_overlay(v.track_geometry()).marquee.is_some()
            }));
            cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
            assert_eq!(view.read_with(cx, |v, _| v.selected.clone()), expected);
        }
    }
}
