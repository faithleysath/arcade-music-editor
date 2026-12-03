use super::{
    app_view::{Command as EditorCommand, Editor},
    files::{import_audio, load_project},
    register_keys,
    track_canvas::geometry,
};
use crate::{
    audio::{Engine, decode, synth::practice_wav},
    model::{NoteColor, NoteKind},
};
use gpui::{Modifiers, MouseButton, TestAppContext, point, px};
use std::{env, fs, path::Path, process::Command};

/// Launch the save and reopen halves in separate test processes. Neither half can
/// satisfy the assertions with the previous editor's in-memory chart or PCM.
#[gpui::test]
fn imported_chart_survives_an_editor_restart(cx: &mut TestAppContext) {
    const STEP: &str = "ARCADE_TEST_WORKFLOW_STEP";
    const ROOT: &str = "ARCADE_TEST_WORKFLOW_DIR";
    let Some(step) = env::var_os(STEP) else {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("练习曲.wav"), practice_wav()).unwrap();
        for stage in ["save", "reopen"] {
            let child = Command::new(env::current_exe().unwrap())
                .args([
                    "--exact",
                    "ui::workflow_tests::imported_chart_survives_an_editor_restart",
                    "--nocapture",
                ])
                .env(STEP, stage)
                .env(ROOT, dir.path())
                .output()
                .unwrap();
            assert!(
                child.status.success()
                    && String::from_utf8_lossy(&child.stdout).contains("1 passed"),
                "{stage} failed
{}
{}",
                String::from_utf8_lossy(&child.stdout),
                String::from_utf8_lossy(&child.stderr)
            );
        }
        return;
    };
    let dir = env::var_os(ROOT).unwrap();
    let dir = Path::new(&dir);
    let wav = dir.join("练习曲.wav");
    let path = dir.join("练习曲.arcproj");
    cx.update(register_keys);
    if step == "save" {
        let (project, audio) = import_audio(&wav).unwrap();
        assert!(project.chart.notes.is_empty());
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (view, cx) = cx.add_window_view(|w, c| {
            let mut v = Editor::with_engine(project, audio, engine, w, c);
            v.mark_open_path(path.clone());
            v
        });
        let at = |lane: u8, tick| {
            view.read_with(cx, |v, _| {
                let bounds = v.track_bounds.get();
                let g = geometry(bounds, v.chart.settings.key_count, v.engine.time(), v.pps);
                bounds.origin
                    + point(
                        px((g.lane_edge(lane) + g.lane_edge(lane + 1)) * 0.5),
                        px(g.y_at(v.chart.tick_to_sec(tick))),
                    )
            })
        };
        let head = at(0, 960);
        let tail = at(0, 2880);
        let chord = at(2, 960);
        let single = at(4, 2880);
        cx.simulate_keystrokes("3");
        cx.simulate_mouse_down(head, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_move(tail, MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(tail, MouseButton::Left, Modifiers::none());
        cx.simulate_keystrokes("2");
        cx.simulate_click(chord, Modifiers::none());
        cx.simulate_click(single, Modifiers::none());
        let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            let rect = cx.debug_bounds(id).expect("dialog control is visible");
            cx.simulate_click(rect.center(), Modifiers::none());
        };
        let replace = |cx: &mut gpui::VisualTestContext, text: &str| {
            cx.simulate_keystrokes("secondary-a");
            cx.simulate_input(text);
        };
        cx.dispatch_action(EditorCommand::Metadata);
        cx.simulate_keystrokes("tab tab");
        replace(cx, "重启验收");
        click(cx, "dialog-apply");
        cx.dispatch_action(EditorCommand::Quick);
        cx.simulate_keystrokes("tab");
        replace(cx, "-125");
        click(cx, "dialog-apply");
        cx.dispatch_action(EditorCommand::Timing);
        click(cx, "dialog-add-event");
        cx.simulate_input("1920");
        cx.simulate_keystrokes("tab");
        replace(cx, "90");
        click(cx, "dialog-meter-tab");
        click(cx, "dialog-add-event");
        cx.simulate_input("7680");
        cx.simulate_keystrokes("tab");
        replace(cx, "6");
        cx.simulate_keystrokes("tab");
        replace(cx, "8");
        click(cx, "dialog-apply");
        view.read_with(cx, |v, _| {
            assert!(v.dialog.is_none());
            assert!(v.files.dirty);
            assert_eq!(v.chart.notes.len(), 3);
            assert_eq!(v.chart.metadata.charter, "重启验收");
            assert_eq!(v.chart.settings.offset_ms, -125.0);
            assert_eq!(v.chart.bpm_events[1].bpm, 90.0);
            assert_eq!(v.chart.time_signature_events[1].denominator, 8);
            fs::write(
                dir.join("expected.json"),
                serde_json::to_vec(&*v.chart).unwrap(),
            )
            .unwrap();
        });
        cx.simulate_keystrokes("secondary-s");
        cx.run_until_parked();
        assert!(path.is_file());
        assert!(view.read_with(cx, |v, _| !v.files.dirty && !v.files.busy));
    } else {
        assert_eq!(step, "reopen");
        let (project, audio) = load_project(&path).unwrap();
        assert_eq!(
            project.chart,
            serde_json::from_slice(&fs::read(dir.join("expected.json")).unwrap()).unwrap()
        );
        let original = fs::read(wav).unwrap();
        assert_eq!(project.audio, original);
        assert_eq!(audio.pcm, decode(original, "wav").unwrap().pcm);
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (view, cx) =
            cx.add_window_view(|w, c| Editor::with_engine(project, audio, engine, w, c));
        view.read_with(cx, |v, _| {
            assert_eq!(v.chart.metadata.charter, "重启验收");
            assert_eq!(v.index.holds, 1);
            assert_eq!(v.index.taps, 2);
            assert_eq!(v.chart.bpm_at(1920), 90.0);
            assert_eq!(v.chart.measure_beat(7680), (2, 1));
            for entry in v.index.visible(0.0, 4.0) {
                assert_eq!(
                    entry.color,
                    if entry.note.start_tick == 960 {
                        NoteColor::Yellow
                    } else {
                        NoteColor::Blue
                    }
                );
                if entry.note.kind == NoteKind::Hold {
                    assert_eq!(entry.note.end_tick(), 2880);
                    assert!((entry.start_sec - 0.125).abs() < 1e-9);
                }
            }
        });
    }
}
