use super::{
    app_view::{Command, Editor},
    interaction::Tool,
};
use gpui::{
    AnyElement, App, Bounds, ClickEvent, Div, KeyDownEvent, KeyboardButton, Modifiers, MouseButton,
    MouseDownEvent, ScrollHandle, SharedString, Stateful, Window, canvas, div, fill, point,
    prelude::*, px, rgb, size,
};

const PANEL: u32 = 0x1B1E27;
const DIVIDER: u32 = 0x2D3240;
const TEXT: u32 = 0xE5E9F0;
const MUTED: u32 = 0xA8B3C5;
const ACCENT: u32 = 0x7DD3FC;

fn bar(id: &'static str, height: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .min_w_0()
        .h(px(height))
        .px(px(10.0))
        .overflow_x_scroll()
        .overflow_y_hidden()
        .whitespace_nowrap()
        .bg(rgb(PANEL))
        .border_color(rgb(DIVIDER))
        .text_color(rgb(TEXT))
        .text_size(px(12.0))
        .tab_group()
}

enum BarItem {
    Control(Box<Stateful<Div>>),
    Content(AnyElement),
}

#[derive(IntoElement)]
struct ScrollableBar {
    id: &'static str,
    row: Stateful<Div>,
    items: Vec<BarItem>,
}

impl ScrollableBar {
    fn new(id: &'static str, row: Stateful<Div>) -> Self {
        Self {
            id,
            row,
            items: Vec::new(),
        }
    }

    fn control(mut self, control: Stateful<Div>) -> Self {
        self.items.push(BarItem::Control(Box::new(control)));
        self
    }

    fn controls(mut self, controls: impl IntoIterator<Item = Stateful<Div>>) -> Self {
        self.items.extend(
            controls
                .into_iter()
                .map(|control| BarItem::Control(Box::new(control))),
        );
        self
    }

    fn child(mut self, element: impl IntoElement) -> Self {
        self.items
            .push(BarItem::Content(element.into_any_element()));
        self
    }
}

impl RenderOnce for ScrollableBar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let scroll = window.use_keyed_state(self.id, cx, |_, _| ScrollHandle::new());
        let scroll = scroll.read(cx).clone();
        self.row
            .track_scroll(&scroll)
            .children(self.items.into_iter().enumerate().map(|(index, item)| {
                match item {
                    BarItem::Control(control) => {
                        let scroll = scroll.clone();
                        // Tab moves focus on key down. Its release reaches the newly focused control.
                        control
                            .on_key_up(move |event, window, _| {
                                if event.keystroke.key == "tab" {
                                    scroll.scroll_to_item(index);
                                    window.refresh();
                                }
                            })
                            .into_any_element()
                    }
                    BarItem::Content(element) => element,
                }
            }))
    }
}

fn divider() -> Div {
    div()
        .w(px(1.0))
        .h(px(16.0))
        .mx(px(2.0))
        .flex_none()
        .bg(rgb(DIVIDER))
}

pub(super) fn navigate_controls(event: &KeyDownEvent, window: &mut Window, cx: &mut App) {
    if event.keystroke.key != "tab" {
        return;
    }
    let modifiers = event.keystroke.modifiers;
    if modifiers == Modifiers::none() {
        window.focus_next();
    } else if modifiers == Modifiers::shift() {
        window.focus_prev();
    } else {
        return;
    }
    window.prevent_default();
    cx.stop_propagation();
}

/// Passing no command renders a disabled button in the same space.
pub(super) fn action_button(
    id: &'static str,
    label: impl Into<SharedString>,
    active: bool,
    cmd: impl Into<Option<Command>>,
    cx: &Context<Editor>,
) -> Stateful<Div> {
    let button = div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(26.0))
        .min_w(px(24.0))
        .px(px(4.5))
        .rounded(px(4.0))
        .border_1()
        .border_color(rgb(if active { 0x42738A } else { 0x364052 }))
        .bg(rgb(if active { 0x223D4A } else { 0x242935 }))
        .text_color(rgb(if active { 0xBAE6FD } else { TEXT }))
        .tab_index(0)
        .focus(|style| style.border_color(rgb(ACCENT)))
        .child(label.into());
    let Some(cmd) = cmd.into() else {
        // Keep the focus path if a keyboard action disabled its own button.
        return button
            .tab_stop(false)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
            .opacity(0.5);
    };
    button
        .cursor_pointer()
        .hover(|style| style.bg(rgb(if active { 0x2C4B59 } else { 0x303746 })))
        .active(|style| style.bg(rgb(if active { 0x335866 } else { 0x3B4557 })))
        .on_click(cx.listener(move |view, event: &ClickEvent, window, cx| {
            match event {
                // Reserve Space for transport even when a toolbar button has focus.
                ClickEvent::Keyboard(key) if key.button == KeyboardButton::Space => return,
                // The command may disable its own button, as when undoing the last edit.
                ClickEvent::Mouse(_) => view.focus.focus(window),
                _ => {}
            }
            window.dispatch_action(Box::new(cmd), cx);
        }))
}

pub(super) fn toolbar(view: &Editor, cx: &Context<Editor>) -> impl IntoElement {
    let files = [
        ("new", "新建", Command::New),
        ("open", "打开", Command::Open),
        (
            "save",
            if view.files.dirty {
                "保存*"
            } else {
                "保存"
            },
            Command::Save,
        ),
        ("save-as", "另存为", Command::SaveAs),
        ("export-video", "导出视频", Command::ExportVideo),
    ]
    .map(|(id, label, cmd)| action_button(id, label, false, cmd, cx));
    let tools = [
        (
            "tool-select",
            if view.tool == Tool::SelectForward {
                "向后选择(A)"
            } else {
                "选择(V/1)"
            },
            Tool::Select,
        ),
        ("tool-tap", "Tap(2)", Tool::Tap),
        ("tool-hold", "Hold(3)", Tool::Hold),
        ("tool-eraser", "橡皮擦(4)", Tool::Eraser),
    ]
    .map(|(id, label, tool)| {
        let active =
            view.tool == tool || (tool == Tool::Select && view.tool == Tool::SelectForward);
        action_button(id, label, active, Command::Tool(tool), cx)
    });
    let settings = &view.chart.settings;
    let speed = settings.default_note_speed;
    let speed_control = div()
        .id("preview-speed")
        .flex()
        .flex_none()
        .items_center()
        .gap(px(3.0))
        .child(div().mr(px(3.0)).text_color(rgb(MUTED)).child("预览流速"))
        .child(action_button(
            "speed-down",
            "−",
            false,
            (speed > 1.0).then_some(Command::SpeedDown),
            cx,
        ))
        .child(
            div()
                .w(px(30.0))
                .text_center()
                .font_family("Menlo")
                .child(format!("{speed:.1}")),
        )
        .child(action_button(
            "speed-up",
            "+",
            false,
            (speed < 10.0).then_some(Command::SpeedUp),
            cx,
        ));
    ScrollableBar::new(
        "toolbar-scroll",
        bar("toolbar", 44.0).px(px(8.0)).gap(px(2.5)).border_b_1(),
    )
    .controls(files)
    .child(divider())
    .controls(tools)
    .control(
        action_button(
            "undo",
            "撤销",
            false,
            view.history.can_undo().then_some(Command::Undo),
            cx,
        )
        .ml(px(4.0)),
    )
    .control(action_button(
        "redo",
        "重做",
        false,
        view.history.can_redo().then_some(Command::Redo),
        cx,
    ))
    .child(divider())
    .control(action_button(
        "keys",
        format!("键数 {}K", settings.key_count),
        false,
        Command::Keys,
        cx,
    ))
    .control(action_button(
        "snap",
        format!("吸附 1/{}", view.snap),
        false,
        Command::Snap,
        cx,
    ))
    .control(action_button(
        "quick",
        format!(
            "BPM {} / 偏移 {} ms",
            view.index.tempo.bpm_at(0),
            settings.offset_ms
        ),
        false,
        Command::Quick,
        cx,
    ))
    .control(action_button(
        "measure-bpm",
        "测量 BPM",
        false,
        Command::MeasureBpm,
        cx,
    ))
    .control(action_button(
        "timing",
        "变速与拍号",
        false,
        Command::Timing,
        cx,
    ))
    .control(action_button(
        "metadata",
        "元数据",
        false,
        Command::Metadata,
        cx,
    ))
    .child(divider())
    .control(speed_control)
    .control(action_button(
        "rate",
        format!("播放倍速 {}×", view.rate),
        false,
        Command::Rate,
        cx,
    ))
    .child(divider())
    .control(action_button(
        "hitsound",
        if view.hitsound {
            "打击音 开"
        } else {
            "打击音 关"
        },
        view.hitsound,
        Command::Hitsound,
        cx,
    ))
    .control(action_button(
        "metronome",
        if view.metronome {
            "节拍器 开"
        } else {
            "节拍器 关"
        },
        view.metronome,
        Command::Metronome,
        cx,
    ))
}

pub(super) fn timecode(seconds: f64) -> String {
    let millis = (seconds.abs() * 1000.0).round() as u64;
    let sign = if seconds < 0.0 && millis > 0 {
        "−"
    } else {
        ""
    };
    format!(
        "{sign}{:02}:{:02}.{:03}",
        millis / 60_000,
        millis / 1000 % 60,
        millis % 1000
    )
}

fn readout(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.0))
        .child(div().text_color(rgb(MUTED)).child(label))
        .child(div().font_family("Menlo").child(value))
}

fn seek_bar(view: &Editor, now: f64, cx: &Context<Editor>) -> impl IntoElement {
    let duration = view.audio.duration_sec;
    let fraction = if duration > 0.0 {
        (now / duration).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let seek_bounds = view.seek_bounds.clone();
    let markers = view.loop_points;
    let slider = canvas(
        move |bounds, _, _| seek_bounds.set(bounds),
        move |bounds, (), window, _| {
            let y = bounds.center().y;
            let start = point(bounds.left(), y - px(2.0));
            let rail = Bounds::new(start, size(bounds.size.width, px(4.0)));
            window.paint_quad(fill(rail, rgb(0x526076)).corner_radii(px(2.0)));
            let played = bounds.size.width * fraction;
            if played > px(0.0) {
                let fill_bounds = Bounds::new(start, size(played, rail.size.height));
                window.paint_quad(fill(fill_bounds, rgb(ACCENT)).corner_radii(px(2.0)));
            }
            for mark in markers.into_iter().flatten() {
                let x =
                    bounds.left() + bounds.size.width * (mark / duration.max(f64::EPSILON)) as f32;
                window.paint_quad(fill(
                    Bounds::centered_at(point(x, y), size(px(2.), px(16.))),
                    rgb(0xFACC75),
                ));
            }
            let thumb = Bounds::centered_at(point(start.x + played, y), size(px(8.0), px(8.0)));
            window.paint_quad(fill(thumb, rgb(0xBAE6FD)).corner_radii(px(4.0)));
        },
    );
    div()
        .id("seek")
        .flex_1()
        .min_w(px(104.0))
        .h_full()
        .px(px(4.0))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|view, event: &MouseDownEvent, _, cx| {
                view.seek_drag = true;
                view.seek_pointer(event.position);
                cx.notify();
            }),
        )
        .child(slider.size_full())
}

pub(super) fn transport(view: &Editor, now: f64, cx: &Context<Editor>) -> impl IntoElement {
    let playing = view.engine.is_playing();
    let tick = view.index.tempo.sec_to_tick_f64(now).floor() as i64;
    let (measure, beat) = view.chart.measure_beat(tick);
    let clock = div()
        .flex()
        .flex_none()
        .gap(px(4.0))
        .font_family("Menlo")
        .child(timecode(now))
        .child(
            div()
                .text_color(rgb(MUTED))
                .child(format!("/ {}", timecode(view.audio.duration_sec))),
        );
    ScrollableBar::new(
        "transport-scroll",
        bar("transport", 36.0).gap(px(6.0)).border_t_1(),
    )
    .control(action_button(
        "play",
        if playing { "暂停" } else { "播放" },
        playing,
        Command::Play,
        cx,
    ))
    .control(action_button("rewind", "归零", false, Command::Rewind, cx))
    .child(seek_bar(view, now, cx))
    .child(clock)
    .controls(
        [
            (0, "loop-a", "设 A", Command::LoopStart),
            (1, "loop-b", "设 B", Command::LoopEnd),
        ]
        .map(|(idx, id, label, cmd)| {
            let label = view.loop_points[idx]
                .map_or_else(|| label.to_owned(), |s| format!("{label} {}", timecode(s)));
            action_button(id, label, false, cmd, cx)
        }),
    )
    .control(action_button(
        "loop-toggle",
        if view.loop_enabled {
            "循环 开"
        } else {
            "循环 关"
        },
        view.loop_enabled,
        view.loop_points
            .iter()
            .all(Option::is_some)
            .then_some(Command::LoopToggle),
        cx,
    ))
    .child(divider())
    .child(readout("小节:拍", format!("{measure}:{beat}")))
    .child(readout("BPM", view.index.tempo.bpm_at(tick).to_string()))
    .child(readout("吸附", format!("1/{}", view.snap)))
    .child(divider())
    .child(readout("音符", view.chart.notes.len().to_string()))
    .child(readout("Tap", view.index.taps.to_string()))
    .child(readout("Hold", view.index.holds.to_string()))
    .child(if view.tool == Tool::SelectForward {
        "点击起点选到曲尾 · Shift 限本轨".to_owned()
    } else if view.selected.is_empty() {
        String::new()
    } else {
        format!(
            "已选 {} · Alt 拖动复制 · Shift 拖动锁轴",
            view.selected.len()
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{Command, Editor, Tool, timecode};
    use crate::audio::Engine;
    use gpui::{
        Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton, ScrollDelta,
        ScrollWheelEvent, TestAppContext, VisualTestContext, Window, div, point, prelude::*, px,
        size,
    };

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let button = cx.debug_bounds(id).expect("button is laid out");
        cx.simulate_click(button.center(), Modifiers::default());
    }

    // Capture commands at the window boundary so native file pickers stay outside this UI test.
    struct CommandRecorder {
        editor: Entity<Editor>,
        commands: Vec<Command>,
    }

    impl Render for CommandRecorder {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .capture_action(cx.listener(|recorder, command: &Command, _, cx| {
                    recorder.commands.push(*command);
                    cx.stop_propagation();
                }))
                .child(self.editor.clone())
        }
    }

    #[gpui::test]
    fn default_window_shows_and_dispatches_file_settings_and_transport_controls(
        cx: &mut TestAppContext,
    ) {
        cx.update(crate::ui::register_keys);
        let (project, audio) = Editor::demo_song().unwrap();
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (recorder, cx) = cx.add_window_view(|window, cx| CommandRecorder {
            editor: cx.new(|cx| Editor::with_engine(project, audio, engine, window, cx)),
            commands: Vec::new(),
        });
        cx.simulate_resize(size(px(1320.0), px(760.0)));
        cx.run_until_parked();
        let mut right = px(0.0);
        for id in [
            "new",
            "open",
            "save",
            "save-as",
            "export-video",
            "tool-select",
            "tool-tap",
            "tool-hold",
            "tool-eraser",
            "undo",
            "redo",
            "keys",
            "snap",
            "quick",
            "timing",
            "metadata",
            "speed-down",
            "speed-up",
            "rate",
            "hitsound",
            "metronome",
        ] {
            let bounds = cx.debug_bounds(id).unwrap();
            assert!(
                bounds.left() >= right && bounds.right() <= px(1320.0),
                "{id} {bounds:?}"
            );
            right = bounds.right();
        }
        let actions = [
            ("new", Command::New),
            ("open", Command::Open),
            ("save", Command::Save),
            ("save-as", Command::SaveAs),
            ("export-video", Command::ExportVideo),
            ("quick", Command::Quick),
            ("timing", Command::Timing),
            ("metadata", Command::Metadata),
            ("play", Command::Play),
            ("rewind", Command::Rewind),
        ];
        for &(id, _) in &actions {
            click(cx, id);
        }
        assert_eq!(
            recorder.read_with(cx, |r, _| r.commands.clone()),
            actions.map(|(_, cmd)| cmd)
        );

        recorder.update(cx, |r, _| r.commands.clear());
        for key in [
            "tab",
            "enter",
            "tab",
            "space",
            "enter",
            "shift-tab",
            "enter",
            "shift-tab",
            "enter",
            "shift-tab",
            "enter",
        ] {
            let keystroke = Keystroke::parse(key).unwrap();
            cx.simulate_event(KeyDownEvent {
                keystroke: keystroke.clone(),
                is_held: false,
            });
            cx.simulate_event(KeyUpEvent { keystroke });
        }
        assert_eq!(
            recorder.read_with(cx, |r, _| r.commands.clone()),
            [
                Command::New,
                Command::Play,
                Command::Open,
                Command::New,
                Command::LoopEnd,
                Command::LoopStart
            ]
        );
    }

    #[gpui::test]
    fn toolbar_buttons_switch_tools_and_restore_history(cx: &mut TestAppContext) {
        cx.update(crate::ui::register_keys);
        let (project, audio) = Editor::demo_song().unwrap();
        let speed = project.chart.settings.default_note_speed;
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (editor, cx) = cx
            .add_window_view(|window, cx| Editor::with_engine(project, audio, engine, window, cx));
        cx.simulate_resize(size(px(1600.0), px(700.0)));
        cx.run_until_parked();
        for (id, expected) in [
            ("tool-tap", Tool::Tap),
            ("tool-hold", Tool::Hold),
            ("tool-eraser", Tool::Eraser),
            ("tool-select", Tool::Select),
        ] {
            click(cx, id);
            assert!(editor.read_with(cx, |view, _| view.tool == expected));
        }

        let note_speed = |cx: &VisualTestContext| {
            editor.read_with(cx, |view, _| view.chart.settings.default_note_speed)
        };
        click(cx, "speed-up");
        assert_eq!(note_speed(cx), speed + 0.5);
        click(cx, "undo");
        assert_eq!(note_speed(cx), speed);
        cx.simulate_keystrokes("2");
        assert!(editor.read_with(cx, |view, _| view.tool == Tool::Tap));
        click(cx, "redo");
        assert_eq!(note_speed(cx), speed + 0.5);
    }

    #[gpui::test]
    fn seeking_uses_scrolled_bounds_and_tracks_drags_outside_the_bar(cx: &mut TestAppContext) {
        let (project, audio) = Editor::demo_song().unwrap();
        let duration = audio.duration_sec;
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (editor, cx) = cx
            .add_window_view(|window, cx| Editor::with_engine(project, audio, engine, window, cx));
        cx.simulate_resize(size(px(420.0), px(450.0)));
        cx.run_until_parked();
        let bounds = editor.read_with(cx, |view, _| view.seek_bounds.get());
        cx.simulate_event(ScrollWheelEvent {
            position: bounds.center(),
            delta: ScrollDelta::Pixels(point(px(-32.0), px(0.0))),
            ..Default::default()
        });
        let scrolled = editor.read_with(cx, |view, _| view.seek_bounds.get());
        assert!(scrolled.left() < bounds.left());

        let modifiers = Modifiers::default();
        let start = point(
            scrolled.left() + scrolled.size.width * 0.25,
            scrolled.center().y,
        );
        cx.simulate_mouse_down(start, MouseButton::Left, modifiers);
        let (dragging, time) = editor.read_with(cx, |view, _| (view.seek_drag, view.engine.time()));
        assert!(dragging);
        assert!((time - duration * 0.25).abs() < 1e-5);

        let past_end = point(scrolled.right() + px(12.0), scrolled.top() - px(40.0));
        cx.simulate_mouse_move(past_end, MouseButton::Left, modifiers);
        assert_eq!(editor.read_with(cx, |view, _| view.engine.time()), duration);
        cx.simulate_mouse_up(past_end, MouseButton::Left, modifiers);
        assert!(!editor.read_with(cx, |view, _| view.seek_drag));
    }

    #[test]
    fn timecode_carries_rounded_milliseconds_across_minutes() {
        assert_eq!(timecode(0.0), "00:00.000");
        assert_eq!(timecode(3.007), "00:03.007");
        assert_eq!(timecode(59.9996), "01:00.000");
        assert_eq!(timecode(6000.1), "100:00.100");
    }
}
