use super::{
    app_view::{Command, Editor},
    register_keys,
};
use crate::audio::Engine;
use crate::model::BpmEvent;
use gpui::{Modifiers, MouseButton, TestAppContext, point, px, size};

#[gpui::test]
fn loop_markers_snap_and_toggle_without_editing_the_chart(cx: &mut TestAppContext) {
    let (project, audio) = Editor::demo_song().unwrap();
    let engine = Engine::without_device(audio.clone(), &project.chart);
    let (view, cx) = cx.add_window_view(|w, cx| Editor::with_engine(project, audio, engine, w, cx));
    cx.simulate_resize(size(px(1320.), px(720.)));
    let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
        let r = cx.debug_bounds(id).unwrap();
        cx.simulate_click(r.center(), Modifiers::none());
    };
    view.read_with(cx, |e, _| e.engine.seek(1.02));
    click(cx, "loop-a");
    click(cx, "loop-b");
    assert!(view.read_with(cx, |e, _| !e.loop_enabled
        && e.message.as_ref().unwrap().contains("之后")));
    view.read_with(cx, |e, _| e.engine.seek(2.02));
    click(cx, "loop-b");
    assert!(view.read_with(cx, |e, _| e.loop_enabled
        && e.loop_points == [Some(1.), Some(2.)]));
    click(cx, "loop-toggle");
    assert!(view.read_with(cx, |e, _| !e.loop_enabled && !e.files.dirty));
}

#[gpui::test]
fn stepping_across_a_tempo_event_uses_tick_distance(cx: &mut TestAppContext) {
    cx.update(register_keys);
    let (mut project, audio) = Editor::demo_song().unwrap();
    project.chart.settings.offset_ms = 125.0;
    project.chart.bpm_events.push(BpmEvent {
        tick: 1920,
        bpm: 60.0,
    });
    let engine = Engine::without_device(audio.clone(), &project.chart);
    engine.seek(project.chart.tick_to_sec(1680));
    let (view, cx) = cx.add_window_view(|w, c| Editor::with_engine(project, audio, engine, w, c));
    cx.simulate_keystrokes("up");
    assert!(view.read_with(
        cx,
        |v, _| (v.engine.time() - v.chart.tick_to_sec(2160)).abs() < 1e-9
    ));
    cx.simulate_keystrokes("down");
    assert!(view.read_with(
        cx,
        |v, _| (v.engine.time() - v.chart.tick_to_sec(1680)).abs() < 1e-9
    ));
}

#[gpui::test]
fn smaller_key_layout_requires_confirmation_and_can_be_undone(cx: &mut TestAppContext) {
    cx.update(register_keys);
    let (project, audio) = Editor::demo_song().unwrap();
    let initial = project.chart.clone();
    let engine = Engine::without_device(audio.clone(), &project.chart);
    let (view, cx) = cx.add_window_view(|w, c| Editor::with_engine(project, audio, engine, w, c));
    cx.dispatch_action(Command::Keys);
    cx.simulate_prompt_answer("取消");
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| *v.chart == initial));
    cx.dispatch_action(Command::Keys);
    cx.simulate_prompt_answer("移除并切换");
    cx.run_until_parked();
    assert!(view.read_with(cx, |v, _| v.chart.settings.key_count == 6
        && v.chart.notes.iter().all(|n| n.lane < 6)));
    cx.simulate_keystrokes("cmd-z");
    assert!(view.read_with(cx, |v, _| *v.chart == initial));
}

#[gpui::test]
fn one_frame_track_draws_and_seeks_at_both_zoom_limits(cx: &mut TestAppContext) {
    use crate::{
        audio::{decode, synth::practice_wav},
        model::ChartData,
        project::Project,
    };
    use gpui::{ScrollDelta, ScrollWheelEvent};
    let mut bytes = practice_wav();
    bytes.truncate(46);
    bytes[4..8].copy_from_slice(&38_u32.to_le_bytes());
    bytes[40..44].copy_from_slice(&2_u32.to_le_bytes());
    let project = Project {
        chart: ChartData::default(),
        audio: bytes,
    };
    let audio = decode(&project.audio, "wav").unwrap();
    assert_eq!(audio.pcm.len(), 2);
    let duration = audio.duration_sec;
    let engine = Engine::without_device(audio.clone(), &project.chart);
    let (view, cx) = cx.add_window_view(|w, c| Editor::with_engine(project, audio, engine, w, c));
    let (tracks, slider) = view.read_with(cx, |v, _| (v.track_bounds.get(), v.seek_bounds.get()));
    cx.simulate_click(slider.center(), Modifiers::none());
    for (dy, wanted) in [(100_000.0, 1200.0), (-100_000.0, 80.0)] {
        cx.simulate_event(ScrollWheelEvent {
            position: tracks.center(),
            delta: ScrollDelta::Pixels(point(px(0.0), px(dy))),
            modifiers: Modifiers::control(),
            ..Default::default()
        });
        view.read_with(cx, |v, _| {
            assert_eq!(v.pps, wanted);
            assert_eq!(v.index.taps + v.index.holds, 0);
            assert!((v.engine.time() - duration * 0.5).abs() < 1e-10);
        });
    }
}

#[gpui::test]
fn workspace_reserves_fixed_bars_and_seeks_from_the_full_song_slider(cx: &mut TestAppContext) {
    let (project, audio) = Editor::demo_song().unwrap();
    let engine = Engine::without_device(audio.clone(), &project.chart);
    let (view, cx) =
        cx.add_window_view(|window, cx| Editor::with_engine(project, audio, engine, window, cx));
    cx.simulate_resize(size(px(1200.0), px(700.0)));
    cx.run_until_parked();
    let (tracks, slider) = view.read_with(cx, |v, _| (v.track_bounds.get(), v.seek_bounds.get()));
    assert_eq!(tracks.top(), px(44.0));
    assert_eq!(tracks.size.height, px(620.0));
    assert!((f32::from(tracks.size.width) - 597.5).abs() <= 1.0);
    assert!(slider.size.width > px(100.0));
    cx.simulate_click(slider.center(), Modifiers::default());
    let now = view.read_with(cx, |v, _| v.engine.time());
    assert!((now - 8.0).abs() < 0.03);
    let divider = point(tracks.right() + px(2.5), tracks.center().y);
    cx.simulate_mouse_down(divider, MouseButton::Left, Modifiers::default());
    let new_pos = divider + point(px(100.0), px(0.0));
    cx.simulate_mouse_move(new_pos, MouseButton::Left, Modifiers::default());
    cx.simulate_mouse_up(new_pos, MouseButton::Left, Modifiers::default());
    assert!(
        view.read_with(cx, |v, _| v.track_bounds.get().size.width) > tracks.size.width + px(90.0)
    );
}
