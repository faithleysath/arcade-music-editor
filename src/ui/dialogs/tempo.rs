use super::{Dialog, Editor, Form, MUTED, button, field_list};
use crate::audio::{TempoAnalysis, TempoSection, analyze_tempo};
use crate::model::{BpmEvent, ChartData, TempoMap, snap_tick, snap_ticks};
use crate::ui::chrome::timecode;
use gpui::{
    Context, Div, FocusHandle, FontWeight, KeyDownEvent, Modifiers, Window, div, prelude::*, px,
    rgb,
};
use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
use std::{collections::VecDeque, time::Instant};

#[derive(Default)]
struct Taps {
    count: usize,
    last: Option<Instant>,
    intervals: VecDeque<f64>,
    bpm: Option<f64>,
}

impl Taps {
    fn record(&mut self, now: Instant) {
        if let Some(last) = self.last {
            let interval = now.duration_since(last).as_secs_f64();
            if interval == 0.0 {
                return;
            }
            if self.intervals.len() == 16 {
                self.intervals.pop_front();
            }
            self.intervals.push_back(interval);
            let mut sorted: Vec<_> = self.intervals.iter().copied().collect();
            sorted.sort_by(f64::total_cmp);
            let middle = sorted.len() / 2;
            let median = (sorted[middle] + sorted[(sorted.len() - 1) / 2]) / 2.0;
            // Once a pulse is established, a stray or missed tap shouldn't halve the readout.
            if sorted.len() >= 4 {
                sorted.retain(|&v| (v - median).abs() <= median * 0.25);
            }
            if !sorted.is_empty() {
                let bpm = 60.0 * sorted.len() as f64 / sorted.iter().sum::<f64>();
                self.bpm = Some((bpm * 10.0).round() / 10.0);
            }
        }
        self.last = Some(now);
        self.count += 1;
    }
}

enum Analysis {
    Idle,
    Running(Arc<AtomicBool>),
    Ready(TempoAnalysis),
}

pub(super) struct TempoTool {
    pub(super) tap_button: FocusHandle,
    original_time: f64,
    was_playing: bool,
    taps: Taps,
    analysis: Analysis,
    candidate: Option<usize>,
    section_page: usize,
    snap: u32,
    staged: BTreeMap<usize, (f64, f64)>,
}

impl Drop for TempoTool {
    fn drop(&mut self) {
        if let Analysis::Running(cancelled) = &self.analysis {
            cancelled.store(true, Ordering::Relaxed);
        }
    }
}

impl TempoTool {
    pub(super) fn open(editor: &Editor, cx: &Context<Editor>) -> Self {
        let original_time = editor.engine.time();
        let was_playing = editor.engine.is_playing();
        editor.engine.set_loop(None);
        editor.engine.set_rate(1.0);
        editor.engine.set_metronome(false);
        editor.engine.set_hitsound(false);
        if !was_playing {
            editor.engine.toggle();
        }
        Self {
            tap_button: cx.focus_handle().tab_stop(true),
            original_time,
            was_playing,
            taps: Taps::default(),
            analysis: Analysis::Idle,
            candidate: None,
            section_page: 0,
            snap: editor.snap,
            staged: BTreeMap::new(),
        }
    }

    pub(super) fn restore(&self, editor: &Editor) {
        editor.engine.pause();
        editor.engine.seek(self.original_time);
        editor.sync_loop();
        editor.engine.set_rate(editor.rate);
        editor.engine.set_metronome(editor.metronome);
        editor.engine.set_hitsound(editor.hitsound);
        if self.was_playing {
            editor.engine.toggle();
        }
    }

    pub(super) fn selected(&self) -> Option<f64> {
        if let (Some(index), Analysis::Ready(values)) = (self.candidate, &self.analysis) {
            values.overall.get(index).copied()
        } else {
            self.taps.bpm
        }
    }

    pub(super) fn staged_count(&self) -> usize {
        self.staged.len()
    }

    pub(super) fn apply_tempos(&self, chart: &mut ChartData) -> Result<(), String> {
        if self.staged.is_empty() {
            if let Some(bpm) = self.selected() {
                chart.bpm_events[0].bpm = bpm;
            }
            return Ok(());
        }
        chart.bpm_events = self.planned_events(chart, None)?;
        Ok(())
    }

    fn planned_events(
        &self,
        chart: &ChartData,
        before: Option<usize>,
    ) -> Result<Vec<BpmEvent>, String> {
        let mut events = chart.bpm_events.clone();
        let mut edits: Vec<_> = self.staged.iter().collect();
        edits.sort_by(|a, b| a.1.0.total_cmp(&b.1.0));
        let mut previous = None;
        for (&section, &(sec, bpm)) in edits {
            if before == Some(section) {
                break;
            }
            let tempo = TempoMap::new(&events, chart.settings.offset_ms);
            let tick = snap_tick(tempo.sec_to_tick_f64(sec), self.snap);
            if previous == Some(tick) {
                return Err(format!(
                    "两个分段落在同一格（tick {tick}），请微调或取消其中一个"
                ));
            }
            previous = Some(tick);
            match events.binary_search_by_key(&tick, |e| e.tick) {
                Ok(i) => events[i].bpm = bpm,
                Err(i) => events.insert(i, BpmEvent { tick, bpm }),
            }
        }
        Ok(events)
    }

    fn tap(&mut self) {
        self.taps.record(Instant::now());
        self.candidate = None;
    }

    fn section_list(&self, result: &TempoAnalysis, editor: &Editor, cx: &Context<Editor>) -> Div {
        const PER_PAGE: usize = 4;
        let pages = result.sections.len().div_ceil(PER_PAGE);
        let page = self.section_page;
        let mut head = row().child(div().flex_1().child("分段候选 BPM"));
        if pages > 1 {
            for (id, label, target) in [
                ("bpm-page-prev", "上一页", page.saturating_sub(1)),
                ("bpm-page-next", "下一页", (page + 1).min(pages - 1)),
            ] {
                if id == "bpm-page-next" {
                    head = head.child(format!("{} / {pages}", page + 1));
                }
                let nav = button(id, label, false)
                    .when(target == page, |b| {
                        b.tab_stop(false).opacity(0.45).cursor_default()
                    })
                    .when(target != page, |b| {
                        b.on_click(cx.listener(move |editor, _, _, cx| {
                            if let Some(tool) = editor.tempo_tool() {
                                tool.section_page = target;
                                cx.notify();
                            }
                        }))
                    });
                head = head.child(nav);
            }
        }
        div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(5.))
            .child(head)
            .when(!self.staged.is_empty(), |list| {
                list.child(
                    button("clear-staged-tempos", "取消分段选择", false).on_click(cx.listener(
                        |editor, _, _, cx| {
                            if let Some(tool) = editor.tempo_tool() {
                                tool.staged.clear();
                                cx.notify();
                            }
                        },
                    )),
                )
            })
            .child(
                div().text_color(rgb(MUTED)).child(
                    "点选各段 BPM，再微调分界。写入时吸附到网格，同一 tick 的已有事件会更新。",
                ),
            )
            .children(
                result
                    .sections
                    .iter()
                    .enumerate()
                    .skip(page * PER_PAGE)
                    .take(PER_PAGE)
                    .map(|(i, s)| self.section_row(i, s, editor, cx)),
            )
    }

    fn section_row(
        &self,
        i: usize,
        section: &TempoSection,
        editor: &Editor,
        cx: &Context<Editor>,
    ) -> impl IntoElement {
        let start = section.start_sec;
        let pending = self.staged.get(&i).copied();
        let at = pending.map_or(start, |p| p.0);
        let stamp = |s| timecode(s).trim_end_matches(".000").to_owned();
        let range = format!("{} – {}", stamp(start), stamp(section.end_sec));
        let listen = button(("bpm-listen", i), "从此试听", false).on_click(cx.listener(
            move |editor, _, _, cx| {
                editor.engine.seek(at);
                if !editor.engine.is_playing() {
                    editor.engine.toggle();
                }
                if let Some(tool) = editor.tempo_tool() {
                    tool.taps.last = None;
                }
                cx.notify();
            },
        ));
        let candidates = row()
            .flex_wrap()
            .when(section.candidates.is_empty(), |r| r.child("节拍不明确"))
            .children(section.candidates.iter().enumerate().map(|(j, &bpm)| {
                button(
                    ("bpm-section-candidate", i * 3 + j),
                    format!("{bpm:.1}"),
                    pending.is_some_and(|p| p.1 == bpm),
                )
                .on_click(cx.listener(move |editor, _, _, cx| {
                    if let Some(tool) = editor.tempo_tool() {
                        if tool.staged.get(&i).is_some_and(|p| p.1 == bpm) {
                            tool.staged.remove(&i);
                        } else {
                            tool.staged.insert(i, (at, bpm));
                        }
                        cx.notify();
                    }
                }))
            }));
        div()
            .id(("bpm-section", i))
            .debug_selector(move || format!("bpm-section-{i}"))
            .flex()
            .flex_none()
            .flex_col()
            .gap(px(3.))
            .border_t_1()
            .border_color(rgb(super::DIVIDER))
            .py(px(4.))
            .child(
                row()
                    .child(div().flex_1().font_family("Menlo").child(range))
                    .when(editor.engine.device_error().is_none(), |r| r.child(listen)),
            )
            .child(candidates)
            .when_some(pending, |r, (sec, bpm)| {
                let nudge = |side: usize, dir, label| {
                    button(("bpm-nudge", i * 2 + side), label, false).on_click(
                        cx.listener(move |editor, _, _, cx| editor.nudge_section(i, dir, cx)),
                    )
                };
                r.child(
                    row()
                        .flex_wrap()
                        .child(format!("分界 {}", stamp(sec)))
                        .child(nudge(0, -1, "− 一格"))
                        .child(nudge(1, 1, "+ 一格"))
                        .when(editor.engine.device_error().is_none(), |r| {
                            r.child(button(("bpm-set-here", i), "取试听位置", false).on_click(
                                cx.listener(move |editor, _, _, cx| {
                                    let time =
                                        editor.engine.time().clamp(0., editor.audio.duration_sec);
                                    if let Some(tool) = editor.tempo_tool() {
                                        tool.staged.insert(i, (time, bpm));
                                        cx.notify();
                                    }
                                }),
                            ))
                        }),
                )
            })
    }

    pub(super) fn render(&self, editor: &Editor, cx: &Context<Editor>) -> impl IntoElement {
        let taps = &self.taps;
        let tap = button("bpm-tap", "敲一拍（空格）", self.candidate.is_none())
            .track_focus(&self.tap_button)
            .on_click(cx.listener(|editor, _, _, cx| {
                if let Some(tool) = editor.tempo_tool() {
                    tool.tap();
                    cx.notify();
                }
            }));
        let reset =
            button("bpm-reset", "重新敲拍", false).on_click(cx.listener(|editor, _, _, cx| {
                if let Some(tool) = editor.tempo_tool() {
                    tool.taps = Taps::default();
                    tool.candidate = None;
                    cx.notify();
                }
            }));
        let value = taps
            .bpm
            .map_or_else(|| "—".to_owned(), |bpm| format!("{bpm:.1}"));
        let playing = editor.engine.is_playing();
        let transport = button(
            "bpm-play",
            if playing {
                "暂停原曲"
            } else {
                "播放原曲"
            },
            false,
        )
        .on_click(cx.listener(|editor, _, _, cx| {
            editor.engine.toggle();
            if let Some(tool) = editor.tempo_tool() {
                tool.taps.last = None;
            }
            cx.notify();
        }));
        let mut audio_row = row().child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(editor.chart.metadata.title.clone()),
        );
        audio_row = if editor.engine.device_error().is_some() {
            audio_row.child(div().text_color(rgb(0xFFDBB0)).child("音频输出不可用"))
        } else {
            audio_row.child(transport)
        };
        let mut auto = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .border_t_1()
            .border_color(rgb(super::DIVIDER))
            .pt(px(12.));
        auto = auto.child(row().child(div().flex_1().child("自动分析")).when(
            matches!(self.analysis, Analysis::Idle),
            |r| {
                r.child(button("bpm-analyze", "分析音频", false).on_click(
                    cx.listener(|editor, _, window, cx| editor.start_tempo_analysis(window, cx)),
                ))
            },
        ));
        auto = match &self.analysis {
            Analysis::Running(_) => auto.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("正在分析全曲与各时间段…"),
            ),
            Analysis::Ready(result) => {
                if result.overall.is_empty() {
                    auto = auto.child(
                        div()
                            .text_color(rgb(MUTED))
                            .child("全曲未检测到稳定 BPM，可查看分段或手动敲拍。"),
                    );
                } else if self.staged.is_empty() {
                    auto = auto.child(row().flex_wrap().child("全曲候选 BPM").children(
                        result.overall.iter().enumerate().map(|(i, bpm)| {
                            button(
                                ("bpm-candidate", i),
                                format!("{bpm:.1}"),
                                self.staged.is_empty() && self.candidate == Some(i),
                            )
                            .on_click(cx.listener(
                                move |editor, _, _, cx| {
                                    if let Some(tool) = editor.tempo_tool() {
                                        tool.candidate = Some(i);
                                        cx.notify();
                                    }
                                },
                            ))
                        }),
                    ));
                }
                auto.child(self.section_list(result, editor, cx))
            }
            Analysis::Idle => auto,
        };
        field_list()
            .child(audio_row)
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("跟随鼓点按空格，第二拍起显示 BPM。"),
            )
            .child(
                row()
                    .child(
                        div()
                            .text_size(px(32.))
                            .font_family("Menlo")
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(value),
                    )
                    .child("BPM")
                    .child(
                        div()
                            .flex_1()
                            .text_right()
                            .text_color(rgb(MUTED))
                            .child(format!("已敲 {} 拍", taps.count)),
                    ),
            )
            .child(row().flex_wrap().child(tap).child(reset).when(
                self.staged.is_empty() && self.candidate.is_some() && taps.bpm.is_some(),
                |buttons| {
                    buttons.child(button("bpm-use-taps", "选用敲拍结果", false).on_click(
                        cx.listener(|editor, _, window, cx| {
                            if let Some(tool) = editor.tempo_tool() {
                                tool.candidate = None;
                                tool.tap_button.focus(window);
                                cx.notify();
                            }
                        }),
                    ))
                },
            ))
            .child(auto)
    }
}

fn row() -> Div {
    div().flex().flex_none().items_center().gap(px(8.))
}

impl Editor {
    fn tempo_tool(&mut self) -> Option<&mut TempoTool> {
        match &mut self.dialog.as_mut()?.form {
            Form::Tempo(tool) => Some(tool),
            _ => None,
        }
    }

    pub(super) fn capture_tap(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event.keystroke.key == "space"
            && event.keystroke.modifiers == Modifiers::none()
            && let Some(tool) = self.tempo_tool()
        {
            if !event.is_held {
                tool.tap();
                cx.notify();
            }
            window.prevent_default();
            cx.stop_propagation();
        }
    }

    fn nudge_section(&mut self, i: usize, dir: i64, cx: &mut Context<Self>) {
        let chart = self.chart.clone();
        let duration = self.audio.duration_sec;
        let Some(tool) = self.tempo_tool() else {
            return;
        };
        let Some(&(sec, bpm)) = tool.staged.get(&i) else {
            return;
        };
        match tool.planned_events(&chart, Some(i)) {
            Ok(events) => {
                let map = TempoMap::new(&events, chart.settings.offset_ms);
                let tick = snap_tick(map.sec_to_tick_f64(sec), tool.snap)
                    .saturating_add(dir * snap_ticks(tool.snap))
                    .max(0);
                tool.staged
                    .insert(i, (map.tick_to_sec(tick).clamp(0., duration), bpm));
            }
            Err(e) => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.error = Some(e);
                }
            }
        }
        cx.notify();
    }

    fn start_tempo_analysis(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tool) = self.tempo_tool() else {
            return;
        };
        if !matches!(tool.analysis, Analysis::Idle) {
            return;
        }
        let cancelled = Arc::new(AtomicBool::new(false));
        tool.analysis = Analysis::Running(cancelled.clone());
        tool.tap_button.focus(window);
        let session = tool.tap_button.clone();
        let audio = self.audio.clone();
        cx.notify();
        cx.spawn(async move |view, cx| {
            let Some(result) = cx
                .background_spawn(async move {
                    analyze_tempo(&audio, || cancelled.load(Ordering::Relaxed))
                })
                .await
            else {
                return;
            };
            let _ = view.update(cx, |editor, cx| {
                // A dismissed dialog's result must never affect a later session or song.
                if let Some(Dialog {
                    form: Form::Tempo(tool),
                    ..
                }) = &mut editor.dialog
                    && tool.tap_button == session
                {
                    if tool.taps.count == 0 && !result.overall.is_empty() {
                        tool.candidate = Some(0);
                    }
                    tool.analysis = Analysis::Ready(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[gpui::test]
    fn apply_selected_sections_at_audio_times_with_one_undo(cx: &mut gpui::TestAppContext) {
        use crate::audio::Engine;
        use crate::ui::{app_view::Command, register_keys};
        let (mut project, pcm) = Editor::demo_song().unwrap();
        project.chart.notes.clear();
        project.chart.settings.offset_ms = 500.;
        project.chart.bpm_events.push(BpmEvent {
            tick: 1920,
            bpm: 130.,
        });
        let original = project.chart.clone();
        let engine = Engine::without_device(pcm.clone(), &project.chart);
        cx.update(register_keys);
        let (view, cx) =
            cx.add_window_view(|w, cx| Editor::with_engine(project, pcm, engine, w, cx));
        cx.simulate_resize(gpui::size(px(1300.), px(800.)));
        cx.dispatch_action(Command::MeasureBpm);
        cx.update(|_, app| {
            view.update(app, |e, cx| {
                e.tempo_tool().unwrap().analysis = Analysis::Ready(TempoAnalysis {
                    overall: vec![],
                    sections: vec![
                        TempoSection {
                            start_sec: 1.,
                            end_sec: 3.,
                            candidates: vec![60.],
                        },
                        TempoSection {
                            start_sec: 3.,
                            end_sec: 16.,
                            candidates: vec![150.],
                        },
                    ],
                });
                cx.notify();
            })
        });
        let click = |cx: &mut gpui::VisualTestContext, id: &'static str| {
            let b = cx.debug_bounds(id).unwrap();
            cx.simulate_click(b.center(), Modifiers::none());
        };
        click(cx, "bpm-section-candidate-3");
        click(cx, "bpm-section-candidate-0");
        click(cx, "bpm-nudge-3");
        assert!(view.read_with(cx, |e, _| *e.chart == original));
        click(cx, "dialog-apply");
        assert!(view.read_with(cx, |e, _| e.chart.bpm_events
            == [
                BpmEvent { tick: 0, bpm: 120. },
                BpmEvent {
                    tick: 1920,
                    bpm: 60.
                },
                BpmEvent {
                    tick: 6240,
                    bpm: 150.
                }
            ]));
        cx.dispatch_action(Command::Undo);
        assert!(view.read_with(cx, |e, _| *e.chart == original));
    }

    #[test]
    fn taps_update_from_second_press_and_tolerate_missed_beats_over_long_sessions() {
        let mut taps = Taps::default();
        let mut t = Instant::now();
        taps.record(t);
        assert_eq!(taps.bpm, None);
        for i in 0..200 {
            t += Duration::from_millis(if i == 10 { 1000 } else { 500 });
            taps.record(t);
            assert_eq!(taps.bpm, Some(120.0));
        }
        assert_eq!(taps.count, 201);
    }
}
