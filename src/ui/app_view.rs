use super::{
    chrome,
    interaction::{PointerState, Tool},
    preview_canvas::preview_canvas,
    track_canvas::track_canvas,
};
use crate::{
    audio::{AudioData, Engine, decode, synth::practice_wav},
    model::*,
    project::Project,
};
use anyhow::Result;
use gpui::{prelude::*, *};
use std::{cell::Cell, collections::HashSet, rc::Rc, sync::Arc};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Action)]
#[action(namespace=arcade,no_json)]
pub(super) enum Command {
    New,
    Open,
    Save,
    SaveAs,
    ExportVideo,
    Close,
    Quick,
    MeasureBpm,
    Timing,
    Metadata,
    Tool(Tool),
    Undo,
    Redo,
    Delete,
    CopyNotes,
    CutNotes,
    PasteNotes,
    SelectAllNotes,
    CancelSelection,
    Nudge(i64, i16),
    RepairEnd,
    LoopStart,
    LoopEnd,
    LoopToggle,
    Step(i64),
    SnapPrev,
    SnapNext,
    Play,
    Rewind,
    SpeedDown,
    SpeedUp,
    Rate,
    Snap,
    Keys,
    Hitsound,
    Metronome,
}

pub struct Editor {
    pub(super) chart: Arc<ChartData>,
    pub(super) audio: Arc<AudioData>,
    pub(super) index: Arc<NoteIndex>,
    pub(super) engine: Engine,
    pub(super) copied_notes: Vec<Note>,
    pub(super) loop_points: [Option<f64>; 2],
    pub(super) loop_enabled: bool,
    pub(super) snap: u32,
    pub(super) pps: f32,
    pub(super) rate: f32,
    pub(super) hitsound: bool,
    pub(super) metronome: bool,
    pub(super) selected: HashSet<u64>,
    pub(super) track_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) seek_bounds: Rc<Cell<Bounds<Pixels>>>,
    pub(super) seek_drag: bool,
    pub(super) focus: FocusHandle,
    pub(super) history: History,
    pub(super) pointer: PointerState,
    pub(super) tool: Tool,
    pub(super) message: Option<String>,
    pub(super) files: super::files::FileState,
    pub(super) dialog: Option<super::dialogs::Dialog>,
    window_label: (String, bool),
    split: f32,
    splitting: bool,
}
impl Editor {
    pub fn demo_song() -> Result<(Project, Arc<AudioData>)> {
        let mut chart = ChartData::default();
        chart.metadata.title = "折射练习".into();
        chart.metadata.charter = "内置示例".into();
        chart.metadata.difficulty_name = "Practice".into();
        for bar in 0..8_u64 {
            let t = bar as i64 * 7680;
            let id = bar * 8;
            let lane = |n: u8| (n + bar as u8) % 8;
            chart.notes.extend([
                Note::hold(id + 1, lane(0), t + 960, 1920),
                Note::tap(id + 2, lane(7), t + 960),
                Note::tap(id + 3, lane(4), t + 1920),
                Note::tap(id + 4, lane(2), t + 2880),
                Note::hold(id + 5, lane(5), t + 3840, 1440),
                Note::tap(id + 6, lane(3), t + 4800),
                Note::tap(id + 7, lane(1), t + 5760),
                Note::tap(id + 8, lane(6), t + 6720),
            ]);
        }
        chart.validate()?;
        let bytes = practice_wav();
        let audio = decode(&bytes, "wav")?;
        Ok((
            Project {
                chart,
                audio: bytes,
            },
            audio,
        ))
    }
    pub fn new(
        (project, audio): (Project, Arc<AudioData>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let engine = Engine::new(audio.clone(), &project.chart);
        Self::with_engine(project, audio, engine, window, cx)
    }
    pub(super) fn with_engine(
        project: Project,
        audio: Arc<AudioData>,
        engine: Engine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let chart = Arc::new(project.chart);
        let index = Arc::new(NoteIndex::new(&chart));
        let focus = cx.focus_handle();
        focus.focus(window);
        let files = super::files::FileState::new(project.audio, chart.clone());
        Self::install_close_guard(window, cx);
        Self {
            files,
            dialog: None,
            window_label: (String::new(), false),
            chart,
            index,
            audio,
            engine,
            copied_notes: Vec::new(),
            loop_points: [None; 2],
            loop_enabled: false,
            snap: 16,
            pps: 300.0,
            rate: 1.0,
            hitsound: true,
            metronome: false,
            selected: HashSet::new(),
            track_bounds: Default::default(),
            seek_bounds: Default::default(),
            seek_drag: false,
            focus,
            history: Default::default(),
            pointer: Default::default(),
            tool: Tool::Select,
            message: None,
            split: 0.5,
            splitting: false,
        }
    }
    fn finish_pointer(&mut self, e: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.busy || self.dialog.is_some() {
            return;
        }
        if !self.splitting && !self.seek_drag {
            self.track_up(e, window, cx);
        }
        if e.button == MouseButton::Left {
            self.splitting = false;
            self.seek_drag = false;
        }
    }
    pub(super) fn seek_pointer(&self, pos: Point<Pixels>) {
        let b = self.seek_bounds.get();
        let width = f32::from(b.size.width);
        if width > 0.0 {
            let fraction = (f32::from(pos.x - b.left()) / width).clamp(0.0, 1.0);
            self.engine
                .seek(f64::from(fraction) * self.audio.duration_sec);
        }
    }
    pub(super) fn playhead_tick(&self) -> i64 {
        snap_tick(
            self.index.tempo.sec_to_tick_f64(self.engine.time()),
            self.snap,
        )
    }
    pub(super) fn sync_loop(&self) {
        let range = self.loop_points[0]
            .zip(self.loop_points[1])
            .filter(|_| self.loop_enabled);
        self.engine.set_loop(range);
    }
    fn loop_command(&mut self, cmd: Command) {
        let at = self
            .index
            .tempo
            .tick_to_sec(self.playhead_tick())
            .clamp(0., self.audio.duration_sec);
        let at = if self.engine.time() >= self.audio.duration_sec {
            self.audio.duration_sec
        } else {
            at
        };
        match cmd {
            Command::LoopStart => {
                if at >= self.audio.duration_sec {
                    self.message = Some("A 点须在曲尾之前".into());
                    return;
                }
                if self.loop_points[1].is_some_and(|b| b <= at) {
                    self.loop_points[1] = None;
                    self.loop_enabled = false;
                }
                self.loop_points[0] = Some(at);
            }
            Command::LoopEnd => {
                let start = self.loop_points[0].unwrap_or(0.);
                if at <= start
                    || (at * self.audio.sample_rate as f64).round()
                        <= (start * self.audio.sample_rate as f64).round()
                {
                    self.message = Some("请把播放头移到 A 点之后，再设 B 点".into());
                    return;
                }
                self.loop_points = [Some(start), Some(at)];
                self.loop_enabled = true;
            }
            Command::LoopToggle => {
                self.loop_enabled =
                    !self.loop_enabled && self.loop_points.iter().all(Option::is_some)
            }
            _ => unreachable!(),
        }
        self.sync_loop();
    }
    fn refresh_chart(&mut self, index: NoteIndex) {
        self.files.update_dirty(&self.chart);
        self.index = Arc::new(index);
        self.engine.update_chart(&self.chart);
        if !self.selected.is_empty() {
            let existing: HashSet<u64> = self.chart.notes.iter().map(|n| n.id).collect();
            self.selected.retain(|id| existing.contains(id));
        }
    }
    pub(super) fn commit_chart(&mut self, candidate: ChartData, cx: &mut Context<Self>) -> bool {
        if let Err(error) = candidate.validate() {
            self.message = Some(error.to_string());
            cx.notify();
            return false;
        }
        self.message = None;
        if *self.chart != candidate {
            let index = NoteIndex::new(&candidate);
            if self.chart.notes != candidate.notes
                && let Some(entry) = index
                    .past_end(self.audio.duration_sec)
                    .find(|e| !self.chart.notes.contains(&e.note))
            {
                self.message = Some(entry.boundary_message(self.audio.duration_sec));
                cx.notify();
                return false;
            }
            let old = std::mem::replace(&mut self.chart, Arc::new(candidate));
            self.history.record(Arc::unwrap_or_clone(old));
            self.refresh_chart(index);
        }
        cx.notify();
        true
    }
    fn set_keys(&mut self, keys: u8, cx: &mut Context<Self>) {
        let mut chart = (*self.chart).clone();
        chart.settings.key_count = keys;
        chart.notes.retain(|n| n.lane < keys);
        self.commit_chart(chart, cx);
    }
    pub(super) fn command(&mut self, cmd: Command, window: &mut Window, cx: &mut Context<Self>) {
        if self.files.busy || self.dialog.is_some() {
            return;
        }
        self.message = None;
        let cancelled_drag = self.pointer.cancel_drag();
        match cmd {
            Command::New | Command::Open | Command::Save | Command::SaveAs | Command::Close => {
                self.pointer = PointerState::default();
                self.file_command(cmd, window, cx);
            }
            Command::Quick
            | Command::MeasureBpm
            | Command::Timing
            | Command::Metadata
            | Command::ExportVideo
            | Command::RepairEnd => {
                self.pointer = PointerState::default();
                self.open_dialog(cmd, window, cx);
            }
            Command::Tool(tool) => {
                self.tool = tool;
                self.pointer = PointerState::at(window.mouse_position());
                self.focus.focus(window);
            }
            Command::CopyNotes | Command::CutNotes => {
                if !self.selected.is_empty() {
                    self.copied_notes = self.selected_notes();
                    let verb = if cmd == Command::CutNotes {
                        self.delete_selected(cx);
                        "剪切"
                    } else {
                        "复制"
                    };
                    self.message = Some(format!(
                        "已{verb} {} 个音符，点击时间标尺定位后粘贴",
                        self.copied_notes.len()
                    ));
                }
            }
            Command::PasteNotes => self.paste_notes(cx),
            Command::SelectAllNotes => {
                self.tool = Tool::Select;
                self.selected = self.chart.notes.iter().map(|n| n.id).collect();
            }
            Command::CancelSelection => {
                if !cancelled_drag {
                    self.selected.clear();
                }
                self.tool = Tool::Select;
            }
            Command::Nudge(cells, lanes) => self.nudge_notes(cells, lanes, cx),
            Command::LoopStart | Command::LoopEnd | Command::LoopToggle => self.loop_command(cmd),
            Command::Delete => self.delete_selected(cx),
            Command::Undo | Command::Redo => {
                self.pointer = PointerState::default();
                let chart = Arc::make_mut(&mut self.chart);
                let changed = if cmd == Command::Undo {
                    self.history.undo(chart)
                } else {
                    self.history.redo(chart)
                };
                if changed {
                    self.refresh_chart(NoteIndex::new(&self.chart));
                }
            }
            Command::Step(direction) => {
                let tick = self.index.tempo.sec_to_tick_f64(self.engine.time()).round() as i64;
                self.engine.scrub_to(
                    self.index
                        .tempo
                        .tick_to_sec(tick.saturating_add(direction * snap_ticks(self.snap))),
                );
            }
            Command::Play => {
                let settings = &self.chart.settings;
                self.engine.toggle_with_lead_in(
                    RadialTiming::new(settings.key_count, settings.default_note_speed).approach,
                );
            }
            Command::Rewind => self.engine.seek(0.0),
            Command::SpeedDown | Command::SpeedUp => {
                let delta = if cmd == Command::SpeedUp { 0.5 } else { -0.5 };
                let mut c = (*self.chart).clone();
                c.settings.default_note_speed =
                    (c.settings.default_note_speed + delta).clamp(1.0, 10.0);
                self.commit_chart(c, cx);
            }
            Command::Rate => {
                const RATES: [f32; 4] = [0.25, 0.5, 0.75, 1.0];
                let i = RATES.iter().position(|v| *v == self.rate).unwrap_or(3);
                self.rate = RATES[(i + 1) % 4];
                self.engine.set_rate(self.rate);
            }
            Command::Snap | Command::SnapPrev | Command::SnapNext => {
                let i = DIVISORS.iter().position(|n| *n == self.snap).unwrap_or(0);
                self.snap = DIVISORS[match cmd {
                    Command::SnapPrev => i.saturating_sub(1),
                    Command::SnapNext => (i + 1).min(DIVISORS.len() - 1),
                    _ => (i + 1) % DIVISORS.len(),
                }];
            }
            Command::Hitsound => {
                self.hitsound = !self.hitsound;
                self.engine.set_hitsound(self.hitsound);
            }
            Command::Metronome => {
                self.metronome = !self.metronome;
                self.engine.set_metronome(self.metronome);
            }
            Command::Keys => {
                let keys = if self.chart.settings.key_count == 8 {
                    6
                } else {
                    8
                };
                let lost = self.chart.notes.iter().filter(|n| n.lane >= keys).count();
                if lost == 0 {
                    self.set_keys(keys, cx);
                } else {
                    let answer = window.prompt(
                        PromptLevel::Warning,
                        "切换为 6 键？",
                        Some(&format!("第 7、8 轨上的 {lost} 个音符将被移除。")),
                        &["取消", "移除并切换"],
                        cx,
                    );
                    cx.spawn(async move |view, cx| {
                        if answer.await == Ok(1) {
                            let _ = view.update(cx, |view, cx| {
                                view.set_keys(keys, cx);
                                cx.notify();
                            });
                        }
                    })
                    .detach();
                }
            }
        }
        cx.notify();
    }
}
impl Render for Editor {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.poll_dialog_runtime(window);
        let title = self.chart.metadata.title.trim();
        let title = if title.is_empty() { "未命名" } else { title };
        if self.window_label.0 != title || self.window_label.1 != self.files.dirty {
            self.window_label = (title.to_owned(), self.files.dirty);
            window.set_window_title(&format!(
                "{}{} · 圆形街机谱面编辑器",
                if self.files.dirty { "* " } else { "" },
                title
            ));
            window.set_window_edited(self.files.dirty);
        }
        let blocked = self.files.busy || self.dialog.is_some();
        // Check transport first so a final buffer draining between reads still schedules the fade.
        let playing = self.engine.is_playing();
        let (now, tail) = self.engine.playback_time();
        let settings = &self.chart.settings;
        let fade = RadialTiming::new(settings.key_count, settings.default_note_speed).afterglow;
        if playing || tail.is_some_and(|t| t < fade) {
            window.request_animation_frame();
        }
        let width = f32::from(window.viewport_size().width);
        let root = div()
            .id("editor")
            .when(!blocked, |root| {
                root.on_key_down(chrome::navigate_controls)
                    .on_modifiers_changed(cx.listener(
                        |view, event: &ModifiersChangedEvent, _, cx| {
                            view.track_modifiers(event.modifiers, cx)
                        },
                    ))
            })
            .track_focus(&self.focus)
            .key_context(if blocked {
                "ArcadeOverlay"
            } else {
                "ArcadeEditor"
            })
            .on_action(
                cx.listener(|view, cmd: &Command, window, cx| view.command(*cmd, window, cx)),
            )
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(rgb(0x12141A))
            .text_color(rgb(0xE5E9F0))
            .text_size(px(12.0))
            .on_mouse_move(cx.listener(move |v, e: &MouseMoveEvent, w, cx| {
                if blocked {
                    return;
                }
                if e.pressed_button != Some(MouseButton::Left) {
                    v.splitting = false;
                    v.seek_drag = false;
                }
                if v.splitting {
                    v.split = (f32::from(e.position.x) / width.max(1.0)).clamp(0.20, 0.80);
                    cx.notify();
                }
                if v.seek_drag {
                    v.seek_pointer(e.position);
                    cx.notify();
                } else if !v.splitting {
                    v.track_move(e, w, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::finish_pointer))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::finish_pointer))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::finish_pointer))
            .on_mouse_up_out(MouseButton::Right, cx.listener(Self::finish_pointer))
            .child(chrome::toolbar(self, cx))
            .child(
                div()
                    .flex()
                    .w_full()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("tracks")
                            .cursor(self.track_cursor())
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::track_down))
                            .on_mouse_down(MouseButton::Right, cx.listener(Self::track_down))
                            .on_scroll_wheel(cx.listener(Self::track_wheel))
                            .w(px((width - 5.0) * self.split))
                            .h_full()
                            .flex_none()
                            .overflow_hidden()
                            .child(track_canvas(self, now, cx)),
                    )
                    .child(
                        div()
                            .id("split")
                            .w(px(5.0))
                            .h_full()
                            .flex_none()
                            .bg(rgb(0x2D3240))
                            .cursor(CursorStyle::ResizeLeftRight)
                            .hover(|s| s.bg(rgb(0x64748B)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|v, _, _, cx| {
                                    v.splitting = true;
                                    cx.stop_propagation();
                                }),
                            ),
                    )
                    .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(
                        preview_canvas(
                            now,
                            now + tail.unwrap_or(0.0).min(fade + 0.001),
                            tail.is_some(),
                            cx,
                        ),
                    )),
            )
            .child(chrome::transport(self, now, cx));
        let notice = self.message.clone().or_else(|| {
            self.engine
                .device_error()
                .map(|e| format!("音频输出不可用 · {e}"))
        });
        let root = root.when_some(
            self.index.past_end(self.audio.duration_sec).next(),
            |root, entry| {
                root.child(
                    chrome::action_button(
                        "repair-end",
                        format!(
                            "{} · 定位修正",
                            entry.boundary_message(self.audio.duration_sec)
                        ),
                        true,
                        Command::RepairEnd,
                        cx,
                    )
                    .absolute()
                    .bottom(px(40.))
                    .left(px(8.)),
                )
            },
        );
        let root = root.when_some(notice, |root, error| {
            root.child(
                div()
                    .absolute()
                    .top(px(50.0))
                    .right(px(10.0))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(0x382B22))
                    .text_color(rgb(0xFFDBB0))
                    .child(error),
            )
        });
        root.when(self.dialog.is_some(), |root| {
            root.child(self.dialog_overlay(cx))
        })
        .when(self.files.busy, |root| {
            root.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .bg(rgba(0x10131B88))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .rounded_md()
                            .bg(rgb(0x1B1E27))
                            .child("正在处理工程…"),
                    ),
            )
        })
    }
}
