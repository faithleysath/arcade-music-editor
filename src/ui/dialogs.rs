mod export;
mod tempo;
use export::ExportTool;
use tempo::TempoTool;

use super::{
    app_view::{Command, Editor},
    field::Field,
};
use crate::model::{BpmEvent, ChartData, TimeSignatureEvent};
use gpui::{
    App, Context, Div, ElementId, Entity, EntityId, FocusHandle, Focusable, FontWeight,
    KeyDownEvent, Modifiers, ScrollHandle, Stateful, Window, div, prelude::*, px, relative, rgb,
    rgba,
};
use std::{collections::BTreeMap, str::FromStr};

const PANEL: u32 = 0x1B1E27;
const DIVIDER: u32 = 0x2D3240;
const TEXT: u32 = 0xE5E9F0;
const MUTED: u32 = 0xA8B3C5;
const ACCENT: u32 = 0x7DD3FC;

type Input = Entity<Field>;

fn input(value: impl Into<String>, cx: &mut Context<Editor>) -> Input {
    cx.new(|cx| Field::new(value, cx))
}

pub(super) struct Dialog {
    form: Form,
    scope: FocusHandle,
    apply_button: FocusHandle,
    error: Option<String>,
}

enum Form {
    Export(Box<ExportTool>),
    Tempo(Box<TempoTool>),
    RepairEnd {
        entry: crate::model::TimedNote,
        start: Input,
        end: Option<Input>,
    },
    Quick {
        bpm: Input,
        offset: Input,
    },
    Timing {
        active: EventKind,
        bpm: EventTable<1>,
        meter: EventTable<2>,
    },
    Metadata(Box<MetadataForm>),
}

struct MetadataForm {
    fields: [Input; 5],
    initial_text: [String; 5],
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EventKind {
    Bpm,
    Meter,
}

impl EventKind {
    fn label(self) -> &'static str {
        match self {
            Self::Bpm => "BPM 事件",
            Self::Meter => "拍号事件",
        }
    }
}

struct EventRow<const N: usize> {
    focus: FocusHandle,
    // The initial row has a fixed tick of zero and no input for that cell.
    tick: Option<Input>,
    values: [Input; N],
}

struct EventTable<const N: usize> {
    kind: EventKind,
    rows: Vec<EventRow<N>>,
    scroll: ScrollHandle,
}

struct InvalidInput {
    field: Option<Input>,
    message: String,
    row: Option<(EventKind, usize)>,
}

impl InvalidInput {
    fn new(field: &Input, message: impl Into<String>) -> Self {
        Self {
            field: Some(field.clone()),
            message: message.into(),
            row: None,
        }
    }

    fn in_row(mut self, kind: EventKind, index: usize) -> Self {
        self.message = format!("{}第 {} 行，{}", kind.label(), index + 1, self.message);
        self.row = Some((kind, index));
        self
    }
}

fn number<T: FromStr + Copy>(
    field: &Input,
    cx: &App,
    valid: impl FnOnce(T) -> bool,
    message: &'static str,
) -> Result<T, InvalidInput> {
    field
        .read(cx)
        .value()
        .trim()
        .parse::<T>()
        .ok()
        .filter(|v| valid(*v))
        .ok_or_else(|| InvalidInput::new(field, message))
}

fn read_bpm(field: &Input, cx: &App) -> Result<f64, InvalidInput> {
    number(
        field,
        cx,
        |v: f64| v.is_finite() && v > 0.0 && (60.0 / v).is_finite(),
        "BPM 必须是有效正数",
    )
}

impl<const N: usize> EventTable<N> {
    fn new(
        kind: EventKind,
        events: impl Iterator<Item = (i64, [String; N])>,
        cx: &mut Context<Editor>,
    ) -> Self {
        Self {
            kind,
            rows: events
                .map(|(tick, values)| EventRow {
                    focus: cx.focus_handle(),
                    tick: (tick != 0).then(|| input(tick.to_string(), cx)),
                    values: values.map(|value| input(value, cx)),
                })
                .collect(),
            scroll: ScrollHandle::new(),
        }
    }

    fn append(&mut self, window: &mut Window, cx: &mut Context<Editor>) {
        let values = self
            .rows
            .last()
            .expect("validated chart has a tick-zero event")
            .values
            .each_ref()
            .map(|field| field.read(cx).value().to_owned());
        let tick = input("", cx);
        cx.focus_view(&tick, window);
        self.rows.push(EventRow {
            focus: cx.focus_handle(),
            tick: Some(tick),
            values: values.map(|v| input(v, cx)),
        });
        self.scroll.scroll_to_bottom();
    }

    fn remove(&mut self, id: EntityId, window: &mut Window, cx: &mut Context<Editor>) {
        let Some(index) = self
            .rows
            .iter()
            .position(|r| r.tick.as_ref().is_some_and(|f| f.entity_id() == id))
        else {
            return;
        };
        self.rows.remove(index);
        let next = index.min(self.rows.len() - 1);
        let row = &self.rows[next];
        cx.focus_view(row.tick.as_ref().unwrap_or(&row.values[0]), window);
        self.scroll.scroll_to_item(next);
    }

    fn reveal_focus(&self, window: &Window, cx: &App) {
        if let Some(focused) = window.focused(cx)
            && let Some(index) = self
                .rows
                .iter()
                .position(|row| row.focus.contains(&focused, window))
        {
            self.scroll.scroll_to_item(index);
        }
    }

    fn read<T>(
        &self,
        cx: &App,
        event: impl Fn(i64, &[Input; N]) -> Result<T, InvalidInput>,
    ) -> Result<Vec<T>, InvalidInput> {
        let mut sorted = BTreeMap::new();
        for (index, row) in self.rows.iter().enumerate() {
            let tick = match &row.tick {
                Some(field) => {
                    let tick = number(field, cx, |v: i64| v >= 0, "Tick 必须是非负整数")
                        .map_err(|e| e.in_row(self.kind, index))?;
                    if sorted.contains_key(&tick) {
                        return Err(InvalidInput::new(field, format!("Tick {tick} 已有事件"))
                            .in_row(self.kind, index));
                    }
                    tick
                }
                None => 0,
            };
            let parsed = event(tick, &row.values).map_err(|e| e.in_row(self.kind, index))?;
            sorted.insert(tick, parsed);
        }
        Ok(sorted.into_values().collect())
    }

    fn render(&self, labels: [&'static str; N], cx: &Context<Editor>) -> Div {
        let kind = self.kind;
        let header = table_row()
            .child(column("Tick"))
            .children(labels.map(column))
            .child(div().w(px(52.)).flex_none())
            .text_color(rgb(MUTED));
        let list = div()
            .id(match kind {
                EventKind::Bpm => "dialog-bpm-rows",
                EventKind::Meter => "dialog-meter-rows",
            })
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .min_h_0()
            .max_h(px(292.))
            .flex()
            .flex_col()
            .gap(px(6.))
            .children(self.rows.iter().map(|row| {
                let tick_cell = match &row.tick {
                    Some(tick) => column(tick.clone()),
                    None => column(div().pl(px(9.)).text_color(rgb(MUTED)).child("0")),
                };
                let row_element = table_row()
                    .id(("dialog-event-row", row.values[0].entity_id()))
                    .track_focus(&row.focus)
                    .child(tick_cell)
                    .children(row.values.iter().cloned().map(column));
                match &row.tick {
                    Some(tick) => {
                        let id = tick.entity_id();
                        row_element.child(
                            button(("dialog-remove", id), "删除", false)
                                .w(px(52.))
                                .on_click(cx.listener(move |editor, _, window, cx| {
                                    if let Some(Dialog {
                                        form: Form::Timing { bpm, meter, .. },
                                        ..
                                    }) = &mut editor.dialog
                                    {
                                        match kind {
                                            EventKind::Bpm => bpm.remove(id, window, cx),
                                            EventKind::Meter => meter.remove(id, window, cx),
                                        }
                                        cx.notify();
                                    }
                                })),
                        )
                    }
                    None => row_element.child(
                        div()
                            .w(px(52.))
                            .flex_none()
                            .text_center()
                            .text_color(rgb(MUTED))
                            .child("初始"),
                    ),
                }
            }));
        div()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(header)
            .child(list)
    }
}

impl Form {
    fn initial_focus(&self, cx: &App) -> FocusHandle {
        match self {
            Self::Export(tool) => tool.primary_focus.clone(),
            Self::Tempo(tool) => tool.tap_button.clone(),
            Self::RepairEnd { start, .. } => start.focus_handle(cx),
            Self::Quick { bpm, .. } => bpm.focus_handle(cx),
            Self::Metadata(form) => form.fields[0].focus_handle(cx),
            Self::Timing { bpm, .. } => bpm.rows[0].values[0].focus_handle(cx),
        }
    }

    fn can_apply(&self) -> bool {
        match self {
            Self::Export(tool) => {
                tool.is_rendering()
                    || tool.can_start()
                    || matches!(tool.primary_button_label().as_str(), "完成" | "返回设置")
            }
            Self::Tempo(tool) => tool.selected().is_some() || tool.staged_count() > 0,
            _ => true,
        }
    }

    fn apply_to(
        &self,
        candidate: &mut ChartData,
        audio_end: f64,
        cx: &App,
    ) -> Result<(), InvalidInput> {
        match self {
            Self::Export(_) => {}
            Self::Tempo(tool) => tool
                .apply_tempos(candidate)
                .map_err(|message| InvalidInput {
                    field: None,
                    message,
                    row: None,
                })?,
            Self::RepairEnd { entry, start, end } => {
                let tick = number(start, cx, |v: i64| v >= 0, "起点须为非负 tick")?;
                let duration = end
                    .as_ref()
                    .map(|field| {
                        number(field, cx, |v: i64| v > tick, "终点须在起点之后").map(|v| v - tick)
                    })
                    .transpose()?;
                let tempo = candidate.tempo_map();
                if tempo.tick_to_sec(tick) >= audio_end {
                    return Err(InvalidInput::new(start, "音符起点须在曲尾之前"));
                }
                if let (Some(length), Some(field)) = (duration, end)
                    && tempo.tick_to_sec(tick + length) > audio_end
                {
                    return Err(InvalidInput::new(field, "Hold 终点超出曲尾"));
                }
                if let Some(note) = candidate.notes.iter_mut().find(|n| n.id == entry.note.id) {
                    note.start_tick = tick;
                    note.duration_ticks = duration;
                }
            }
            Self::Quick { bpm, offset } => {
                candidate.bpm_events[0].bpm = read_bpm(bpm, cx)?;
                candidate.settings.offset_ms =
                    number(offset, cx, f64::is_finite, "Offset 必须是有限的毫秒数")?;
            }
            Self::Timing { bpm, meter, .. } => {
                candidate.bpm_events = bpm.read(cx, |tick, [bpm]| {
                    Ok(BpmEvent {
                        tick,
                        bpm: read_bpm(bpm, cx)?,
                    })
                })?;
                candidate.time_signature_events = meter.read(cx, |tick, [top, bottom]| {
                    Ok(TimeSignatureEvent {
                        tick,
                        numerator: number(top, cx, |v: u32| v > 0, "拍号分子必须是正整数")?,
                        denominator: number(
                            bottom,
                            cx,
                            |v| matches!(v, 2 | 4 | 8 | 16),
                            "拍号分母须为 2、4、8 或 16",
                        )?,
                    })
                })?;
            }
            Self::Metadata(form) => {
                let meta = &mut candidate.metadata;
                let targets = [
                    &mut meta.title,
                    &mut meta.artist,
                    &mut meta.charter,
                    &mut meta.difficulty_name,
                    &mut meta.difficulty_level,
                ];
                for ((field, initial), target) in
                    form.fields.iter().zip(&form.initial_text).zip(targets)
                {
                    let text = field.read(cx).value();
                    // A single-line editor can display an imported line break as a space.
                    if text != initial {
                        text.clone_into(target);
                    }
                }
            }
        }
        Ok(())
    }
}

impl Editor {
    pub(super) fn open_dialog(
        &mut self,
        cmd: Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let chart = &self.chart;
        let form = match cmd {
            Command::RepairEnd => {
                let Some(entry) = self.index.past_end(self.audio.duration_sec).next() else {
                    return;
                };
                let duration = self.audio.duration_sec;
                let last = self.index.tempo.sec_to_tick_f64(duration);
                let tail = (last.floor() as i64).max(0);
                let step = crate::model::snap_ticks(self.snap);
                let latest_start = (last.ceil() as i64).saturating_sub(1).max(0) / step * step;
                let start = if entry.start_sec < duration {
                    entry.note.start_tick
                } else {
                    latest_start.min(
                        tail.saturating_sub(entry.note.duration_ticks.unwrap_or(0))
                            .max(0),
                    )
                };
                self.engine.pause();
                self.engine.seek(entry.start_sec);
                self.selected = [entry.note.id].into_iter().collect();
                self.tool = super::interaction::Tool::Select;
                Form::RepairEnd {
                    entry,
                    start: input(start.to_string(), cx),
                    end: entry
                        .note
                        .duration_ticks
                        .map(|_| input(tail.to_string(), cx)),
                }
            }
            Command::ExportVideo => Form::Export(Box::new(ExportTool::open(self, window, cx))),
            Command::MeasureBpm => Form::Tempo(Box::new(TempoTool::open(self, cx))),
            Command::Quick => Form::Quick {
                bpm: input(chart.bpm_events[0].bpm.to_string(), cx),
                offset: input(chart.settings.offset_ms.to_string(), cx),
            },
            Command::Timing => Form::Timing {
                active: EventKind::Bpm,
                bpm: EventTable::new(
                    EventKind::Bpm,
                    chart
                        .bpm_events
                        .iter()
                        .map(|e| (e.tick, [e.bpm.to_string()])),
                    cx,
                ),
                meter: EventTable::new(
                    EventKind::Meter,
                    chart
                        .time_signature_events
                        .iter()
                        .map(|e| (e.tick, [e.numerator.to_string(), e.denominator.to_string()])),
                    cx,
                ),
            },
            Command::Metadata => {
                let m = &chart.metadata;
                let fields = [
                    &m.title,
                    &m.artist,
                    &m.charter,
                    &m.difficulty_name,
                    &m.difficulty_level,
                ]
                .map(|s| input(s.as_str(), cx));
                let initial_text = fields.each_ref().map(|f| f.read(cx).value().to_owned());
                Form::Metadata(Box::new(MetadataForm {
                    fields,
                    initial_text,
                }))
            }
            _ => return,
        };
        form.initial_focus(cx).focus(window);
        self.dialog = Some(Dialog {
            form,
            scope: cx.focus_handle().tab_index(1),
            apply_button: cx.focus_handle().tab_stop(true),
            error: None,
        });
        cx.notify();
    }

    pub(super) fn poll_dialog_runtime(&mut self, window: &mut Window) {
        if let Some(mut dialog) = self.dialog.take() {
            if let Form::Export(tool) = &mut dialog.form {
                tool.poll_runtime(self);
                if tool.needs_animation_frame() {
                    window.request_animation_frame();
                }
            }
            self.dialog = Some(dialog);
        }
    }

    fn close_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.dialog.take() {
            Some(Dialog {
                form: Form::Tempo(tool),
                ..
            }) => {
                tool.restore(self);
            }
            Some(Dialog {
                form: Form::Export(mut tool),
                ..
            }) => {
                tool.restore(self);
            }
            _ => {}
        }
        self.focus.focus(window);
        cx.notify();
    }

    fn apply_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(
            self.dialog,
            Some(Dialog {
                form: Form::Export(_),
                ..
            })
        ) {
            self.trigger_export_primary(window, cx);
            return;
        }
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        if !dialog.form.can_apply() {
            return;
        }
        let mut candidate = (*self.chart).clone();
        if let Err(invalid) = dialog
            .form
            .apply_to(&mut candidate, self.audio.duration_sec, cx)
        {
            if let (Some((kind, index)), Form::Timing { active, bpm, meter }) =
                (invalid.row, &mut dialog.form)
            {
                *active = kind;
                match kind {
                    EventKind::Bpm => &bpm.scroll,
                    EventKind::Meter => &meter.scroll,
                }
                .scroll_to_item(index);
            }
            dialog.error = Some(invalid.message);
            if let Some(field) = invalid.field {
                cx.focus_view(&field, window);
            }
            cx.notify();
        } else if self.commit_chart(candidate, cx) {
            self.close_dialog(window, cx);
        } else if let Some(dialog) = &mut self.dialog {
            dialog.error = self.message.take();
        }
    }

    fn dialog_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dialog) = &self.dialog else { return };
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" if key.modifiers == Modifiers::default() => {
                if let Some(tool) = self.export_tool()
                    && tool.is_rendering()
                {
                    let mut dialog = self.dialog.take().unwrap();
                    if let Form::Export(tool) = &mut dialog.form {
                        tool.handle_escape(self);
                    }
                    self.dialog = Some(dialog);
                    cx.notify();
                } else {
                    self.close_dialog(window, cx);
                }
            }
            "tab" if key.modifiers.is_subset_of(&Modifiers::shift()) => {
                if key.modifiers.shift {
                    window.focus_prev();
                } else {
                    window.focus_next();
                }
                if !dialog.scope.contains_focused(window, cx) {
                    if key.modifiers.shift {
                        dialog.apply_button.focus(window);
                    } else {
                        dialog.scope.focus(window);
                        window.focus_next();
                    }
                }
                if let Form::Timing { active, bpm, meter } = &dialog.form {
                    match active {
                        EventKind::Bpm => bpm.reveal_focus(window, cx),
                        EventKind::Meter => meter.reveal_focus(window, cx),
                    }
                }
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    pub(super) fn dialog_overlay(&self, cx: &Context<Self>) -> impl IntoElement {
        let dialog = self
            .dialog
            .as_ref()
            .expect("dialog overlay requires an open dialog");
        let (title, body) = match &dialog.form {
            Form::Export(tool) => ("导出谱面确认视频", tool.render(self, cx).into_any_element()),
            Form::Tempo(tool) => ("测量 BPM", tool.render(self, cx).into_any_element()),
            Form::RepairEnd { entry, start, end } => (
                "修正曲尾音符",
                field_list()
                    .child(entry.boundary_message(self.audio.duration_sec))
                    .child(format!(
                        "原位置 tick {} – {} · 已填入建议位置",
                        entry.note.start_tick,
                        entry.note.end_tick()
                    ))
                    .child(labeled("起点 tick", start.clone()))
                    .when_some(end.clone(), |list, field| {
                        list.child(labeled("终点 tick", field))
                    })
                    .into_any_element(),
            ),
            Form::Quick { bpm, offset } => (
                "初始 BPM 与偏移",
                field_list()
                    .child(labeled("初始 BPM", bpm.clone()))
                    .child(labeled("Offset（毫秒）", offset.clone()))
                    .into_any_element(),
            ),
            Form::Timing { active, bpm, meter } => {
                let mut tabs = div().flex().items_center().flex_none().gap(px(4.));
                for (kind, id) in [
                    (EventKind::Bpm, "dialog-bpm-tab"),
                    (EventKind::Meter, "dialog-meter-tab"),
                ] {
                    tabs = tabs.child(button(id, kind.label(), *active == kind).on_click(
                        cx.listener(move |view, _, _, cx| {
                            if let Some(Dialog {
                                form: Form::Timing { active, .. },
                                ..
                            }) = &mut view.dialog
                            {
                                *active = kind;
                                cx.notify();
                            }
                        }),
                    ));
                }
                let add = button("dialog-add-event", "添加事件", false).on_click(cx.listener(
                    |view, _, window, cx| {
                        if let Some(Dialog {
                            form: Form::Timing { active, bpm, meter },
                            ..
                        }) = &mut view.dialog
                        {
                            match active {
                                EventKind::Bpm => bpm.append(window, cx),
                                EventKind::Meter => meter.append(window, cx),
                            }
                            cx.notify();
                        }
                    },
                ));
                let table = match active {
                    EventKind::Bpm => bpm.render(["BPM"], cx),
                    EventKind::Meter => meter.render(["分子", "分母"], cx),
                };
                (
                    "变速与拍号",
                    div()
                        .flex()
                        .flex_col()
                        .min_h_0()
                        .p(px(16.))
                        .gap(px(12.))
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .justify_between()
                                .items_center()
                                .child(tabs)
                                .child(add),
                        )
                        .child(table)
                        .into_any_element(),
                )
            }
            Form::Metadata(form) => {
                let labels = ["曲名", "曲师", "谱师", "难度名称", "难度等级"];
                let body = field_list()
                    .children(
                        labels
                            .into_iter()
                            .zip(&form.fields)
                            .map(|(label, field)| labeled(label, field.clone())),
                    )
                    .child(labeled(
                        "音频文件（只读）",
                        div()
                            .truncate()
                            .text_color(rgb(MUTED))
                            .child(self.chart.metadata.audio_filename.clone()),
                    ));
                ("谱面元数据", body.into_any_element())
            }
        };
        let is_export = matches!(dialog.form, Form::Export(_));
        let export_rendering = matches!(&dialog.form, Form::Export(tool) if tool.is_rendering());
        let can_apply = dialog.form.can_apply();
        let cancel_label = if is_export { "关闭" } else { "取消" };
        let cancel = button("dialog-cancel", cancel_label, false)
            .when(!can_apply, |b| b.track_focus(&dialog.apply_button))
            .on_click(cx.listener(|editor, _, window, cx| editor.close_dialog(window, cx)));
        let apply_label = match &dialog.form {
            Form::Export(tool) => tool.primary_button_label(),
            Form::Tempo(tool) if tool.staged_count() > 0 => {
                format!("写入 {} 个变速点", tool.staged_count())
            }
            Form::Tempo(tool) => tool.selected().map_or_else(
                || "设为初始 BPM".to_owned(),
                |bpm| format!("设为初始 BPM · {bpm:.1}"),
            ),
            _ => "应用更改".to_owned(),
        };
        let apply = button("dialog-apply", apply_label, true)
            .when(can_apply, |b| {
                b.track_focus(&dialog.apply_button)
                    .on_click(cx.listener(|editor, _, window, cx| editor.apply_dialog(window, cx)))
            })
            .when(!can_apply, |b| {
                b.tab_stop(false).opacity(0.45).cursor_default()
            });
        let panel = div()
            .w_full()
            .max_w(px(if is_export { 920. } else { 504. }))
            .when(is_export, |p| p.h(px(692.)))
            .max_h(relative(1.))
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(8.))
            .border_1()
            .border_color(rgb(0x414B5C))
            .bg(rgb(PANEL))
            .shadow_lg()
            .text_size(px(13.))
            .text_color(rgb(TEXT))
            .child(
                div()
                    .flex_none()
                    .px(px(16.))
                    .py(px(12.))
                    .border_b_1()
                    .border_color(rgb(DIVIDER))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(title),
                    )
                    .when(is_export, |header| {
                        header.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(MUTED))
                                .child("Space 试播 · I/O 设入出点 · Esc 关闭/取消"),
                        )
                    }),
            )
            .child(body)
            .when_some(dialog.error.clone(), |panel, error| {
                panel.child(
                    div()
                        .flex_none()
                        .px(px(16.))
                        .pb(px(10.))
                        .text_color(rgb(0xFCA5A5))
                        .child(error),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_none()
                    .justify_end()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(10.))
                    .border_t_1()
                    .border_color(rgb(DIVIDER))
                    .when(!export_rendering, |footer| footer.child(cancel))
                    .child(apply),
            );
        div()
            .id("dialog-overlay")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .p(px(16.))
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x080B12B8))
            .occlude()
            .track_focus(&dialog.scope)
            .tab_index(1)
            .tab_stop(false)
            .tab_group()
            .key_context("ArcadeDialog")
            .when(matches!(dialog.form, Form::Export(_)), |overlay| {
                overlay
                    .capture_key_down(cx.listener(Self::capture_export_key))
                    .capture_key_up(|event, window, cx| {
                        if event.keystroke.key == "space"
                            && event.keystroke.modifiers == Modifiers::none()
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
            })
            .when(matches!(dialog.form, Form::Tempo(_)), |overlay| {
                overlay
                    .capture_key_down(cx.listener(Self::capture_tap))
                    .capture_key_up(|event, window, cx| {
                        if event.keystroke.key == "space"
                            && event.keystroke.modifiers == Modifiers::none()
                        {
                            window.prevent_default();
                            cx.stop_propagation();
                        }
                    })
            })
            .on_key_down(cx.listener(Self::dialog_key))
            .child(panel)
    }
}

fn button(
    id: impl Into<ElementId>,
    label: impl Into<gpui::SharedString>,
    selected: bool,
) -> Stateful<Div> {
    let id = id.into();
    div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .tab_index(0)
        .flex()
        .flex_none()
        .h(px(30.))
        .px(px(10.))
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .bg(rgb(if selected { 0x223D4A } else { 0x242935 }))
        .border_color(rgb(if selected { 0x42738A } else { 0x414B5C }))
        .text_color(rgb(if selected { 0xBAE6FD } else { TEXT }))
        .hover(move |s| s.bg(rgb(if selected { 0x2C4B59 } else { 0x303746 })))
        .active(|s| s.bg(rgb(0x3B4557)))
        .focus(|s| s.border_color(rgb(ACCENT)))
        .cursor_pointer()
        .child(label.into())
}

fn field_list() -> Stateful<Div> {
    div()
        .id("dialog-fields")
        .overflow_y_scroll()
        .min_h_0()
        .flex()
        .flex_col()
        .gap(px(10.))
        .p(px(16.))
}

fn labeled(label: &'static str, field: impl IntoElement) -> Div {
    table_row()
        .child(
            div()
                .w(px(116.))
                .flex_none()
                .text_color(rgb(MUTED))
                .child(label),
        )
        .child(column(field))
}

fn table_row() -> Div {
    div().flex().items_center().flex_none().w_full().gap(px(8.))
}

fn column(content: impl IntoElement) -> Div {
    div().min_w_0().flex_1().child(content)
}

#[cfg(test)]
mod tests {
    use super::{Command, Editor, Form};
    use crate::{
        audio::Engine,
        model::{BpmEvent, ChartData, TimeSignatureEvent},
        ui::register_keys,
    };
    use gpui::{
        Entity, Focusable, KeyUpEvent, Keystroke, Modifiers, ScrollDelta, ScrollWheelEvent,
        TestAppContext, VisualTestContext, point, px, size,
    };

    fn editor(
        cx: &mut TestAppContext,
        prepare: impl FnOnce(&mut ChartData),
    ) -> (Entity<Editor>, &mut VisualTestContext) {
        cx.update(register_keys);
        let (mut project, audio) = Editor::demo_song().unwrap();
        prepare(&mut project.chart);
        let engine = Engine::without_device(audio.clone(), &project.chart);
        let (view, cx) =
            cx.add_window_view(|w, cx| Editor::with_engine(project, audio, engine, w, cx));
        cx.simulate_resize(size(px(740.), px(450.)));
        cx.run_until_parked();
        (view, cx)
    }

    fn click(cx: &mut VisualTestContext, id: &'static str) {
        let bounds = cx.debug_bounds(id).expect("dialog button is visible");
        cx.simulate_click(bounds.center(), Modifiers::none());
    }

    fn replace(cx: &mut VisualTestContext, value: &str) {
        cx.simulate_keystrokes("secondary-a");
        cx.simulate_input(value);
    }

    #[gpui::test]
    fn measure_tempo_keyboard_analysis_apply_and_undo(cx: &mut TestAppContext) {
        let (view, cx) = editor(cx, |chart| {
            chart.bpm_events[0].bpm = 97.;
            chart.bpm_events.push(BpmEvent {
                tick: 960,
                bpm: 164.,
            });
        });
        let original = view.read_with(cx, |v, _| {
            v.engine.seek(2.);
            v.chart.clone()
        });
        cx.simulate_resize(size(px(1320.), px(760.)));
        click(cx, "measure-bpm");
        cx.simulate_keystrokes("space");
        click(cx, "dialog-apply");
        assert!(view.read_with(cx, |v, _| !v.dialog.as_ref().unwrap().form.can_apply()));
        let keystroke = Keystroke::parse("space").unwrap();
        cx.simulate_event(gpui::KeyDownEvent {
            keystroke: keystroke.clone(),
            is_held: true,
        });
        cx.simulate_event(KeyUpEvent { keystroke });
        assert!(view.read_with(cx, |v, _| !v.dialog.as_ref().unwrap().form.can_apply()));
        cx.simulate_keystrokes("space");
        assert!(view.read_with(cx, |v, _| v.dialog.as_ref().unwrap().form.can_apply()));
        click(cx, "bpm-reset");
        click(cx, "bpm-analyze");
        cx.run_until_parked();
        assert!(cx.debug_bounds("bpm-section-0").is_some());
        let selected = view.read_with(cx, |v, _| {
            let Form::Tempo(tool) = &v.dialog.as_ref().unwrap().form else {
                unreachable!()
            };
            assert_eq!(v.chart, original);
            tool.selected().unwrap()
        });
        assert!((selected - 120.).abs() < 0.6);
        click(cx, "dialog-apply");
        cx.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.dialog.is_none() && v.focus.is_focused(w));
            assert_eq!(v.chart.bpm_events[0].bpm, selected);
            assert_eq!(v.chart.bpm_events[1], original.bpm_events[1]);
            assert_eq!(v.engine.time(), 2.);
        });
        cx.dispatch_action(Command::Undo);
        assert!(view.read_with(cx, |v, _| v.chart == original));
        cx.dispatch_action(Command::MeasureBpm);
        cx.simulate_keystrokes("space space escape");
        assert!(view.read_with(cx, |v, _| v.dialog.is_none() && v.chart == original));
    }

    #[gpui::test]
    fn quick_rejects_invalid_values_then_commits_one_undo_step(cx: &mut TestAppContext) {
        let (view, cx) = editor(cx, |chart| {
            chart.bpm_events.push(BpmEvent {
                tick: 500,
                bpm: 90.,
            })
        });
        let original = view.read_with(cx, |v, _| v.chart.clone());
        cx.dispatch_action(Command::Quick);
        replace(cx, "0");
        cx.simulate_keystrokes("tab");
        replace(cx, "NaN");
        click(cx, "dialog-apply");
        cx.update(|w, cx| {
            let v = view.read(cx);
            let dialog = v.dialog.as_ref().unwrap();
            let Form::Quick { bpm, offset } = &dialog.form else {
                unreachable!()
            };
            assert!(bpm.focus_handle(cx).is_focused(w));
            assert_eq!(offset.read(cx).value(), "NaN");
            assert!(dialog.error.as_ref().unwrap().contains("BPM"));
            assert_eq!(v.chart, original);
            assert!(!v.history.can_undo());
        });
        replace(cx, "137.125");
        click(cx, "dialog-apply");
        assert!(view.read_with(cx, |v, _| {
            v.dialog
                .as_ref()
                .unwrap()
                .error
                .as_ref()
                .unwrap()
                .contains("Offset")
        }));
        replace(cx, "-42.375");
        click(cx, "dialog-apply");
        cx.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.dialog.is_none() && v.focus.is_focused(w));
            assert_eq!(v.chart.settings.offset_ms, -42.375);
            assert_eq!(v.chart.bpm_events[0].bpm, 137.125);
            assert_eq!(v.chart.bpm_events[1], original.bpm_events[1]);
        });
        cx.dispatch_action(Command::Undo);
        assert!(view.read_with(cx, |v, _| v.chart == original && !v.history.can_undo()));
    }

    #[gpui::test]
    fn metadata_supports_chinese_and_keeps_focus_inside_until_dismissed(cx: &mut TestAppContext) {
        let (view, cx) = editor(cx, |c| c.metadata.artist = "A\r\nB".into());
        let original = view.read_with(cx, |v, _| v.chart.clone());
        cx.dispatch_action(Command::Metadata);
        cx.simulate_keystrokes("shift-tab");
        cx.update(|w, cx| {
            assert!(
                view.read(cx)
                    .dialog
                    .as_ref()
                    .unwrap()
                    .apply_button
                    .is_focused(w)
            )
        });
        cx.simulate_keystrokes("tab");
        cx.update(|w, cx| {
            assert!(
                view.read(cx)
                    .dialog
                    .as_ref()
                    .unwrap()
                    .form
                    .initial_focus(cx)
                    .is_focused(w)
            )
        });
        replace(cx, "海上月");
        cx.simulate_keystrokes("tab tab");
        replace(cx, "谱师甲");
        cx.simulate_keystrokes("tab");
        replace(cx, "挑战");
        cx.simulate_keystrokes("tab");
        replace(cx, "12.5+");
        click(cx, "dialog-apply");
        let saved = view.read_with(cx, |v, _| v.chart.clone());
        assert_eq!(saved.metadata.title, "海上月");
        assert_eq!(saved.metadata.charter, "谱师甲");
        assert_eq!(saved.metadata.difficulty_name, "挑战");
        assert_eq!(saved.metadata.difficulty_level, "12.5+");
        assert_eq!(saved.metadata.artist, original.metadata.artist);
        assert_eq!(
            saved.metadata.audio_filename,
            original.metadata.audio_filename
        );
        cx.dispatch_action(Command::Metadata);
        replace(cx, "临时草稿");
        let slider = view.read_with(cx, |v, _| v.seek_bounds.get());
        cx.simulate_click(slider.center(), Modifiers::none());
        assert_eq!(view.read_with(cx, |v, _| v.engine.time()), 0.);
        cx.simulate_keystrokes("escape");
        cx.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.dialog.is_none() && v.focus.is_focused(w));
            assert_eq!(v.chart, saved);
        });
        cx.dispatch_action(Command::Quick);
        replace(cx, "1");
        click(cx, "dialog-cancel");
        cx.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.dialog.is_none() && v.focus.is_focused(w));
            assert_eq!(v.chart, saved);
        });
    }

    #[gpui::test]
    fn timing_validates_both_tabs_and_sorts_edits_in_a_single_commit(cx: &mut TestAppContext) {
        let (view, cx) = editor(cx, |c| {
            c.bpm_events.push(BpmEvent {
                tick: 1920,
                bpm: 144.,
            });
            c.time_signature_events.push(TimeSignatureEvent {
                tick: 7680,
                numerator: 3,
                denominator: 4,
            });
        });
        let original = view.read_with(cx, |v, _| v.chart.clone());
        cx.dispatch_action(Command::Timing);
        click(cx, "dialog-add-event");
        cx.simulate_input("-1");
        cx.simulate_keystrokes("tab");
        replace(cx, "96.5");
        click(cx, "dialog-meter-tab");
        click(cx, "dialog-add-event");
        cx.simulate_input("960");
        cx.simulate_keystrokes("tab");
        replace(cx, "0");
        cx.simulate_keystrokes("tab");
        replace(cx, "3");
        for (expected, correction) in [
            ("非负整数", "0.5"),
            ("非负整数", "0"),
            ("已有事件", "1920"),
            ("已有事件", "960"),
            ("分子", "6"),
            ("分母", "8"),
        ] {
            click(cx, "dialog-apply");
            view.read_with(cx, |v, _| {
                assert_eq!(v.chart, original);
                assert!(!v.history.can_undo());
                let error = v.dialog.as_ref().unwrap().error.as_deref().unwrap();
                assert!(error.contains(expected), "{error}");
            });
            replace(cx, correction);
        }
        click(cx, "dialog-apply");
        view.read_with(cx, |v, _| {
            assert!(v.dialog.is_none());
            assert_eq!(
                v.chart.bpm_events,
                [
                    original.bpm_events[0],
                    BpmEvent {
                        tick: 960,
                        bpm: 96.5
                    },
                    original.bpm_events[1]
                ]
            );
            assert_eq!(
                v.chart.time_signature_events,
                [
                    original.time_signature_events[0],
                    TimeSignatureEvent {
                        tick: 960,
                        numerator: 6,
                        denominator: 8
                    },
                    original.time_signature_events[1]
                ]
            );
        });
        cx.dispatch_action(Command::Undo);
        assert!(view.read_with(cx, |v, _| v.chart == original));
    }

    #[gpui::test]
    fn long_event_table_scrolls_and_removing_a_row_preserves_other_inputs(cx: &mut TestAppContext) {
        let (view, cx) = editor(cx, |c| {
            c.bpm_events
                .extend((1..32).map(|tick| BpmEvent { tick, bpm: 100. }))
        });
        cx.dispatch_action(Command::Timing);
        let (scroll, first_input) = view.read_with(cx, |v, _| {
            let Form::Timing { bpm, .. } = &v.dialog.as_ref().unwrap().form else {
                unreachable!()
            };
            assert!(bpm.rows[0].tick.is_none());
            (bpm.scroll.clone(), bpm.rows[0].values[0].entity_id())
        });
        assert!(scroll.max_offset().height > px(0.));
        cx.simulate_keystrokes(&["tab"; 40].join(" "));
        assert!(scroll.top_item() > 0);
        let before_wheel = scroll.offset().y;
        cx.simulate_event(ScrollWheelEvent {
            position: scroll.bounds().center(),
            delta: ScrollDelta::Pixels(point(px(0.), px(-160.))),
            ..Default::default()
        });
        assert!(scroll.offset().y < before_wheel);
        click(cx, "dialog-add-event");
        assert_eq!(scroll.offset().y, -scroll.max_offset().height);
        cx.simulate_keystrokes("tab tab");
        cx.simulate_event(KeyUpEvent {
            keystroke: Keystroke::parse("enter").unwrap(),
        });
        view.read_with(cx, |v, _| {
            let Form::Timing { bpm, .. } = &v.dialog.as_ref().unwrap().form else {
                unreachable!()
            };
            assert_eq!(bpm.rows.len(), 32);
            assert_eq!(bpm.rows[0].values[0].entity_id(), first_input);
        });
        click(cx, "dialog-apply");
        assert!(view.read_with(cx, |v, _| v.dialog.is_none() && !v.history.can_undo()));
    }

    #[gpui::test]
    fn export_video_dialog_preserves_chart_and_supports_presets_mark_in_out_and_step(
        cx: &mut TestAppContext,
    ) {
        let (view, cx) = editor(cx, |_| {});
        let original = view.read_with(cx, |v, _| {
            v.engine.seek(2.5);
            v.chart.clone()
        });
        cx.simulate_resize(size(px(1320.), px(760.)));
        cx.run_until_parked();
        click(cx, "export-video");
        cx.run_until_parked();

        assert!(view.read_with(cx, |v, _| matches!(
            v.dialog,
            Some(super::Dialog {
                form: Form::Export(_),
                ..
            })
        )));

        // Switch presets, toggle HUD, step preview, and mark In / Out without mutating chart.
        click(cx, "export-preset-4"); // 9:16 vertical
        click(cx, "export-preset-0"); // back to 1080p 60fps
        click(cx, "export-toggle-hud");
        click(cx, "export-toggle-hud");
        click(cx, "export-step-next-s");
        click(cx, "export-mark-in");
        click(cx, "export-step-next-s");
        click(cx, "export-mark-out");
        click(cx, "export-speed-down");

        // Escape closes the dialog and restores original playhead & unmodified chart.
        cx.simulate_keystrokes("escape");
        cx.update(|w, cx| {
            let v = view.read(cx);
            assert!(v.dialog.is_none() && v.focus.is_focused(w));
            assert_eq!(v.chart, original);
            assert!(!v.files.dirty);
            assert!(!v.history.can_undo());
            assert!((v.engine.time() - 2.5).abs() < 1e-6);
        });
    }
}
