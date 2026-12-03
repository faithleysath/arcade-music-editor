use super::{ACCENT, DIVIDER, Dialog, Editor, Form, MUTED, TEXT, button, input};
use crate::{
    export::{
        ACCENT_HEX, BG_HEX, CARD_BG_HEX, CARD_BORDER_HEX, ComboIndex, ExportConfig, ExportFormat,
        ExportOutcome, ExportPreset, ExportProgress, ExportRange, FfmpegInfo, FrameLayout,
        FrameOrientation, HudSnapshot, MUTED_HEX, QualityPreset, ResolvedTimeline, SUBTLE_HEX,
        WHITE_HEX, accent_for_keys, detect_ffmpeg, export_video, ffmpeg_install_hint, format_bpm,
        format_bytes, format_timecode, open_media_file, probe_ffmpeg, reveal_in_file_manager,
        suggested_export_name,
    },
    ui::{
        field::Field,
        paint::{Painter, ink},
        preview_canvas::paint_stage,
    },
};
use gpui::{
    App, Bounds, Context, Div, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point, ScrollHandle, Window, canvas, div,
    fill, point, prelude::*, px, rgb, size,
};
use rfd::AsyncFileDialog;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    rc::Rc,
    sync::Arc,
    thread,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum RangeMode {
    Full,
    Loop,
    Custom,
}

#[derive(Clone, Debug)]
enum FfmpegProbe {
    Checking,
    Found(FfmpegInfo),
    Missing,
}

enum ExportRun {
    Configuring,
    Rendering {
        progress: Arc<ExportProgress>,
        output_path: PathBuf,
        timeline: ResolvedTimeline,
    },
    Done(ExportOutcome),
}

pub(super) struct ExportTool {
    pub(super) primary_focus: FocusHandle,
    original_time: f64,
    was_playing: bool,
    config: ExportConfig,
    range_mode: RangeMode,
    loop_range: Option<(f64, f64)>,
    custom_start: Entity<Field>,
    custom_end: Entity<Field>,
    output_path: Option<PathBuf>,
    ffmpeg: FfmpegProbe,
    preview_sec: f64,
    preview_playing: bool,
    scrub_bounds: Rc<Cell<Bounds<Pixels>>>,
    scrubbing: bool,
    picking_file: bool,
    settings_scroll: ScrollHandle,
    run: ExportRun,
}

impl Drop for ExportTool {
    fn drop(&mut self) {
        if let ExportRun::Rendering { progress, .. } = &self.run {
            progress.cancel();
        }
    }
}

impl ExportTool {
    pub(super) fn open(editor: &Editor, window: &mut Window, cx: &mut Context<Editor>) -> Self {
        let original_time = editor.engine.time();
        let was_playing = editor.engine.is_playing();
        editor.engine.pause();
        editor.engine.set_loop(None);
        editor.engine.set_rate(1.0);

        let mut config = ExportConfig::for_chart(&editor.chart);
        config.include_hitsound = editor.hitsound;
        config.include_metronome = editor.metronome;

        let loop_range = editor.loop_points[0]
            .zip(editor.loop_points[1])
            .filter(|(a, b)| b > a);
        let range_mode = if editor.loop_enabled && loop_range.is_some() {
            if let Some((a, b)) = loop_range {
                config.range = ExportRange::LoopRegion(a, b);
            }
            RangeMode::Loop
        } else {
            RangeMode::Full
        };

        let (init_start, init_end) = loop_range.unwrap_or((0.0, editor.audio.duration_sec));
        let custom_start = input(format_sec_input(init_start), cx);
        let custom_end = input(format_sec_input(init_end), cx);

        let preview_sec = original_time.clamp(0.0, editor.audio.duration_sec);
        let tool = Self {
            primary_focus: cx.focus_handle().tab_stop(true),
            original_time,
            was_playing,
            config,
            range_mode,
            loop_range,
            custom_start,
            custom_end,
            output_path: None,
            ffmpeg: FfmpegProbe::Checking,
            preview_sec,
            preview_playing: false,
            scrub_bounds: Default::default(),
            scrubbing: false,
            picking_file: false,
            settings_scroll: ScrollHandle::new(),
            run: ExportRun::Configuring,
        };

        // Probe FFmpeg asynchronously so opening the export modal never blocks the UI thread.
        cx.spawn_in(window, async move |view, cx| {
            let detected = cx.background_spawn(async { detect_ffmpeg(None) }).await;
            let _ = view.update(cx, |editor, cx| {
                if let Some(tool) = editor.export_tool() {
                    if let Some(info) = detected {
                        tool.config.ffmpeg_path = Some(info.path.clone());
                        tool.ffmpeg = FfmpegProbe::Found(info);
                    } else {
                        tool.ffmpeg = FfmpegProbe::Missing;
                    }
                    cx.notify();
                }
            });
        })
        .detach();

        tool
    }

    pub(super) fn restore(&mut self, editor: &Editor) {
        if let ExportRun::Rendering { progress, .. } = &self.run {
            progress.cancel();
        }
        self.preview_playing = false;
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

    pub(super) fn is_rendering(&self) -> bool {
        matches!(self.run, ExportRun::Rendering { .. })
    }

    pub(super) fn needs_animation_frame(&self) -> bool {
        self.preview_playing || self.is_rendering()
    }

    pub(super) fn poll_runtime(&mut self, editor: &Editor) {
        if self.preview_playing {
            let now = editor.engine.time();
            self.preview_sec = now;
            if !editor.engine.is_playing() {
                self.preview_playing = false;
            }
        }
        if let ExportRun::Rendering {
            progress, timeline, ..
        } = &self.run
        {
            let done = progress.completed_frames();
            if done > 0 {
                self.preview_sec = timeline.frame_time(done.saturating_sub(1));
            }
            if let Some(outcome) = progress.outcome() {
                self.run = ExportRun::Done(outcome);
            }
        }
    }

    pub(super) fn handle_escape(&mut self, editor: &Editor) -> bool {
        if let ExportRun::Rendering { progress, .. } = &self.run {
            progress.cancel();
            return true;
        }
        let _ = editor;
        false
    }

    pub(super) fn can_start(&self) -> bool {
        if !matches!(self.run, ExportRun::Configuring) || self.picking_file {
            return false;
        }
        if self.config.format.requires_ffmpeg() {
            matches!(self.ffmpeg, FfmpegProbe::Found(_))
        } else {
            true
        }
    }

    pub(super) fn primary_button_label(&self) -> String {
        match &self.run {
            ExportRun::Configuring => {
                if self.picking_file {
                    "选择路径中…".into()
                } else if self.output_path.is_some() {
                    "开始导出".into()
                } else {
                    "选择位置并导出".into()
                }
            }
            ExportRun::Rendering { progress, .. } => {
                if progress.is_cancelled() {
                    "正在取消…".into()
                } else {
                    "取消导出".into()
                }
            }
            ExportRun::Done(ExportOutcome::Completed(_)) => "完成".into(),
            ExportRun::Done(_) => "返回设置".into(),
        }
    }

    fn effective_config(&self, duration: f64, cx: &App) -> Result<ExportConfig, String> {
        let mut cfg = self.config.clone();
        cfg.range = match self.range_mode {
            RangeMode::Full => ExportRange::FullSong,
            RangeMode::Loop => match self.loop_range {
                Some((a, b)) => ExportRange::LoopRegion(a, b),
                None => ExportRange::FullSong,
            },
            RangeMode::Custom => {
                let start = parse_time_input(self.custom_start.read(cx).value())
                    .ok_or_else(|| "自定义入点格式无效（请输入秒数或 mm:ss.sss）".to_owned())?;
                let end = parse_time_input(self.custom_end.read(cx).value())
                    .ok_or_else(|| "自定义出点格式无效（请输入秒数或 mm:ss.sss）".to_owned())?;
                if start < 0.0 || start >= duration {
                    return Err("自定义入点须在音频时长范围内".into());
                }
                if end <= start {
                    return Err("自定义出点必须晚于入点".into());
                }
                ExportRange::Custom {
                    start_sec: start,
                    end_sec: end.min(duration),
                }
            }
        };
        cfg.validate(duration).map_err(|e| e.to_string())?;
        Ok(cfg)
    }

    fn resolved_timeline_or_fallback(
        &self,
        editor: &Editor,
        cx: &App,
    ) -> (ExportConfig, ResolvedTimeline) {
        let duration = editor.audio.duration_sec;
        let cfg = self
            .effective_config(duration, cx)
            .unwrap_or_else(|_| self.config.clone());
        let timeline = cfg
            .resolve_timeline(&editor.chart, duration)
            .unwrap_or_else(|_| {
                let mut fallback = ExportConfig::for_chart(&editor.chart);
                fallback.width = cfg.width;
                fallback.height = cfg.height;
                fallback.fps = cfg.fps;
                fallback.format = cfg.format;
                fallback.quality = cfg.quality;
                fallback.note_speed = cfg.note_speed;
                fallback.show_hud = cfg.show_hud;
                fallback
                    .resolve_timeline(&editor.chart, duration)
                    .expect("full-song fallback timeline is valid")
            });
        (cfg, timeline)
    }

    fn sync_output_extension(&mut self) {
        let Some(path) = self.output_path.take() else {
            return;
        };
        let next = match self.config.format {
            ExportFormat::PngSequenceWav => path.with_extension(""),
            fmt => path.with_extension(fmt.extension()),
        };
        self.output_path = Some(next);
    }

    fn mark_in(&mut self, duration: f64, cx: &mut Context<Editor>) {
        if self.is_rendering() {
            return;
        }
        let at = self.preview_sec.clamp(0.0, (duration - 0.05).max(0.0));
        let cur_end = parse_time_input(self.custom_end.read(cx).value())
            .filter(|&e| e > at && e <= duration)
            .unwrap_or(duration);
        self.range_mode = RangeMode::Custom;
        self.custom_start
            .update(cx, |f, cx| f.set_value(format_sec_input(at), cx));
        self.custom_end
            .update(cx, |f, cx| f.set_value(format_sec_input(cur_end), cx));
    }

    fn mark_out(&mut self, duration: f64, cx: &mut Context<Editor>) {
        if self.is_rendering() {
            return;
        }
        let at = self.preview_sec.clamp(0.05_f64.min(duration), duration);
        let cur_start = parse_time_input(self.custom_start.read(cx).value())
            .filter(|&s| s >= 0.0 && s < at)
            .unwrap_or(0.0);
        self.range_mode = RangeMode::Custom;
        self.custom_start
            .update(cx, |f, cx| f.set_value(format_sec_input(cur_start), cx));
        self.custom_end
            .update(cx, |f, cx| f.set_value(format_sec_input(at), cx));
    }

    pub(super) fn render(&self, editor: &Editor, cx: &Context<Editor>) -> Div {
        let (cfg, timeline) = self.resolved_timeline_or_fallback(editor, cx);
        let is_rendering = self.is_rendering();
        let left = self.render_monitor_column(editor, &cfg, &timeline, is_rendering, cx);
        let right = match &self.run {
            ExportRun::Configuring => self
                .render_settings_column(editor, &cfg, cx)
                .into_any_element(),
            ExportRun::Rendering {
                progress,
                output_path,
                timeline,
            } => self
                .render_progress_column(progress, output_path, timeline)
                .into_any_element(),
            ExportRun::Done(outcome) => self.render_done_column(outcome, cx).into_any_element(),
        };

        div()
            .flex()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_mouse_move(cx.listener(|editor, e: &MouseMoveEvent, _, cx| {
                let duration = editor.audio.duration_sec;
                let mut seek_to = None;
                let mut changed = false;
                if let Some(tool) = editor.export_tool()
                    && tool.scrubbing
                {
                    changed = true;
                    if e.pressed_button != Some(MouseButton::Left) {
                        tool.scrubbing = false;
                    } else {
                        let bounds = tool.scrub_bounds.get();
                        let width = f32::from(bounds.size.width);
                        if width > 0.0 {
                            let frac =
                                (f32::from(e.position.x - bounds.left()) / width).clamp(0.0, 1.0);
                            tool.preview_sec = f64::from(frac) * duration;
                            if tool.preview_playing {
                                seek_to = Some(tool.preview_sec);
                            }
                        }
                    }
                }
                if let Some(sec) = seek_to {
                    editor.engine.seek(sec);
                }
                if changed {
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, _, _, cx| {
                    if let Some(tool) = editor.export_tool()
                        && tool.scrubbing
                    {
                        tool.scrubbing = false;
                        cx.notify();
                    }
                }),
            )
            .child(left)
            .child(div().w(px(1.)).h_full().flex_none().bg(rgb(DIVIDER)))
            .child(right)
    }

    fn render_monitor_column(
        &self,
        editor: &Editor,
        cfg: &ExportConfig,
        timeline: &ResolvedTimeline,
        is_rendering: bool,
        cx: &Context<Editor>,
    ) -> Div {
        let now = self.preview_sec;
        let finish_at = timeline
            .is_finished_at(now)
            .then_some(timeline.song_end_sec);
        let chart = Arc::clone(&editor.chart);
        let index = Arc::clone(&editor.index);
        let combo = Arc::new(ComboIndex::new(
            &chart,
            timeline.song_start_sec,
            timeline.song_end_sec,
        ));
        let target_w = cfg.width as f32;
        let target_h = cfg.height as f32;
        let speed = cfg.note_speed;
        let show_hud = cfg.show_hud;
        let song_start = timeline.song_start_sec;
        let song_end = timeline.song_end_sec;

        let monitor_canvas = canvas(
            |_, _, _| (),
            move |bounds, (), window, cx| {
                let mut p = Painter::new(bounds, window, cx);
                let bw = f32::from(bounds.size.width);
                let bh = f32::from(bounds.size.height);
                if bw <= 4.0 || bh <= 4.0 {
                    return;
                }
                // Cinema letterbox viewport
                p.rect(
                    [0.0, 0.0, bw, bh],
                    4.0,
                    ink(0x06080C, 1.0),
                    1.0,
                    ink(0x232836, 1.0),
                );

                let pad = 8.0;
                let avail_w = (bw - pad * 2.0).max(1.0);
                let avail_h = (bh - pad * 2.0).max(1.0);
                let aspect = target_w / target_h.max(1.0);
                let (fw, fh) = if avail_w / avail_h > aspect {
                    (avail_h * aspect, avail_h)
                } else {
                    (avail_w, avail_w / aspect)
                };
                let fx = (bw - fw) * 0.5;
                let fy = (bh - fh) * 0.5;

                // Frame background + subtle border
                p.rect(
                    [fx, fy, fw, fh],
                    2.0,
                    ink(BG_HEX, 1.0),
                    1.0,
                    ink(0x343C4F, 0.9),
                );

                let layout = FrameLayout::compute(fw, fh, chart.settings.key_count, show_hud);
                let stage_center = [fx + layout.stage_center[0], fy + layout.stage_center[1]];
                paint_stage(
                    &mut p,
                    stage_center,
                    layout.judge,
                    &index,
                    chart.settings.key_count,
                    speed,
                    now,
                    finish_at,
                );

                if show_hud {
                    let hud =
                        HudSnapshot::at(&chart, &index, &combo, speed, now, song_start, song_end);
                    paint_monitor_hud(&mut p, [fx, fy], &layout, &hud, chart.settings.key_count);
                }
            },
        )
        .size_full();

        let duration = editor.audio.duration_sec.max(1e-6);
        let scrub_bounds = self.scrub_bounds.clone();
        let playhead_frac = (now / duration).clamp(0.0, 1.0) as f32;
        let in_frac = (timeline.song_start_sec / duration).clamp(0.0, 1.0) as f32;
        let out_frac = (timeline.song_end_sec / duration).clamp(0.0, 1.0) as f32;

        let scrubber = canvas(
            move |bounds, _, _| scrub_bounds.set(bounds),
            move |bounds, (), window, _| {
                let y = bounds.center().y;
                let left = bounds.left();
                let w = bounds.size.width;
                let rail = Bounds::new(point(left, y - px(2.5)), size(w, px(5.0)));
                window.paint_quad(fill(rail, rgb(0x2B3344)).corner_radii(px(2.5)));

                // Highlighted export range work-area bar (Premiere Pro style)
                let rx = left + w * in_frac;
                let rw = (w * (out_frac - in_frac)).max(px(2.0));
                let range_bar = Bounds::new(point(rx, y - px(2.5)), size(rw, px(5.0)));
                window.paint_quad(fill(range_bar, rgb(0x387899)).corner_radii(px(2.5)));

                // In / Out gold bracket ticks
                for edge in [in_frac, out_frac] {
                    let mx = left + w * edge;
                    window.paint_quad(fill(
                        Bounds::centered_at(point(mx, y), size(px(2.0), px(14.0))),
                        rgb(0xFACC75),
                    ));
                }

                // Playhead indicator
                let px_x = left + w * playhead_frac;
                let thumb = Bounds::centered_at(point(px_x, y), size(px(9.0), px(9.0)));
                window.paint_quad(fill(thumb, rgb(ACCENT)).corner_radii(px(4.5)));
            },
        )
        .size_full();

        let frame_num = ((now - timeline.video_start_sec) * f64::from(timeline.fps))
            .round()
            .clamp(0.0, timeline.total_frames as f64) as u64;
        let step_frame = 1.0 / f64::from(cfg.fps);
        let est_size = format_bytes(cfg.estimate_size_bytes(timeline));

        let range_buttons = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                small_btn(
                    "export-range-full",
                    "全曲",
                    self.range_mode == RangeMode::Full,
                    !is_rendering,
                )
                .when(!is_rendering, |b| {
                    b.on_click(cx.listener(|editor, _, _, cx| {
                        if let Some(tool) = editor.export_tool() {
                            tool.range_mode = RangeMode::Full;
                            cx.notify();
                        }
                    }))
                }),
            )
            .when_some(self.loop_range, |row, (a, b)| {
                let enabled = !is_rendering;
                row.child(
                    small_btn(
                        "export-range-loop",
                        format!("循环 A–B ({:.1}–{:.1}s)", a, b),
                        self.range_mode == RangeMode::Loop,
                        enabled,
                    )
                    .when(enabled, |btn| {
                        btn.on_click(cx.listener(|editor, _, _, cx| {
                            if let Some(tool) = editor.export_tool() {
                                tool.range_mode = RangeMode::Loop;
                                if let Some((a, _)) = tool.loop_range {
                                    tool.preview_sec = a;
                                }
                                cx.notify();
                            }
                        }))
                    }),
                )
            })
            .child(
                small_btn(
                    "export-range-custom",
                    "自定义入/出点",
                    self.range_mode == RangeMode::Custom,
                    !is_rendering,
                )
                .when(!is_rendering, |b| {
                    b.on_click(cx.listener(|editor, _, _, cx| {
                        if let Some(tool) = editor.export_tool() {
                            tool.range_mode = RangeMode::Custom;
                            cx.notify();
                        }
                    }))
                }),
            );

        div()
            .w(px(410.))
            .max_w(gpui::relative(0.48))
            .flex_none()
            .min_h_0()
            .p(px(12.))
            .flex()
            .flex_col()
            .gap(px(8.))
            .bg(rgb(0x13161E))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .child(format!(
                        "预览监视器 · {}×{} ({} fps)",
                        cfg.width, cfg.height, cfg.fps
                    ))
                    .child(
                        div()
                            .font_family("Menlo")
                            .text_color(rgb(ACCENT))
                            .child(format!(
                                "{} · #{} / {}",
                                format_timecode(now),
                                frame_num,
                                timeline.total_frames
                            )),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .min_h(px(150.))
                    .max_h(px(250.))
                    .child(monitor_canvas),
            )
            .child(
                div()
                    .id("export-scrub")
                    .w_full()
                    .h(px(22.))
                    .flex_none()
                    .when(!is_rendering, |d| {
                        d.cursor_pointer().on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|editor, event: &MouseDownEvent, _, cx| {
                                editor.export_scrub_down(event.position, cx);
                            }),
                        )
                    })
                    .child(scrubber),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(4.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                small_btn(
                                    "export-preview-play",
                                    if self.preview_playing {
                                        "暂停"
                                    } else {
                                        "试播"
                                    },
                                    self.preview_playing,
                                    !is_rendering,
                                )
                                .when(!is_rendering, |b| {
                                    b.on_click(cx.listener(|editor, _, _, cx| {
                                        editor.export_toggle_play(cx);
                                    }))
                                }),
                            )
                            .child(
                                small_btn("export-step-prev-s", "−1s", false, !is_rendering).when(
                                    !is_rendering,
                                    |b| {
                                        b.on_click(cx.listener(|editor, _, _, cx| {
                                            editor.export_step_preview(-1.0, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                small_btn("export-step-prev-f", "−1帧", false, !is_rendering).when(
                                    !is_rendering,
                                    |b| {
                                        b.on_click(cx.listener(move |editor, _, _, cx| {
                                            editor.export_step_preview(-step_frame, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                small_btn("export-step-next-f", "+1帧", false, !is_rendering).when(
                                    !is_rendering,
                                    |b| {
                                        b.on_click(cx.listener(move |editor, _, _, cx| {
                                            editor.export_step_preview(step_frame, cx);
                                        }))
                                    },
                                ),
                            )
                            .child(
                                small_btn("export-step-next-s", "+1s", false, !is_rendering).when(
                                    !is_rendering,
                                    |b| {
                                        b.on_click(cx.listener(|editor, _, _, cx| {
                                            editor.export_step_preview(1.0, cx);
                                        }))
                                    },
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .child(
                                small_btn("export-mark-in", "设入点(I)", false, !is_rendering)
                                    .when(!is_rendering, |b| {
                                        b.on_click(cx.listener(|editor, _, _, cx| {
                                            let dur = editor.audio.duration_sec;
                                            if let Some(tool) = editor.export_tool() {
                                                tool.mark_in(dur, cx);
                                            }
                                            cx.notify();
                                        }))
                                    }),
                            )
                            .child(
                                small_btn("export-mark-out", "设出点(O)", false, !is_rendering)
                                    .when(!is_rendering, |b| {
                                        b.on_click(cx.listener(|editor, _, _, cx| {
                                            let dur = editor.audio.duration_sec;
                                            if let Some(tool) = editor.export_tool() {
                                                tool.mark_out(dur, cx);
                                            }
                                            cx.notify();
                                        }))
                                    }),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .pt(px(2.))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(rgb(MUTED))
                            .child("导出范围"),
                    )
                    .child(range_buttons)
                    .when(self.range_mode == RangeMode::Custom, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(rgb(MUTED))
                                                .child("入点(秒)"),
                                        )
                                        .child(div().flex_1().child(self.custom_start.clone())),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(rgb(MUTED))
                                                .child("出点(秒)"),
                                        )
                                        .child(div().flex_1().child(self.custom_end.clone())),
                                ),
                        )
                    }),
            )
            .child(
                div()
                    .mt_auto()
                    .p(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(0x283042))
                    .bg(rgb(0x181C26))
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_size(px(11.5))
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(TEXT))
                            .child(format!(
                                "摘要 · {} · {}×{} @ {} fps",
                                cfg.format.short_codec(),
                                cfg.width,
                                cfg.height,
                                cfg.fps
                            )),
                    )
                    .child(
                        div()
                            .text_color(rgb(MUTED))
                            .font_family("Menlo")
                            .child(format!(
                                "时长 {}（{} 帧） · 预计约 {}",
                                format_timecode(timeline.duration_sec),
                                timeline.total_frames,
                                est_size
                            )),
                    ),
            )
    }

    fn render_settings_column(
        &self,
        editor: &Editor,
        cfg: &ExportConfig,
        cx: &Context<Editor>,
    ) -> gpui::Stateful<Div> {
        let suggested = suggested_export_name(&editor.chart.metadata.title, cfg.format);
        let path_display = self.output_path.as_ref().map_or_else(
            || format!("导出时选择（默认：{suggested}）"),
            |p| p.display().to_string(),
        );
        let active_preset = ExportPreset::matching(cfg.width, cfg.height, cfg.fps);

        let ffmpeg_section = match &self.ffmpeg {
            FfmpegProbe::Checking => div()
                .text_size(px(11.5))
                .text_color(rgb(MUTED))
                .child("正在检测系统 FFmpeg…"),
            FfmpegProbe::Found(info) => {
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(rgb(0x86EFAC))
                            .child(format!("FFmpeg {} 就绪", info.version)),
                    )
                    .child(
                        small_btn("export-pick-ffmpeg", "指定路径…", false, !self.picking_file)
                            .when(!self.picking_file, |b| {
                                b.on_click(cx.listener(|editor, _, window, cx| {
                                    editor.pick_ffmpeg_path(window, cx);
                                }))
                            }),
                    )
            }
            FfmpegProbe::Missing => div()
                .p(px(8.))
                .rounded(px(5.))
                .border_1()
                .border_color(rgb(0x7C5328))
                .bg(rgb(0x2D2116))
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .text_color(rgb(0xFCD34D))
                        .child(ffmpeg_install_hint()),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .child(
                            small_btn(
                                "export-pick-ffmpeg",
                                "手动指定 FFmpeg…",
                                false,
                                !self.picking_file,
                            )
                            .when(!self.picking_file, |b| {
                                b.on_click(cx.listener(|editor, _, window, cx| {
                                    editor.pick_ffmpeg_path(window, cx);
                                }))
                            }),
                        )
                        .when(cfg.format.requires_ffmpeg(), |row| {
                            row.child(
                                small_btn("export-use-png-seq", "改用 PNG 序列 + WAV", true, true)
                                    .on_click(cx.listener(|editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.config.format = ExportFormat::PngSequenceWav;
                                            tool.sync_output_extension();
                                            cx.notify();
                                        }
                                    })),
                            )
                        }),
                ),
        };

        div()
            .id("export-settings-scroll")
            .track_scroll(&self.settings_scroll)
            .overflow_y_scroll()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .px(px(14.))
            .py(px(10.))
            .flex()
            .flex_col()
            .gap(px(7.))
            // 1. Output destination
            .child(section(
                "输出位置",
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .px(px(8.))
                            .py(px(5.))
                            .rounded(px(4.))
                            .border_1()
                            .border_color(rgb(0x364052))
                            .bg(rgb(0x13161E))
                            .truncate()
                            .text_size(px(11.5))
                            .text_color(rgb(if self.output_path.is_some() {
                                TEXT
                            } else {
                                MUTED
                            }))
                            .child(path_display),
                    )
                    .child(
                        small_btn("export-browse-output", "浏览…", false, !self.picking_file).when(
                            !self.picking_file,
                            |b| {
                                b.on_click(cx.listener(|editor, _, window, cx| {
                                    editor.choose_export_output(false, window, cx);
                                }))
                            },
                        ),
                    ),
            ))
            // 2. Presets
            .child(section(
                "快捷预设",
                div().flex().flex_wrap().gap(px(5.)).children(
                    ExportPreset::ALL
                        .into_iter()
                        .enumerate()
                        .map(|(i, preset)| {
                            small_btn(
                                ("export-preset", i),
                                preset.label(),
                                active_preset == Some(preset),
                                true,
                            )
                            .on_click(cx.listener(
                                move |editor, _, _, cx| {
                                    if let Some(tool) = editor.export_tool() {
                                        tool.config.apply_preset(preset);
                                        cx.notify();
                                    }
                                },
                            ))
                        }),
                ),
            ))
            // 3. Format & Codec
            .child(section(
                "封装格式",
                div().flex().flex_wrap().gap(px(5.)).children(
                    ExportFormat::ALL.into_iter().enumerate().map(|(i, fmt)| {
                        small_btn(("export-format", i), fmt.label(), cfg.format == fmt, true)
                            .on_click(cx.listener(move |editor, _, _, cx| {
                                if let Some(tool) = editor.export_tool() {
                                    tool.config.format = fmt;
                                    tool.sync_output_extension();
                                    cx.notify();
                                }
                            }))
                    }),
                ),
            ))
            // 4. FPS & Quality
            .child(section(
                "帧率与编码画质",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .w(px(52.))
                                    .text_size(px(11.5))
                                    .text_color(rgb(MUTED))
                                    .child("帧率"),
                            )
                            .children([30_u32, 60, 120].into_iter().map(|fps| {
                                small_btn(
                                    ("export-fps", fps as usize),
                                    format!("{fps} fps"),
                                    cfg.fps == fps,
                                    true,
                                )
                                .on_click(cx.listener(
                                    move |editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.config.fps = fps;
                                            cx.notify();
                                        }
                                    },
                                ))
                            })),
                    )
                    .when(cfg.format.uses_quality_preset(), |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .w(px(52.))
                                        .text_size(px(11.5))
                                        .text_color(rgb(MUTED))
                                        .child("画质"),
                                )
                                .children(QualityPreset::ALL.into_iter().enumerate().map(
                                    |(i, quality)| {
                                        small_btn(
                                            ("export-quality", i),
                                            quality.label(),
                                            cfg.quality == quality,
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |editor, _, _, cx| {
                                                if let Some(tool) = editor.export_tool() {
                                                    tool.config.quality = quality;
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                    },
                                )),
                        )
                    }),
            ))
            // 5. Visual & Chart Options
            .child(section(
                "画面与谱面设置",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(
                                div()
                                    .w(px(60.))
                                    .text_size(px(11.5))
                                    .text_color(rgb(MUTED))
                                    .child("导出流速"),
                            )
                            .child(
                                small_btn("export-speed-down", "−", false, cfg.note_speed > 1.0)
                                    .when(cfg.note_speed > 1.0, |b| {
                                        b.on_click(cx.listener(|editor, _, _, cx| {
                                            if let Some(tool) = editor.export_tool() {
                                                tool.config.note_speed =
                                                    (tool.config.note_speed - 0.5).clamp(1.0, 10.0);
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                            .child(
                                div()
                                    .w(px(34.))
                                    .text_center()
                                    .font_family("Menlo")
                                    .child(format!("{:.1}", cfg.note_speed)),
                            )
                            .child(
                                small_btn("export-speed-up", "+", false, cfg.note_speed < 10.0)
                                    .when(cfg.note_speed < 10.0, |b| {
                                        b.on_click(cx.listener(|editor, _, _, cx| {
                                            if let Some(tool) = editor.export_tool() {
                                                tool.config.note_speed =
                                                    (tool.config.note_speed + 0.5).clamp(1.0, 10.0);
                                                cx.notify();
                                            }
                                        }))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(11.))
                                    .text_color(rgb(MUTED))
                                    .child("（不影响原谱面设置）"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.))
                            .child(
                                small_btn(
                                    "export-toggle-hud",
                                    if cfg.show_hud {
                                        "谱面信息 HUD · 开"
                                    } else {
                                        "谱面信息 HUD · 关"
                                    },
                                    cfg.show_hud,
                                    true,
                                )
                                .on_click(cx.listener(
                                    |editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.config.show_hud = !tool.config.show_hud;
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                            .child(
                                small_btn(
                                    "export-toggle-leadin",
                                    if cfg.lead_in {
                                        "自动前奏缓冲 · 开"
                                    } else {
                                        "自动前奏缓冲 · 关"
                                    },
                                    cfg.lead_in,
                                    true,
                                )
                                .on_click(cx.listener(
                                    |editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.config.lead_in = !tool.config.lead_in;
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    ),
            ))
            // 6. Audio Mix
            .child(section(
                "音频混音（48 kHz 立体声）",
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(5.))
                            .child(
                                small_btn(
                                    "export-toggle-hitsound",
                                    if cfg.include_hitsound {
                                        "打击音 · 开"
                                    } else {
                                        "打击音 · 关"
                                    },
                                    cfg.include_hitsound,
                                    true,
                                )
                                .on_click(cx.listener(
                                    |editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.config.include_hitsound =
                                                !tool.config.include_hitsound;
                                            let enabled = tool.config.include_hitsound;
                                            editor.engine.set_hitsound(enabled);
                                            cx.notify();
                                        }
                                    },
                                )),
                            )
                            .child(
                                small_btn(
                                    "export-toggle-metronome",
                                    if cfg.include_metronome {
                                        "节拍器 · 开"
                                    } else {
                                        "节拍器 · 关"
                                    },
                                    cfg.include_metronome,
                                    true,
                                )
                                .on_click(cx.listener(
                                    |editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.config.include_metronome =
                                                !tool.config.include_metronome;
                                            let enabled = tool.config.include_metronome;
                                            editor.engine.set_metronome(enabled);
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(5.))
                            .child(
                                div()
                                    .w(px(64.))
                                    .text_size(px(11.5))
                                    .text_color(rgb(MUTED))
                                    .child("音乐音量"),
                            )
                            .children([0.0_f32, 0.6, 0.8, 1.0].into_iter().enumerate().map(
                                |(i, gain)| {
                                    let active = (cfg.bgm_gain - gain).abs() < 0.01;
                                    small_btn(
                                        ("export-bgm-gain", i),
                                        format!("{:.0}%", gain * 100.0),
                                        active,
                                        true,
                                    )
                                    .on_click(cx.listener(
                                        move |editor, _, _, cx| {
                                            if let Some(tool) = editor.export_tool() {
                                                tool.config.bgm_gain = gain;
                                                cx.notify();
                                            }
                                        },
                                    ))
                                },
                            )),
                    )
                    .when(cfg.include_hitsound, |col| {
                        col.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.))
                                .child(
                                    div()
                                        .w(px(64.))
                                        .text_size(px(11.5))
                                        .text_color(rgb(MUTED))
                                        .child("打击音量"),
                                )
                                .children([0.6_f32, 0.8, 1.0, 1.2].into_iter().enumerate().map(
                                    |(i, gain)| {
                                        let active = (cfg.hitsound_gain - gain).abs() < 0.01;
                                        small_btn(
                                            ("export-hit-gain", i),
                                            format!("{:.0}%", gain * 100.0),
                                            active,
                                            true,
                                        )
                                        .on_click(
                                            cx.listener(move |editor, _, _, cx| {
                                                if let Some(tool) = editor.export_tool() {
                                                    tool.config.hitsound_gain = gain;
                                                    cx.notify();
                                                }
                                            }),
                                        )
                                    },
                                )),
                        )
                    }),
            ))
            // 7. FFmpeg encoder section
            .child(section("视频编码器", ffmpeg_section))
    }

    fn render_progress_column(
        &self,
        progress: &ExportProgress,
        output_path: &Path,
        timeline: &ResolvedTimeline,
    ) -> Div {
        let frac = progress.fraction().clamp(0.0, 1.0);
        let pct = frac * 100.0;
        let done = progress.completed_frames();
        let total = progress.total_frames();
        let fps = progress.render_fps();
        let speed_ratio = if timeline.fps > 0 {
            fps / f64::from(timeline.fps)
        } else {
            0.0
        };
        let elapsed = format_duration_short(progress.elapsed_sec());
        let eta = progress
            .eta_sec()
            .map_or_else(|| "计算中…".to_owned(), format_duration_short);

        div()
            .flex_1()
            .min_w_0()
            .p(px(20.))
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(14.))
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(progress.stage().label()),
                    )
                    .child(
                        div()
                            .font_family("Menlo")
                            .text_size(px(18.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(rgb(ACCENT))
                            .child(format!("{pct:.1}%")),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .h(px(10.))
                    .rounded(px(5.))
                    .bg(rgb(0x262D3D))
                    .overflow_hidden()
                    .child(
                        div()
                            .h_full()
                            .w(gpui::relative(frac))
                            .rounded(px(5.))
                            .bg(rgb(ACCENT)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .p(px(12.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(rgb(0x2B3345))
                    .bg(rgb(0x141720))
                    .child(stat_row("已渲染帧", format!("{done} / {total} 帧")))
                    .child(stat_row(
                        "渲染速度",
                        if fps > 0.1 {
                            format!("{fps:.0} fps（{speed_ratio:.1}× 实时）")
                        } else {
                            "预热中…".into()
                        },
                    ))
                    .child(stat_row("已用时间", elapsed))
                    .child(stat_row("预计剩余", eta)),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(rgb(MUTED))
                    .truncate()
                    .child(format!("输出：{}", output_path.display())),
            )
    }

    fn render_done_column(&self, outcome: &ExportOutcome, cx: &Context<Editor>) -> Div {
        match outcome {
            ExportOutcome::Completed(summary) => {
                let path_for_reveal = summary.output_path.clone();
                let path_for_open = summary.output_path.clone();
                let can_open_media = summary.format != ExportFormat::PngSequenceWav;

                div()
                    .flex_1()
                    .min_w_0()
                    .p(px(20.))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(14.))
                    .child(
                        div()
                            .p(px(12.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(0x245C42))
                            .bg(rgb(0x132920))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0x86EFAC))
                                    .child("谱面确认视频导出完成"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(rgb(0xCBD5E1))
                                    .truncate()
                                    .child(summary.output_path.display().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(8.))
                            .p(px(12.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(rgb(0x2B3345))
                            .bg(rgb(0x141720))
                            .child(stat_row(
                                "封装格式",
                                summary.format.short_codec().to_owned(),
                            ))
                            .child(stat_row("文件大小", format_bytes(summary.output_bytes)))
                            .child(stat_row("总帧数", format!("{} 帧", summary.total_frames)))
                            .child(stat_row(
                                "耗时与速度",
                                format!(
                                    "{} · 平均 {:.0} fps",
                                    format_duration_short(summary.elapsed_sec),
                                    summary.average_fps
                                ),
                            )),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(
                                button("export-reveal-file", "在文件夹中显示", true).on_click(
                                    cx.listener(move |editor, _, _, cx| {
                                        if let Err(err) = reveal_in_file_manager(&path_for_reveal)
                                            && let Some(dialog) = &mut editor.dialog
                                        {
                                            dialog.error = Some(format!("{err:#}"));
                                            cx.notify();
                                        }
                                    }),
                                ),
                            )
                            .when(can_open_media, |row| {
                                row.child(button("export-open-video", "打开播放", false).on_click(
                                    cx.listener(move |editor, _, _, cx| {
                                        if let Err(err) = open_media_file(&path_for_open)
                                            && let Some(dialog) = &mut editor.dialog
                                        {
                                            dialog.error = Some(format!("{err:#}"));
                                            cx.notify();
                                        }
                                    }),
                                ))
                            })
                            .child(
                                button("export-back-config", "调整参数再次导出", false).on_click(
                                    cx.listener(|editor, _, _, cx| {
                                        if let Some(tool) = editor.export_tool() {
                                            tool.run = ExportRun::Configuring;
                                            cx.notify();
                                        }
                                    }),
                                ),
                            ),
                    )
            }
            ExportOutcome::Cancelled => div()
                .flex_1()
                .min_w_0()
                .p(px(20.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(12.))
                .child(
                    div()
                        .p(px(12.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(0x6B5428))
                        .bg(rgb(0x282013))
                        .text_color(rgb(0xFCD34D))
                        .child("已取消导出，未完成的临时文件已自动清理。"),
                ),
            ExportOutcome::Failed(error) => div()
                .flex_1()
                .min_w_0()
                .p(px(20.))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(12.))
                .child(
                    div()
                        .p(px(12.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(rgb(0x7F2D2D))
                        .bg(rgb(0x2B1416))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xFCA5A5))
                                .child("视频导出失败"),
                        )
                        .child(
                            div()
                                .text_size(px(12.))
                                .text_color(rgb(0xFECACA))
                                .child(error.clone()),
                        ),
                ),
        }
    }
}

impl Editor {
    pub(super) fn export_tool(&mut self) -> Option<&mut ExportTool> {
        match &mut self.dialog {
            Some(Dialog {
                form: Form::Export(tool),
                ..
            }) => Some(tool),
            _ => None,
        }
    }

    fn export_scrub_down(&mut self, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let duration = self.audio.duration_sec;
        let Some(Dialog {
            form: Form::Export(tool),
            ..
        }) = &mut self.dialog
        else {
            return;
        };
        if tool.is_rendering() {
            return;
        }
        tool.scrubbing = true;
        let bounds = tool.scrub_bounds.get();
        let width = f32::from(bounds.size.width);
        if width > 0.0 {
            let frac = (f32::from(pos.x - bounds.left()) / width).clamp(0.0, 1.0);
            tool.preview_sec = (f64::from(frac) * duration).clamp(0.0, duration);
            if tool.preview_playing {
                self.engine.seek(tool.preview_sec);
            }
        }
        cx.notify();
    }

    fn export_step_preview(&mut self, delta_sec: f64, cx: &mut Context<Self>) {
        let duration = self.audio.duration_sec;
        let Some(Dialog {
            form: Form::Export(tool),
            ..
        }) = &mut self.dialog
        else {
            return;
        };
        if tool.is_rendering() {
            return;
        }
        tool.preview_sec = (tool.preview_sec + delta_sec).clamp(0.0, duration);
        if tool.preview_playing {
            self.engine.seek(tool.preview_sec);
        }
        cx.notify();
    }

    pub(super) fn capture_export_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(dialog) = &self.dialog else {
            return;
        };
        let Form::Export(tool) = &dialog.form else {
            return;
        };
        // Let custom start/end inputs receive normal keystrokes when focused.
        if tool.custom_start.focus_handle(cx).is_focused(window)
            || tool.custom_end.focus_handle(cx).is_focused(window)
        {
            return;
        }
        if event.keystroke.modifiers != Modifiers::none() || event.is_held {
            return;
        }
        match event.keystroke.key.as_str() {
            "space" => {
                self.export_toggle_play(cx);
            }
            "i" => {
                let dur = self.audio.duration_sec;
                if let Some(tool) = self.export_tool() {
                    tool.mark_in(dur, cx);
                }
                cx.notify();
            }
            "o" => {
                let dur = self.audio.duration_sec;
                if let Some(tool) = self.export_tool() {
                    tool.mark_out(dur, cx);
                }
                cx.notify();
            }
            _ => return,
        }
        window.prevent_default();
        cx.stop_propagation();
    }

    fn export_toggle_play(&mut self, cx: &mut Context<Self>) {
        let engine = &self.engine;
        let duration = self.audio.duration_sec;
        let chart = Arc::clone(&self.chart);
        let Some(Dialog {
            form: Form::Export(tool),
            ..
        }) = &mut self.dialog
        else {
            return;
        };
        if tool.is_rendering() {
            return;
        }
        if tool.preview_playing {
            engine.pause();
            tool.preview_playing = false;
            cx.notify();
            return;
        }
        let cfg = tool
            .effective_config(duration, cx)
            .unwrap_or_else(|_| tool.config.clone());
        let timeline = match cfg.resolve_timeline(&chart, duration) {
            Ok(t) => t,
            Err(_) => return,
        };
        let start = if tool.preview_sec < timeline.song_start_sec
            || tool.preview_sec >= timeline.song_end_sec - 0.02
        {
            timeline.song_start_sec
        } else {
            tool.preview_sec
        };
        engine.set_rate(1.0);
        engine.set_hitsound(tool.config.include_hitsound);
        engine.set_metronome(tool.config.include_metronome);
        engine.set_loop(Some((timeline.song_start_sec, timeline.song_end_sec)));
        engine.seek(start);
        engine.toggle();
        tool.preview_playing = engine.is_playing();
        cx.notify();
    }

    pub(super) fn trigger_export_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        enum Action {
            Close,
            BackToConfig,
            CancelRender,
            StartWithPath(PathBuf),
            ChooseAndStart,
            None,
        }
        let action = match &self.dialog {
            Some(Dialog {
                form: Form::Export(tool),
                ..
            }) => match &tool.run {
                ExportRun::Configuring => {
                    if !tool.can_start() {
                        Action::None
                    } else if let Some(path) = tool.output_path.clone() {
                        Action::StartWithPath(path)
                    } else {
                        Action::ChooseAndStart
                    }
                }
                ExportRun::Rendering { .. } => Action::CancelRender,
                ExportRun::Done(ExportOutcome::Completed(_)) => Action::Close,
                ExportRun::Done(_) => Action::BackToConfig,
            },
            _ => return,
        };

        match action {
            Action::Close => self.close_dialog(window, cx),
            Action::BackToConfig => {
                if let Some(dialog) = &mut self.dialog {
                    dialog.error = None;
                    if let Form::Export(tool) = &mut dialog.form {
                        tool.run = ExportRun::Configuring;
                    }
                }
                cx.notify();
            }
            Action::CancelRender => {
                if let Some(tool) = self.export_tool()
                    && let ExportRun::Rendering { progress, .. } = &tool.run
                {
                    progress.cancel();
                }
                cx.notify();
            }
            Action::ChooseAndStart => self.choose_export_output(true, window, cx),
            Action::StartWithPath(path) => self.start_video_export(path, cx),
            Action::None => {}
        }
    }

    fn choose_export_output(
        &mut self,
        start_immediately: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let duration = self.audio.duration_sec;
        let (format, suggested, initial_dir) = {
            let Some(dialog) = &mut self.dialog else {
                return;
            };
            let Form::Export(tool) = &mut dialog.form else {
                return;
            };
            if tool.picking_file {
                return;
            }
            if start_immediately && let Err(err) = tool.effective_config(duration, cx) {
                dialog.error = Some(err);
                cx.notify();
                return;
            }
            dialog.error = None;
            tool.picking_file = true;
            let format = tool.config.format;
            let suggested = suggested_export_name(&self.chart.metadata.title, format);
            let dir = tool
                .output_path
                .as_deref()
                .and_then(Path::parent)
                .filter(|p| !p.as_os_str().is_empty())
                .map(Path::to_owned)
                .or_else(|| self.files.project_dir().map(Path::to_owned));
            (format, suggested, dir)
        };
        cx.notify();

        let picker = {
            let mut p = AsyncFileDialog::new().set_parent(window);
            if let Some(dir) = initial_dir {
                p = p.set_directory(dir);
            }
            match format {
                ExportFormat::Mp4H264 => p
                    .set_title("导出谱面确认视频 (MP4)")
                    .add_filter("MP4 视频", &["mp4"])
                    .set_file_name(&suggested),
                ExportFormat::MovProRes => p
                    .set_title("导出谱面确认视频 (MOV)")
                    .add_filter("QuickTime MOV", &["mov"])
                    .set_file_name(&suggested),
                ExportFormat::WebmVp9 => p
                    .set_title("导出谱面确认视频 (WebM)")
                    .add_filter("WebM 视频", &["webm"])
                    .set_file_name(&suggested),
                ExportFormat::PngSequenceWav => p.set_title("选择 PNG 序列 + WAV 输出目录"),
            }
        };

        cx.spawn_in(window, async move |view, cx| {
            let chosen = match format {
                ExportFormat::PngSequenceWav => picker.pick_folder().await.map(|f| {
                    let mut path = f.path().to_owned();
                    // Create a dedicated subfolder so we never clutter an existing folder.
                    if path.file_name().is_some() {
                        path = path.join(suggested_export_name_fallback(&suggested));
                    }
                    path
                }),
                _ => picker.save_file().await.map(|f| {
                    let mut path = f.path().to_owned();
                    let ext = format.extension();
                    if !ext.is_empty()
                        && !path
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
                    {
                        path = path.with_added_extension(ext);
                    }
                    path
                }),
            };

            let _ = view.update(cx, |editor, cx| {
                if let Some(tool) = editor.export_tool() {
                    tool.picking_file = false;
                    if let Some(path) = chosen.clone() {
                        tool.output_path = Some(path);
                    }
                }
                if start_immediately && let Some(path) = chosen {
                    editor.start_video_export(path, cx);
                } else {
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn pick_ffmpeg_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(tool) = self.export_tool() {
            if tool.picking_file {
                return;
            }
            tool.picking_file = true;
        }
        cx.notify();

        let picker = AsyncFileDialog::new()
            .set_parent(window)
            .set_title("选择 FFmpeg 可执行文件");

        cx.spawn_in(window, async move |view, cx| {
            let picked = picker.pick_file().await.map(|f| f.path().to_owned());
            let probed = match picked {
                Some(path) => cx
                    .background_spawn(async move { (path.clone(), probe_ffmpeg(&path)) })
                    .await
                    .into(),
                None => None,
            };
            let _ = view.update(cx, |editor, cx| {
                if let Some(dialog) = &mut editor.dialog
                    && let Form::Export(tool) = &mut dialog.form
                {
                    tool.picking_file = false;
                    if let Some((path, info)) = probed {
                        if let Some(info) = info {
                            tool.config.ffmpeg_path = Some(info.path.clone());
                            tool.ffmpeg = FfmpegProbe::Found(info);
                            dialog.error = None;
                        } else {
                            dialog.error = Some(format!(
                                "所选文件不是可用的 FFmpeg 可执行程序：{}",
                                path.display()
                            ));
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn start_video_export(&mut self, output_path: PathBuf, cx: &mut Context<Self>) {
        let duration = self.audio.duration_sec;
        let chart = (*self.chart).clone();
        let audio = Arc::clone(&self.audio);

        let (config, timeline) = {
            let Some(dialog) = &mut self.dialog else {
                return;
            };
            let Form::Export(tool) = &mut dialog.form else {
                return;
            };
            if tool.preview_playing {
                self.engine.pause();
                tool.preview_playing = false;
            }
            let cfg = match tool.effective_config(duration, cx) {
                Ok(cfg) => cfg,
                Err(err) => {
                    dialog.error = Some(err);
                    cx.notify();
                    return;
                }
            };
            let timeline = match cfg.resolve_timeline(&chart, duration) {
                Ok(t) => t,
                Err(err) => {
                    dialog.error = Some(err.to_string());
                    cx.notify();
                    return;
                }
            };
            dialog.error = None;
            (cfg, timeline)
        };

        let progress = ExportProgress::new(timeline.total_frames);
        if let Some(tool) = self.export_tool() {
            tool.output_path = Some(output_path.clone());
            tool.run = ExportRun::Rendering {
                progress: Arc::clone(&progress),
                output_path: output_path.clone(),
                timeline,
            };
        }
        // `cx.notify()` schedules `Editor::render`, where `poll_dialog_runtime` safely calls
        // `window.request_animation_frame()` while the view is actively rendering. Calling
        // `window.request_animation_frame()` directly from a click or async callback panics in
        // GPUI because `Window::current_view()` requires an active render/prepaint/paint frame.
        cx.notify();

        let worker_progress = Arc::clone(&progress);
        thread::spawn(move || {
            export_video(chart, audio, config, output_path, worker_progress);
        });
    }
}

fn suggested_export_name_fallback(name: &str) -> &str {
    if name.trim().is_empty() {
        "谱面确认-帧序列"
    } else {
        name
    }
}

fn section(title: &'static str, content: impl IntoElement) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .pb(px(6.))
        .border_b_1()
        .border_color(rgb(0x252A38))
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(MUTED))
                .child(title),
        )
        .child(content)
}

fn stat_row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .text_size(px(12.))
        .child(div().text_color(rgb(MUTED)).child(label))
        .child(
            div()
                .font_family("Menlo")
                .text_color(rgb(TEXT))
                .child(value),
        )
}

fn small_btn(
    id: impl Into<gpui::ElementId>,
    label: impl Into<gpui::SharedString>,
    selected: bool,
    enabled: bool,
) -> gpui::Stateful<Div> {
    let id = id.into();
    let base = div()
        .id(id.clone())
        .debug_selector(move || id.to_string())
        .flex()
        .flex_none()
        .h(px(25.))
        .px(px(8.))
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .text_size(px(11.5))
        .bg(rgb(if selected { 0x223D4A } else { 0x232834 }))
        .border_color(rgb(if selected { 0x42738A } else { 0x394254 }))
        .text_color(rgb(if selected { 0xBAE6FD } else { TEXT }))
        .child(label.into());
    if enabled {
        base.tab_index(0)
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(if selected { 0x2C4B59 } else { 0x2F3646 })))
            .active(|s| s.bg(rgb(0x3B4557)))
            .focus(|s| s.border_color(rgb(ACCENT)))
    } else {
        base.tab_stop(false).opacity(0.45).cursor_default()
    }
}

/// Paints the scaled HUD preview inside the Premiere Program Monitor using the exact
/// same `FrameLayout` and `HudSnapshot` consumed by the offline video renderer.
fn paint_monitor_hud(
    p: &mut Painter<'_>,
    [ox, oy]: [f32; 2],
    l: &FrameLayout,
    hud: &HudSnapshot,
    keys: u8,
) {
    let min_dim = l.width.min(l.height);
    let accent = accent_for_keys(keys);
    let clear = ink(0, 0.0);

    // Progress bar track + live fill
    let [bx, by, bw, bh] = l.progress_rect;
    let bar_x = ox + bx;
    let bar_y = oy + by;
    p.rect(
        [bar_x, bar_y, bw, bh],
        bh * 0.5,
        ink(0x222736, 1.0),
        0.0,
        clear,
    );
    let fill_w = (bw * hud.progress).clamp(0.0, bw);
    if fill_w > 0.5 {
        p.rect(
            [bar_x, bar_y, fill_w, bh],
            bh * 0.5,
            ink(ACCENT_HEX, 0.95),
            0.0,
            clear,
        );
    }

    let time_size = (min_dim * 0.022).clamp(6.5, 11.0);
    let title_size = (min_dim * 0.040).clamp(8.5, 14.0);
    let combo_size = (min_dim * 0.068).clamp(11.0, 22.0);
    let stat_size = (min_dim * 0.026).clamp(7.0, 11.0);
    let m = l.margin;

    p.text_left(
        [bar_x, bar_y + bh + 2.0],
        format!(
            "{} / {}",
            format_timecode(hud.now_sec),
            format_timecode(hud.duration_sec)
        ),
        time_size,
        ink(0xCBD5E1, 0.9),
        true,
    );

    let combo_color = if hud.combo > 0 { WHITE_HEX } else { SUBTLE_HEX };
    match l.orientation {
        FrameOrientation::Landscape | FrameOrientation::Square => {
            // Left: accent bar + title + difficulty pill
            p.rect(
                [ox + m, oy + m, 2.5, title_size * 1.4],
                1.2,
                ink(accent, 1.0),
                0.0,
                clear,
            );
            p.text_left(
                [ox + m + 6.0, oy + m - 1.0],
                hud.title.clone(),
                title_size,
                ink(0xF8FAFC, 1.0),
                false,
            );
            let pill_y = oy + m + title_size * 1.45;
            let pill_w = (hud.difficulty_badge.chars().count() as f32 * stat_size * 0.48 + 8.0)
                .min(l.width * 0.22);
            p.rect(
                [ox + m + 6.0, pill_y, pill_w, stat_size * 1.42],
                3.0,
                ink(accent, 0.22),
                0.8,
                ink(accent, 0.7),
            );
            p.text_left(
                [ox + m + 10.0, pill_y + 1.5],
                hud.difficulty_badge.clone(),
                stat_size * 0.85,
                ink(WHITE_HEX, 0.95),
                false,
            );

            // Right: COMBO + BPM
            let rx = ox + l.width - m;
            p.text_right(
                [rx, oy + m],
                "COMBO",
                stat_size * 0.85,
                ink(ACCENT_HEX, 0.9),
                false,
            );
            p.text_right(
                [rx, oy + m + stat_size * 1.15],
                hud.combo.to_string(),
                combo_size,
                ink(combo_color, 1.0),
                true,
            );
            p.text_right(
                [rx, oy + m + stat_size * 1.25 + combo_size * 1.15],
                format!("BPM {}", format_bpm(hud.bpm)),
                stat_size,
                ink(ACCENT_HEX, 0.92),
                true,
            );
        }
        FrameOrientation::Vertical => {
            p.rect(
                [ox + m, oy + m, 2.5, title_size * 1.3],
                1.2,
                ink(accent, 1.0),
                0.0,
                clear,
            );
            p.text_left(
                [ox + m + 6.0, oy + m - 1.0],
                hud.title.clone(),
                title_size,
                ink(0xF8FAFC, 1.0),
                false,
            );
            let pill_y = oy + m + title_size * 1.4;
            p.rect(
                [
                    ox + m + 6.0,
                    pill_y,
                    (l.width - m * 2.0 - 8.0).min(110.0),
                    stat_size * 1.5,
                ],
                3.0,
                ink(CARD_BG_HEX, 0.95),
                0.8,
                ink(CARD_BORDER_HEX, 0.9),
            );
            p.text_left(
                [ox + m + 10.0, pill_y + 1.5],
                hud.mode_badge.clone(),
                stat_size * 0.85,
                ink(MUTED_HEX, 0.95),
                true,
            );
            p.text_left(
                [ox + m, oy + l.height * 0.12],
                format!("COMBO {}", hud.combo),
                stat_size * 1.05,
                ink(combo_color, 1.0),
                true,
            );
            p.text_right(
                [ox + l.width - m, oy + l.height * 0.12],
                format!("BPM {}", format_bpm(hud.bpm)),
                stat_size,
                ink(ACCENT_HEX, 0.95),
                true,
            );
        }
    }
}

fn format_sec_input(sec: f64) -> String {
    format!("{sec:.3}")
}

fn format_duration_short(seconds: f64) -> String {
    let total = seconds.max(0.0);
    if total < 60.0 {
        format!("{total:.1} 秒")
    } else {
        let mins = (total / 60.0).floor() as u64;
        let secs = total - mins as f64 * 60.0;
        format!("{mins:02}:{secs:04.1}")
    }
}

/// Parses either raw seconds (`12.5`) or `mm:ss.sss` (`00:12.500`).
fn parse_time_input(raw: &str) -> Option<f64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some((m, rest)) = s.split_once(':') {
        let mins: f64 = m.trim().parse().ok()?;
        let secs: f64 = rest.trim().parse().ok()?;
        if mins.is_finite() && secs.is_finite() && mins >= 0.0 && (0.0..60.0).contains(&secs) {
            return Some(mins * 60.0 + secs);
        }
        return None;
    }
    let val: f64 = s.parse().ok()?;
    (val.is_finite() && val >= 0.0).then_some(val)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::Engine,
        ui::{app_view::Command, register_keys},
    };
    use gpui::{TestAppContext, VisualTestContext};
    use std::time::{Duration, Instant};
    use tempfile::tempdir;

    fn open_export_dialog(
        cx: &mut TestAppContext,
    ) -> (gpui::Entity<Editor>, &mut VisualTestContext) {
        cx.update(register_keys);
        let (project, pcm) = Editor::demo_song().unwrap();
        let engine = Engine::without_device(pcm.clone(), &project.chart);
        let (view, cx) =
            cx.add_window_view(|w, cx| Editor::with_engine(project, pcm, engine, w, cx));
        cx.simulate_resize(size(px(1320.), px(760.)));
        cx.run_until_parked();
        cx.dispatch_action(Command::ExportVideo);
        cx.run_until_parked();
        (view, cx)
    }

    fn wait_for_export_done(view: &gpui::Entity<Editor>, cx: &mut VisualTestContext) {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            cx.update(|window, app| {
                window.refresh();
                window.draw(app).clear();
            });
            let done = view.read_with(cx, |editor, _| {
                matches!(
                    editor.dialog,
                    Some(Dialog {
                        form: Form::Export(ref tool),
                        ..
                    }) if matches!(tool.run, ExportRun::Done(_))
                )
            });
            if done {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for video export to finish"
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[gpui::test]
    fn starting_export_from_dialog_click_completes_without_panicking(cx: &mut TestAppContext) {
        let (view, cx) = open_export_dialog(cx);
        let dir = tempdir().unwrap();
        let out_dir = dir.path().join("frames_click");

        cx.update(|_, app| {
            view.update(app, |editor, cx| {
                let tool = editor.export_tool().unwrap();
                tool.config.format = ExportFormat::PngSequenceWav;
                tool.config.width = 320;
                tool.config.height = 240;
                tool.config.fps = 24;
                tool.config.lead_in = false;
                tool.config.tail_sec = 0.0;
                tool.range_mode = RangeMode::Custom;
                tool.custom_start
                    .update(cx, |f, cx| f.set_value("0.000", cx));
                tool.custom_end.update(cx, |f, cx| f.set_value("0.250", cx));
                tool.output_path = Some(out_dir.clone());
                cx.notify();
            });
        });
        cx.refresh().unwrap();

        let apply_bounds = cx
            .debug_bounds("dialog-apply")
            .expect("apply button is visible");
        cx.simulate_click(apply_bounds.center(), Modifiers::none());

        wait_for_export_done(&view, cx);

        view.read_with(cx, |editor, _| {
            let Some(Dialog {
                form: Form::Export(tool),
                ..
            }) = &editor.dialog
            else {
                panic!("export dialog closed unexpectedly");
            };
            let ExportRun::Done(ExportOutcome::Completed(summary)) = &tool.run else {
                panic!("expected completed export outcome");
            };
            assert_eq!(summary.output_path, out_dir);
            assert!(summary.total_frames >= 6);
        });
        assert!(out_dir.join("audio_mix.wav").is_file());
        assert!(out_dir.join("frame_000001.png").is_file());
    }

    #[gpui::test]
    fn starting_export_after_async_file_pick_completes_without_panicking(cx: &mut TestAppContext) {
        let (view, cx) = open_export_dialog(cx);
        let dir = tempdir().unwrap();
        let out_dir = dir.path().join("frames_async");
        let async_out = out_dir.clone();

        cx.update(|window, app| {
            view.update(app, |editor, cx| {
                let tool = editor.export_tool().unwrap();
                tool.config.format = ExportFormat::PngSequenceWav;
                tool.config.width = 320;
                tool.config.height = 240;
                tool.config.fps = 24;
                tool.config.lead_in = false;
                tool.config.tail_sec = 0.0;
                tool.range_mode = RangeMode::Custom;
                tool.custom_start
                    .update(cx, |f, cx| f.set_value("0.000", cx));
                tool.custom_end.update(cx, |f, cx| f.set_value("0.250", cx));
                tool.picking_file = true;
                cx.spawn_in(window, async move |view, cx| {
                    let _ = view.update(cx, |editor, cx| {
                        if let Some(tool) = editor.export_tool() {
                            tool.picking_file = false;
                            tool.output_path = Some(async_out.clone());
                        }
                        editor.start_video_export(async_out, cx);
                    });
                })
                .detach();
            });
        });
        cx.run_until_parked();

        wait_for_export_done(&view, cx);

        assert!(out_dir.join("audio_mix.wav").is_file());
        assert!(out_dir.join("frame_000001.png").is_file());
    }

    #[gpui::test]
    fn starting_mp4_export_from_dialog_completes_when_ffmpeg_is_installed(cx: &mut TestAppContext) {
        let Some(ffmpeg) = detect_ffmpeg(None) else {
            return;
        };
        let (view, cx) = open_export_dialog(cx);
        let dir = tempdir().unwrap();
        let out_mp4 = dir.path().join("dialog_confirm.mp4");

        cx.update(|_, app| {
            view.update(app, |editor, cx| {
                let tool = editor.export_tool().unwrap();
                tool.config.format = ExportFormat::Mp4H264;
                tool.config.ffmpeg_path = Some(ffmpeg.path.clone());
                tool.ffmpeg = FfmpegProbe::Found(ffmpeg);
                tool.config.width = 640;
                tool.config.height = 360;
                tool.config.fps = 30;
                tool.config.lead_in = false;
                tool.config.tail_sec = 0.0;
                tool.range_mode = RangeMode::Custom;
                tool.custom_start
                    .update(cx, |f, cx| f.set_value("0.000", cx));
                tool.custom_end.update(cx, |f, cx| f.set_value("0.300", cx));
                tool.output_path = Some(out_mp4.clone());
                cx.notify();
            });
        });
        cx.refresh().unwrap();

        let apply_bounds = cx
            .debug_bounds("dialog-apply")
            .expect("apply button is visible");
        cx.simulate_click(apply_bounds.center(), Modifiers::none());

        wait_for_export_done(&view, cx);

        view.read_with(cx, |editor, _| {
            let Some(Dialog {
                form: Form::Export(tool),
                ..
            }) = &editor.dialog
            else {
                panic!("export dialog closed unexpectedly");
            };
            let ExportRun::Done(ExportOutcome::Completed(summary)) = &tool.run else {
                panic!("expected completed MP4 export outcome");
            };
            assert_eq!(summary.output_path, out_mp4);
            assert!(summary.output_bytes > 1024);
        });
        let bytes = std::fs::read(&out_mp4).unwrap();
        assert_eq!(&bytes[4..8], b"ftyp");
    }
}
