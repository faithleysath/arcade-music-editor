use super::{app_view::Editor, interaction::Tool, track_canvas::geometry};
use crate::{
    audio::Engine,
    model::{ChartData, Note},
    ui::register_keys,
};
use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, ScrollDelta, ScrollWheelEvent, TestAppContext,
    VisualTestContext, point, px, size,
};
use std::collections::HashSet;

struct Workspace<'a> {
    view: Entity<Editor>,
    cx: &'a mut VisualTestContext,
}

impl<'a> Workspace<'a> {
    fn open(cx: &'a mut TestAppContext) -> Self {
        cx.update(register_keys);
        let (mut project, audio) = Editor::demo_song().unwrap();
        project.chart = ChartData::default();
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (view, cx) = cx
            .add_window_view(|window, cx| Editor::with_engine(project, audio, engine, window, cx));
        cx.simulate_resize(size(px(1200.0), px(700.0)));
        cx.run_until_parked();
        Self { view, cx }
    }

    fn at(&self, lane: u8, tick: i64) -> Point<Pixels> {
        self.view.read_with(self.cx, |v, _| {
            let bounds = v.track_bounds.get();
            let g = geometry(bounds, v.chart.settings.key_count, v.engine.time(), v.pps);
            let x = (g.lane_edge(lane) + g.lane_edge(lane + 1)) / 2.0;
            let y = g.y_at(v.index.tempo.tick_to_sec(tick));
            let position = bounds.origin + point(px(x), px(y));
            assert!(
                bounds.contains(&position) && y >= g.header,
                "lane {lane}, tick {tick} is outside the track body"
            );
            position
        })
    }

    fn click(&mut self, lane: u8, tick: i64) {
        self.cx
            .simulate_click(self.at(lane, tick), Modifiers::none());
    }

    fn drag(&mut self, from: Point<Pixels>, to: Point<Pixels>) {
        let button = MouseButton::Left;
        let modifiers = Modifiers::none();
        self.cx.simulate_mouse_move(from, None, modifiers);
        self.cx.simulate_mouse_down(from, button, modifiers);
        self.cx
            .simulate_mouse_move(from + (to - from) * 0.5, button, modifiers);
        self.cx.simulate_mouse_move(to, button, modifiers);
        self.cx.simulate_mouse_up(to, button, modifiers);
    }

    fn ghost(&self) -> Note {
        self.view.read_with(self.cx, |v, _| {
            let g = geometry(
                v.track_bounds.get(),
                v.chart.settings.key_count,
                v.engine.time(),
                v.pps,
            );
            let overlay = v.track_overlay(g);
            assert!(!overlay.invalid);
            assert_eq!(overlay.ghosts.len(), 1);
            overlay.ghosts[0].note
        })
    }

    fn notes(&self) -> Vec<Note> {
        self.view.read_with(self.cx, |v, _| {
            let mut notes = v.chart.notes.clone();
            notes.sort_unstable_by_key(|n| (n.lane, n.start_tick));
            notes
        })
    }

    fn selected(&self) -> HashSet<u64> {
        self.view.read_with(self.cx, |v, _| v.selected.clone())
    }
}

#[gpui::test]
fn tap_click_and_hold_release_snap_to_the_grid_from_an_empty_chart(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    assert_eq!(ui.view.read_with(ui.cx, |v, _| v.tool), Tool::Select);
    ui.click(7, 860);
    assert!(ui.notes().is_empty());

    ui.cx.simulate_keystrokes("2");
    ui.cx
        .simulate_mouse_move(ui.at(7, 860), None, Modifiers::none());
    let ghost = ui.ghost();
    assert_eq!(ghost, Note::tap(ghost.id, 7, 960));
    assert!(ui.notes().is_empty());
    ui.click(7, 860);
    let [tap]: [Note; 1] = ui.notes().try_into().unwrap();
    assert_eq!(tap, Note::tap(tap.id, 7, 960));

    ui.cx.simulate_keystrokes("3");
    let head = ui.at(0, 565);
    let tail = ui.at(0, 1810);
    ui.cx
        .simulate_mouse_down(head, MouseButton::Left, Modifiers::none());
    ui.cx
        .simulate_mouse_move(tail, MouseButton::Left, Modifiers::none());
    let ghost = ui.ghost();
    assert_eq!(ghost, Note::hold(ghost.id, 0, 480, 1440));
    assert_eq!(ui.notes(), [tap], "the hold is a preview until release");
    ui.cx
        .simulate_mouse_up(tail, MouseButton::Left, Modifiers::none());
    let [hold, previous_tap]: [Note; 2] = ui.notes().try_into().unwrap();
    assert_eq!(hold, Note::hold(hold.id, 0, 480, 1440));
    assert_eq!(previous_tap, tap);
}

#[gpui::test]
fn same_lane_overlaps_including_hold_endpoints_do_not_create_history(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(2, 960), ui.at(2, 2400));
    ui.cx.simulate_keystrokes("2");
    ui.click(2, 3840);
    ui.click(3, 960);
    let [hold, tap, chord]: [Note; 3] = ui.notes().try_into().unwrap();
    assert_eq!(hold, Note::hold(hold.id, 2, 960, 1440));
    assert_eq!(tap, Note::tap(tap.id, 2, 3840));
    assert_eq!(chord, Note::tap(chord.id, 3, 960));

    for tick in [960, 1440, 2400, 3840] {
        ui.click(2, tick);
        assert_eq!(ui.notes(), [hold, tap, chord], "overlapping tap at {tick}");
    }
    ui.cx.simulate_keystrokes("3");
    for (head, tail) in [(480, 960), (2400, 2880), (3360, 4320)] {
        ui.drag(ui.at(2, head), ui.at(2, tail));
        assert_eq!(
            ui.notes(),
            [hold, tap, chord],
            "overlapping hold {head}..={tail}"
        );
    }
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), [hold, tap]);
    ui.cx.simulate_keystrokes("secondary-shift-z");
    assert_eq!(ui.notes(), [hold, tap, chord]);
}

#[gpui::test]
fn shift_selection_deletes_as_one_edit_and_supports_both_redo_shortcuts(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    ui.click(0, 960);
    ui.click(7, 2400);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(3, 960), ui.at(3, 2400));
    let [tap, hold, other]: [Note; 3] = ui.notes().try_into().unwrap();

    ui.cx.simulate_keystrokes("1");
    ui.click(0, 960);
    assert_eq!(ui.selected(), HashSet::from([tap.id]));
    ui.cx.simulate_click(ui.at(3, 1440), Modifiers::shift());
    assert_eq!(ui.selected(), HashSet::from([tap.id, hold.id]));
    ui.cx.simulate_keystrokes("delete");
    assert_eq!(ui.notes(), [other]);
    for redo in ["secondary-shift-z", "secondary-y"] {
        ui.cx.simulate_keystrokes("secondary-z");
        assert_eq!(ui.notes(), [tap, hold, other]);
        ui.cx.simulate_keystrokes(redo);
        assert_eq!(ui.notes(), [other]);
    }
    ui.click(7, 2400);
    ui.cx.simulate_keystrokes("backspace");
    assert!(ui.notes().is_empty());
}

#[gpui::test]
fn pasted_chords_and_holds_keep_ticks_and_undo_as_one_edit(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(0, 960), ui.at(0, 1920));
    ui.cx.simulate_keystrokes("2");
    ui.click(2, 960);
    ui.click(3, 2400);
    let original = ui.notes();
    ui.cx.simulate_keystrokes("1");
    ui.click(0, 1440);
    for (lane, tick) in [(2, 960), (3, 2400)] {
        ui.cx.simulate_click(ui.at(lane, tick), Modifiers::shift());
    }
    ui.cx.simulate_keystrokes("secondary-c");
    ui.view
        .read_with(ui.cx, |v, _| v.engine.seek(v.chart.tick_to_sec(7900)));
    ui.cx.simulate_keystrokes("secondary-v");
    let pasted = ui.selected();
    let new: Vec<_> = ui
        .notes()
        .into_iter()
        .filter(|n| pasted.contains(&n.id))
        .collect();
    assert_eq!(new.len(), 3);
    for (n, prev) in new.iter().zip(&original) {
        assert_eq!(
            (n.start_tick, n.lane, n.duration_ticks),
            (7680 + prev.start_tick - 960, prev.lane, prev.duration_ticks)
        );
        assert_ne!(n.id, prev.id);
    }
    ui.cx.simulate_keystrokes("secondary-v");
    assert_eq!(ui.notes().len(), 6);
    assert!(
        ui.view
            .read_with(ui.cx, |v, _| v.message.as_ref().unwrap().contains("重叠"))
    );
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), original);
    ui.view
        .read_with(ui.cx, |v, _| v.engine.seek(v.audio.duration_sec));
    ui.cx.simulate_keystrokes("secondary-v");
    assert_eq!(ui.notes(), original);
    assert!(
        ui.view
            .read_with(ui.cx, |v, _| v.message.as_ref().unwrap().contains("曲尾"))
    );
}

#[gpui::test]
fn eraser_and_right_click_delete_only_the_hit_note(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    ui.click(0, 1440);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(1, 960), ui.at(1, 2400));
    let [tap, hold]: [Note; 2] = ui.notes().try_into().unwrap();
    ui.cx.simulate_keystrokes("4");
    ui.click(1, 1440);
    assert_eq!(ui.notes(), [tap]);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), [tap, hold]);

    let pos = ui.at(0, 1440);
    for tool in ["1", "2", "3", "4"] {
        ui.cx.simulate_keystrokes(tool);
        ui.cx
            .simulate_mouse_down(pos, MouseButton::Right, Modifiers::none());
        ui.cx
            .simulate_mouse_up(pos, MouseButton::Right, Modifiers::none());
        assert_eq!(ui.notes(), [hold], "right-click in tool {tool}");
        ui.cx.simulate_keystrokes("secondary-z");
        assert_eq!(ui.notes(), [tap, hold]);
    }
}

#[gpui::test]
fn selected_tap_and_hold_move_together_and_a_collision_rejects_the_entire_move(
    cx: &mut TestAppContext,
) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    ui.click(0, 960);
    ui.click(3, 2880);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(1, 1440), ui.at(1, 2880));
    let [tap, hold, blocker]: [Note; 3] = ui.notes().try_into().unwrap();
    ui.cx.simulate_keystrokes("1");
    ui.click(0, 960);
    ui.cx.simulate_click(ui.at(1, 1920), Modifiers::shift());

    // The tap can occupy the hold's old head because both notes are moving.
    ui.drag(ui.at(1, 1920), ui.at(2, 2475));
    let moved = [
        Note::tap(tap.id, 1, 1440),
        Note::hold(hold.id, 2, 1920, 1440),
        blocker,
    ];
    assert_eq!(ui.notes(), moved);
    assert_eq!(ui.selected(), HashSet::from([tap.id, hold.id]));

    // Only the hold would hit the stationary tap on lane 3.
    ui.drag(ui.at(1, 1440), ui.at(2, 1920));
    assert_eq!(ui.notes(), moved);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), [tap, hold, blocker]);
    ui.cx.simulate_keystrokes("secondary-y");
    assert_eq!(ui.notes(), moved);
}

#[gpui::test]
fn marquee_group_drags_from_a_hold_cap_and_option_duplicates_without_touching_the_source(
    cx: &mut TestAppContext,
) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(1, 960), ui.at(1, 1920));
    ui.cx.simulate_keystrokes("2");
    ui.click(2, 960);
    let original = ui.notes();
    ui.cx.simulate_keystrokes("v");
    ui.drag(ui.at(0, 480), ui.at(3, 2400));
    assert_eq!(ui.selected().len(), 2);
    ui.drag(ui.at(1, 1920), ui.at(2, 2400));
    let moved = ui.notes();
    assert_eq!(
        moved,
        [
            Note::hold(original[0].id, 2, 1440, 960),
            Note::tap(original[1].id, 3, 1440)
        ]
    );
    let alt = Modifiers::alt();
    let from = ui.at(2, 1440);
    let to = ui.at(4, 2400);
    ui.cx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    ui.cx
        .simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    ui.cx.simulate_event(gpui::ModifiersChangedEvent {
        modifiers: alt,
        ..Default::default()
    });
    assert_eq!(ui.notes(), moved);
    assert_eq!(
        ui.view.read_with(ui.cx, |v, _| v.track_cursor()),
        gpui::CursorStyle::DragCopy
    );
    ui.cx.simulate_mouse_up(to, MouseButton::Left, alt);
    let notes = ui.notes();
    assert_eq!(notes.len(), 4);
    assert_eq!(&notes[..2], &moved);
    assert_eq!(notes[2], Note::hold(notes[2].id, 4, 2400, 960));
    assert_eq!(notes[3], Note::tap(notes[3].id, 5, 2400));
    assert_eq!(ui.selected(), HashSet::from([notes[2].id, notes[3].id]));
    // One colliding member blocks the entire duplication. The next undo removes
    // the successful copy, not a partial edit or a clipboard operation.
    ui.cx
        .simulate_mouse_down(ui.at(4, 2400), MouseButton::Left, alt);
    ui.cx.simulate_mouse_move(from, MouseButton::Left, alt);
    assert_eq!(
        ui.view.read_with(ui.cx, |v, _| v.track_cursor()),
        gpui::CursorStyle::OperationNotAllowed
    );
    ui.cx.simulate_mouse_up(from, MouseButton::Left, alt);
    assert_eq!(ui.notes(), notes);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), moved);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), original);
}

#[gpui::test]
fn shift_locks_the_first_axis_and_escape_cancels_a_drag(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    ui.click(2, 960);
    let tap = ui.notes()[0];
    ui.cx.simulate_keystrokes("v");
    ui.click(2, 960);
    let from = ui.at(2, 960);
    let first = ui.at(3, 960);
    let far = ui.at(3, 3840);
    let shift = Modifiers::shift();
    ui.cx.simulate_mouse_down(from, MouseButton::Left, shift);
    ui.cx.simulate_mouse_move(first, MouseButton::Left, shift);
    ui.cx.simulate_mouse_move(far, MouseButton::Left, shift);
    ui.cx.simulate_mouse_up(far, MouseButton::Left, shift);
    assert_eq!(ui.notes(), [Note::tap(tap.id, 3, 960)]);
    let moved = ui.notes();
    ui.cx
        .simulate_mouse_down(ui.at(3, 960), MouseButton::Left, Modifiers::alt());
    ui.cx
        .simulate_mouse_move(ui.at(3, 2400), MouseButton::Left, Modifiers::alt());
    ui.cx.simulate_keystrokes("escape");
    ui.cx
        .simulate_mouse_up(ui.at(3, 2400), MouseButton::Left, Modifiers::alt());
    assert_eq!(ui.notes(), moved);
    assert_eq!(ui.selected(), HashSet::from([tap.id]));
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), [tap]);
}

#[gpui::test]
fn forward_selection_cut_ruler_paste_and_nudge_form_one_editing_workflow(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    for (lane, tick) in [(0, 480), (1, 1440), (3, 1440), (1, 2880)] {
        ui.click(lane, tick);
    }
    let original = ui.notes();
    ui.cx.simulate_keystrokes("a");
    ui.cx.simulate_click(ui.at(1, 1440), Modifiers::shift());
    assert_eq!(
        ui.selected(),
        HashSet::from([original[1].id, original[2].id])
    );
    ui.cx.simulate_keystrokes("a");
    ui.click(1, 1440);
    assert_eq!(ui.selected().len(), 3);
    ui.cx.simulate_keystrokes("secondary-x");
    assert_eq!(ui.notes(), [original[0]]);
    let g = ui.view.read_with(ui.cx, |v, _| v.track_bounds.get());
    let ruler = point(g.left() + px(8.), ui.at(0, 3830).y);
    ui.cx.simulate_click(ruler, Modifiers::none());
    assert_eq!(ui.view.read_with(ui.cx, |v, _| v.playhead_tick()), 3840);
    ui.cx.simulate_keystrokes("secondary-v");
    let pasted = ui.notes();
    assert_eq!(pasted.len(), 4);
    assert_eq!(pasted[1].start_tick, 3840);
    assert_eq!(pasted[2].start_tick, 5280);
    assert_eq!(pasted[3].start_tick, 3840);
    ui.cx.simulate_keystrokes("alt-up alt-right");
    let nudged = ui.notes();
    for (p, n) in pasted[1..].iter().zip(&nudged[1..]) {
        assert_eq!(n.start_tick, p.start_tick + 480);
        assert_eq!(n.lane, p.lane + 1);
    }
    ui.cx.simulate_keystrokes("alt-left alt-down");
    assert_eq!(ui.notes(), pasted);
    ui.cx.simulate_keystrokes("secondary-a");
    assert_eq!(ui.selected().len(), 4);
    ui.cx.simulate_keystrokes("alt-left");
    assert_eq!(ui.notes(), pasted); // lane 0 would go out of bounds
}

#[gpui::test]
fn dragging_near_each_hold_cap_resizes_only_that_endpoint(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(3, 1440), ui.at(3, 2880));
    ui.cx.simulate_keystrokes("2");
    ui.click(3, 4320);
    let [hold, blocker]: [Note; 2] = ui.notes().try_into().unwrap();
    ui.cx.simulate_keystrokes("1");
    let inset = point(px(0.0), px(5.0));
    ui.drag(ui.at(3, 1440) - inset, ui.at(3, 1020));
    let head_resized = Note::hold(hold.id, 3, 960, 1920);
    assert_eq!(ui.notes(), [head_resized, blocker]);

    ui.drag(ui.at(3, 2880) + inset, ui.at(3, 3780));
    let both_resized = Note::hold(hold.id, 3, 960, 2880);
    assert_eq!(ui.notes(), [both_resized, blocker]);
    ui.drag(ui.at(3, 3840), ui.at(3, 4320));
    assert_eq!(ui.notes(), [both_resized, blocker]);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), [head_resized, blocker]);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), [hold, blocker]);
}

#[gpui::test]
fn wheel_scrubs_in_both_directions_and_modified_wheel_zooms_at_the_judge_line(
    cx: &mut TestAppContext,
) {
    let ui = Workspace::open(cx);
    let position = ui.at(0, 1920);
    let viewport = |cx: &VisualTestContext| ui.view.read_with(cx, |v, _| (v.engine.time(), v.pps));
    let (start, scale) = viewport(ui.cx);
    let wheel = |cx: &mut VisualTestContext, delta, modifiers| {
        cx.simulate_event(ScrollWheelEvent {
            position,
            delta,
            modifiers,
            ..Default::default()
        });
    };
    wheel(
        ui.cx,
        ScrollDelta::Lines(point(0.0, 2.0)),
        Modifiers::none(),
    );
    let (future, same_scale) = viewport(ui.cx);
    assert!(future > start);
    assert_eq!(same_scale, scale);
    wheel(
        ui.cx,
        ScrollDelta::Pixels(point(px(0.0), px(-12.0))),
        Modifiers::none(),
    );
    let (now, same_scale) = viewport(ui.cx);
    assert!(now < future);
    assert_eq!(same_scale, scale);

    let zoom = Modifiers::secondary_key();
    wheel(ui.cx, ScrollDelta::Pixels(point(px(0.0), px(48.0))), zoom);
    let (same_time, larger) = viewport(ui.cx);
    assert_eq!(same_time, now);
    assert!(larger > scale && larger <= 1200.0);
    wheel(ui.cx, ScrollDelta::Lines(point(0.0, -1.0)), zoom);
    let (same_time, smaller) = viewport(ui.cx);
    assert_eq!(same_time, now);
    assert!(smaller < larger && smaller >= 80.0);
}

#[gpui::test]
fn arrow_keys_advance_by_the_current_bracket_selected_snap(cx: &mut TestAppContext) {
    let ui = Workspace::open(cx);
    let state = |cx: &VisualTestContext| ui.view.read_with(cx, |v, _| (v.snap, v.engine.time()));
    ui.cx.simulate_keystrokes("up");
    assert_eq!(state(ui.cx), (16, 0.125));
    ui.cx.simulate_keystrokes("down");
    assert_eq!(state(ui.cx), (16, 0.0));
    ui.cx.simulate_keystrokes("] up");
    let (divisor, time) = state(ui.cx);
    assert_eq!(divisor, 24);
    assert!((time - 1.0 / 12.0).abs() < 1e-6);
    ui.cx.simulate_keystrokes("down [");
    assert_eq!(state(ui.cx), (16, 0.0));
}

#[gpui::test]
fn right_drag_and_eraser_drag_sweep_multiple_notes_in_one_undo_step(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    ui.click(0, 960);
    ui.click(1, 1440);
    ui.click(2, 1920);
    ui.cx.simulate_keystrokes("3");
    ui.drag(ui.at(3, 960), ui.at(3, 2400));
    let all = ui.notes();
    assert_eq!(all.len(), 4);

    // Stay in Tap tool: right-drag starting on empty space across 3 notes, releasing outside tracks
    // above the header without crossing the untouched lane-3 hold.
    ui.cx.simulate_keystrokes("2");
    let start = ui.at(0, 480);
    let mid = ui.at(1, 1440);
    let end = ui.at(2, 1920);
    let release = ui.view.read_with(ui.cx, |v, _| {
        point(end.x, v.track_bounds.get().top() - px(12.0))
    });
    ui.cx
        .simulate_mouse_down(start, MouseButton::Right, Modifiers::none());
    ui.cx
        .simulate_mouse_move(ui.at(0, 960), MouseButton::Right, Modifiers::none());
    ui.cx
        .simulate_mouse_move(mid, MouseButton::Right, Modifiers::none());
    ui.cx
        .simulate_mouse_move(end, MouseButton::Right, Modifiers::none());
    // Live preview hides swept notes before release.
    let erased_live = ui.view.read_with(ui.cx, |v, _| {
        let g = geometry(
            v.track_bounds.get(),
            v.chart.settings.key_count,
            v.engine.time(),
            v.pps,
        );
        (
            v.track_overlay(g).erased.len(),
            v.preview_overlay(g).erased.len(),
        )
    });
    assert_eq!(erased_live, (3, 3));
    ui.cx
        .simulate_mouse_up(release, MouseButton::Right, Modifiers::none());
    assert_eq!(ui.notes(), [all[3]]);

    // Entire right-drag stroke undoes in one step.
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), all);

    // Pressing Escape during a right-drag cancels without touching the chart or undo stack.
    ui.cx
        .simulate_mouse_down(ui.at(0, 960), MouseButton::Right, Modifiers::none());
    ui.cx
        .simulate_mouse_move(ui.at(3, 1440), MouseButton::Right, Modifiers::none());
    ui.cx.simulate_keystrokes("escape");
    ui.cx
        .simulate_mouse_up(ui.at(3, 1440), MouseButton::Right, Modifiers::none());
    assert_eq!(ui.notes(), all);

    // Eraser tool highlights hovered note and supports left-drag multi-erase in one undo step.
    ui.cx.simulate_keystrokes("4");
    ui.cx
        .simulate_mouse_move(ui.at(3, 1440), None, Modifiers::none());
    let hover = ui.view.read_with(ui.cx, |v, _| {
        let g = geometry(
            v.track_bounds.get(),
            v.chart.settings.key_count,
            v.engine.time(),
            v.pps,
        );
        v.track_overlay(g).erase_hover
    });
    assert_eq!(hover, Some(all[3].id));
    // Single straight left-drag jump from (lane 1, 1440) to (lane 3, 2400) sweeps right through
    // the narrow Tap at (lane 2, 1920) and the Hold on lane 3 in one undo step.
    let from = ui.at(1, 1440);
    let to = ui.at(3, 2400);
    ui.cx
        .simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    ui.cx
        .simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    ui.cx
        .simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    assert_eq!(ui.notes(), [all[0]]);
    ui.cx.simulate_keystrokes("secondary-z");
    assert_eq!(ui.notes(), all);
}

#[gpui::test]
fn cursor_note_projects_into_preview_overlay_for_tap_and_hold(cx: &mut TestAppContext) {
    let mut ui = Workspace::open(cx);
    ui.cx.simulate_keystrokes("2");
    ui.click(0, 960);

    let preview = |cx: &VisualTestContext| {
        ui.view.read_with(cx, |v, _| {
            let g = geometry(
                v.track_bounds.get(),
                v.chart.settings.key_count,
                v.engine.time(),
                v.pps,
            );
            let o = v.preview_overlay(g);
            (o.ghosts, o.invalid)
        })
    };

    // Hovering a chord partner on another lane produces a valid Yellow Tap ghost.
    ui.cx
        .simulate_mouse_move(ui.at(4, 960), None, Modifiers::none());
    let (ghosts, invalid) = preview(ui.cx);
    assert!(!invalid);
    assert_eq!(ghosts.len(), 1);
    assert_eq!(ghosts[0].note.lane, 4);
    assert_eq!(ghosts[0].note.start_tick, 960);
    assert_eq!(ghosts[0].color, crate::model::NoteColor::Yellow);

    // Hovering on top of the existing Tap produces an invalid ghost.
    ui.cx
        .simulate_mouse_move(ui.at(0, 960), None, Modifiers::none());
    let (ghosts, invalid) = preview(ui.cx);
    assert!(invalid);
    assert_eq!(ghosts.len(), 1);

    // Switching to Hold tool projects a 1-snap Hold, and dragging updates its live duration.
    ui.cx.simulate_keystrokes("3");
    let head = ui.at(2, 960);
    let tail = ui.at(2, 2400);
    ui.cx.simulate_mouse_move(head, None, Modifiers::none());
    let (ghosts, invalid) = preview(ui.cx);
    assert!(!invalid);
    assert_eq!(ghosts[0].note, Note::hold(ghosts[0].note.id, 2, 960, 480));

    ui.cx
        .simulate_mouse_down(head, MouseButton::Left, Modifiers::none());
    ui.cx
        .simulate_mouse_move(tail, MouseButton::Left, Modifiers::none());
    let (ghosts, invalid) = preview(ui.cx);
    assert!(!invalid);
    assert_eq!(ghosts[0].note, Note::hold(ghosts[0].note.id, 2, 960, 1440));
    ui.cx
        .simulate_mouse_up(tail, MouseButton::Left, Modifiers::none());

    // Leaving the track canvas clears the preview ghost.
    let outside = ui
        .view
        .read_with(ui.cx, |v, _| v.track_bounds.get().right() + px(24.0));
    ui.cx
        .simulate_mouse_move(point(outside, head.y), None, Modifiers::none());
    assert!(preview(ui.cx).0.is_empty());
}
