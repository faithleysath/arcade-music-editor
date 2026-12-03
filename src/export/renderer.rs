use super::{
    config::{ExportConfig, ResolvedTimeline},
    layout::{
        ACCENT_HEX, BG_HEX, CARD_BG_HEX, CARD_BORDER_HEX, ComboIndex, FACE_HEX, FrameLayout,
        FrameOrientation, HudSnapshot, KEY_LABELS, MUTED_HEX, SUBTLE_HEX, WHITE_HEX,
        accent_for_keys, format_bpm, format_timecode, note_hex, spawn_opacity, visible_states,
    },
};
use crate::model::{ChartData, NoteColor, NoteIndex, RadialState, RadialTiming, theta};
use anyhow::{Context, Result};
use cosmic_text::{
    Attrs, Buffer, Color as TextColor, Family, FontSystem, Metrics, Shaping, SwashCache, Weight,
    Wrap,
};
use std::collections::{HashMap, HashSet};
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapMut,
    Point, RadialGradient, Rect, SpreadMode, Stroke, Transform,
};

struct Ray {
    center: [f32; 2],
    dx: f32,
    dy: f32,
}

impl Ray {
    fn point(&self, distance: f32, lateral: f32) -> [f32; 2] {
        [
            self.center[0] + self.dx * distance - self.dy * lateral,
            self.center[1] + self.dy * distance + self.dx * lateral,
        ]
    }
}

/// Pre-rasterized alpha mask for a single ASCII glyph so parallel frame rendering
/// performs zero font shaping or mutex locking.
struct GlyphBitmap {
    width: usize,
    height: usize,
    offset_x: i32,
    offset_y: i32,
    advance: f32,
    alpha: Vec<u8>,
}

struct MonoFontAtlas {
    glyphs: HashMap<char, GlyphBitmap>,
    line_height: f32,
    font_size: f32,
}

impl MonoFontAtlas {
    fn build(
        font_system: &mut FontSystem,
        cache: &mut SwashCache,
        font_size: f32,
        weight: Weight,
        chars: &str,
    ) -> Self {
        let line_height = (font_size * 1.25).ceil();
        let mut glyphs = HashMap::with_capacity(chars.len());
        let has_fonts = !font_system.db().is_empty();

        for ch in chars.chars() {
            if glyphs.contains_key(&ch) {
                continue;
            }
            let bitmap = if has_fonts {
                rasterize_single_glyph(font_system, cache, ch, font_size, line_height, weight)
            } else {
                fallback_bitmap_glyph(ch, font_size)
            };
            glyphs.insert(ch, bitmap);
        }
        Self {
            glyphs,
            line_height,
            font_size,
        }
    }

    fn measure(&self, text: &str) -> f32 {
        text.chars()
            .map(|c| {
                self.glyphs
                    .get(&c)
                    .map_or(self.font_size * 0.56, |g| g.advance)
            })
            .sum()
    }

    fn draw_left(
        &self,
        pixmap: &mut PixmapMut<'_>,
        x: f32,
        y: f32,
        text: &str,
        hex: u32,
        alpha: f32,
    ) {
        let mut cursor = x;
        for ch in text.chars() {
            if let Some(glyph) = self.glyphs.get(&ch) {
                blit_mask(
                    pixmap,
                    cursor.round() as i32 + glyph.offset_x,
                    y.round() as i32 + glyph.offset_y,
                    glyph.width,
                    glyph.height,
                    &glyph.alpha,
                    hex,
                    alpha,
                );
                cursor += glyph.advance;
            } else {
                cursor += self.font_size * 0.55;
            }
        }
    }

    fn draw_right(
        &self,
        pixmap: &mut PixmapMut<'_>,
        right_x: f32,
        y: f32,
        text: &str,
        hex: u32,
        alpha: f32,
    ) {
        let w = self.measure(text);
        self.draw_left(pixmap, right_x - w, y, text, hex, alpha);
    }

    fn draw_centered(
        &self,
        pixmap: &mut PixmapMut<'_>,
        center: [f32; 2],
        text: &str,
        hex: u32,
        alpha: f32,
    ) {
        let w = self.measure(text);
        let x = center[0] - w * 0.5;
        let y = center[1] - self.line_height * 0.5;
        self.draw_left(pixmap, x, y, text, hex, alpha);
    }
}

/// Immutable, thread-safe renderer (`Send + Sync`) shared across `rayon` worker threads.
/// Static backdrop and metadata text are pre-baked into `base_frame` once at creation.
pub struct VideoRenderer {
    chart: ChartData,
    index: NoteIndex,
    combo: ComboIndex,
    timeline: ResolvedTimeline,
    layout: FrameLayout,
    note_speed: f32,
    base_frame: Pixmap,
    key_atlas: MonoFontAtlas,
    combo_atlas: MonoFontAtlas,
    stat_atlas: MonoFontAtlas,
    time_atlas: MonoFontAtlas,
}

impl VideoRenderer {
    pub fn new(
        chart: ChartData,
        config: &ExportConfig,
        timeline: ResolvedTimeline,
    ) -> Result<Self> {
        let index = NoteIndex::new(&chart);
        let combo = ComboIndex::new(&chart, timeline.song_start_sec, timeline.song_end_sec);
        let layout = FrameLayout::compute(
            config.width as f32,
            config.height as f32,
            chart.settings.key_count,
            config.show_hud,
        );

        let mut font_system = FontSystem::new();
        let mut swash_cache = SwashCache::new();

        let key_font_size = (layout.judge * 0.062).clamp(11.0, 38.0);
        let min_dim = layout.width.min(layout.height);
        let combo_size = match layout.orientation {
            FrameOrientation::Landscape => (min_dim * 0.056).clamp(24.0, 84.0),
            FrameOrientation::Square => (min_dim * 0.044).clamp(22.0, 64.0),
            FrameOrientation::Vertical => (min_dim * 0.048).clamp(24.0, 64.0),
        };
        let stat_size = (min_dim * 0.020).clamp(12.0, 30.0);
        let time_size = (min_dim * 0.017).clamp(11.0, 26.0);

        let key_atlas = MonoFontAtlas::build(
            &mut font_system,
            &mut swash_cache,
            key_font_size,
            Weight::SEMIBOLD,
            "12345678",
        );
        let combo_atlas = MonoFontAtlas::build(
            &mut font_system,
            &mut swash_cache,
            combo_size,
            Weight::BOLD,
            "0123456789/",
        );
        let stat_atlas = MonoFontAtlas::build(
            &mut font_system,
            &mut swash_cache,
            stat_size,
            Weight::MEDIUM,
            "0123456789.:- /BPM",
        );
        let time_atlas = MonoFontAtlas::build(
            &mut font_system,
            &mut swash_cache,
            time_size,
            Weight::NORMAL,
            "0123456789:.- /",
        );

        let mut base_frame = Pixmap::new(config.width, config.height)
            .context("无法分配视频渲染画布（请检查分辨率设置）")?;
        paint_static_base(
            &mut base_frame.as_mut(),
            &chart,
            &index,
            &combo,
            &layout,
            config.note_speed,
            &timeline,
            &mut font_system,
            &mut swash_cache,
        );

        Ok(Self {
            chart,
            index,
            combo,
            timeline,
            layout,
            note_speed: config.note_speed,
            base_frame,
            key_atlas,
            combo_atlas,
            stat_atlas,
            time_atlas,
        })
    }

    pub fn width(&self) -> u32 {
        self.base_frame.width()
    }

    pub fn height(&self) -> u32 {
        self.base_frame.height()
    }

    /// Renders a single frame at the exact frame index into a fresh `Pixmap` (RGBA8, alpha=255).
    pub fn render_frame(&self, frame_index: u64) -> Pixmap {
        let now = self.timeline.frame_time(frame_index);
        self.render_at_time(now)
    }

    /// Renders a frame at any song timestamp `now` (including negative lead-in or post-EOF tail).
    pub fn render_at_time(&self, now: f64) -> Pixmap {
        let mut pixmap = self.base_frame.clone();
        self.paint_dynamic(&mut pixmap.as_mut(), now);
        pixmap
    }

    fn paint_dynamic(&self, pm: &mut PixmapMut<'_>, now: f64) {
        let keys = self.chart.settings.key_count;
        let cube = keys == 6;
        let judge = self.layout.judge;
        if judge <= 0.0 {
            return;
        }
        let center = self.layout.stage_center;
        let rays: [Ray; 8] = std::array::from_fn(|lane| {
            let (dy, dx) = theta(lane as u8, keys).sin_cos();
            Ray {
                center,
                dx: dx as f32,
                dy: dy as f32,
            }
        });
        let lanes = &rays[..usize::from(keys)];
        let timing = RadialTiming::new(keys, self.note_speed);
        let finish_at = self
            .timeline
            .is_finished_at(now)
            .then_some(self.timeline.song_end_sec);

        let visible: Vec<_> = visible_states(&self.index, now, timing, finish_at)
            .into_iter()
            .filter(|(entry, _)| {
                entry.end_sec > self.timeline.song_start_sec
                    && entry.start_sec < self.timeline.song_end_sec
            })
            .collect();

        let mut lights = [(WHITE_HEX, 0.0_f32); 8];
        for &(entry, state) in &visible {
            let level = match state {
                RadialState::Flash { .. } => 1.0,
                RadialState::Hold { pressed: true, .. } => 0.82,
                _ => continue,
            };
            let light = &mut lights[usize::from(entry.note.lane)];
            if level >= light.1 {
                *light = (note_hex(keys, entry.color), level);
            }
        }

        // Draw dynamic hex pads & key labels (8K static circle/receptors are already in base_frame).
        for (lane, ray) in lanes.iter().enumerate() {
            let (hue, level) = lights[lane];
            if cube {
                paint_hex_pad_dynamic(pm, ray, judge, hue, level);
                let label_color = if level > 0.55 { BG_HEX } else { 0xD4D6E4 };
                self.key_atlas.draw_centered(
                    pm,
                    ray.point(judge * 1.095, 0.0),
                    KEY_LABELS[lane],
                    label_color,
                    1.0,
                );
            } else {
                // Subtle receptor highlight pulse in 8K when hit/held
                if level > 0.0 {
                    fill_circle(pm, ray.point(judge, 0.0), judge * 0.036, hue, 0.35 * level);
                }
                self.key_atlas.draw_centered(
                    pm,
                    ray.point(judge * 1.136, 0.0),
                    KEY_LABELS[lane],
                    0xD4D6E4,
                    1.0,
                );
            }
        }

        // Simultaneous chord guide rings and hit flashes.
        let mut guides = HashSet::new();
        for &(entry, state) in &visible {
            let ray = &lanes[usize::from(entry.note.lane)];
            let hue = note_hex(keys, entry.color);
            match state {
                RadialState::Flash { intensity } => {
                    paint_hit(pm, ray, judge, hue, intensity as f32, cube);
                }
                RadialState::Tap { progress } | RadialState::Hold { head: progress, .. }
                    if !cube
                        && entry.color == NoteColor::Yellow
                        && progress < 1.0
                        && guides.insert(entry.note.start_tick) =>
                {
                    let distance = timing.radius(progress, f64::from(judge)) as f32;
                    let scale = timing.scale(progress) as f32;
                    stroke_circle(
                        pm,
                        center,
                        distance,
                        (judge * 0.005).max(1.0),
                        hue,
                        0.55 * scale * spawn_opacity(cube, scale),
                    );
                }
                _ => {}
            }
        }

        // Approaching notes: draw heads in front of later notes.
        for &(entry, state) in visible.iter().rev() {
            let ray = &lanes[usize::from(entry.note.lane)];
            let hue = note_hex(keys, entry.color);
            match state {
                RadialState::Tap { progress } => {
                    let distance = timing.radius(progress, f64::from(judge)) as f32;
                    let scale = timing.scale(progress) as f32;
                    let radius = judge * 0.10 * scale;
                    if radius > 0.0 {
                        let opacity = spawn_opacity(cube, scale);
                        paint_ring(pm, ray.point(distance, 0.0), radius, hue, opacity, cube);
                    }
                }
                RadialState::Hold {
                    head,
                    tail,
                    pressed,
                } => {
                    let distances = [head, tail].map(|p| timing.radius(p, f64::from(judge)) as f32);
                    let scale = timing.scale(head) as f32;
                    let width = judge * if cube { 0.081 } else { 0.084 } * scale;
                    if width > 0.0 {
                        let opacity = spawn_opacity(cube, scale);
                        paint_hold(pm, ray, width, distances, hue, opacity, cube, pressed);
                    }
                }
                RadialState::Flash { .. } => {}
            }
        }

        // Live HUD telemetry (combo, BPM, measure:beat, progress bar, timecode).
        if self.layout.show_hud {
            let hud = HudSnapshot::at(
                &self.chart,
                &self.index,
                &self.combo,
                self.note_speed,
                now,
                self.timeline.song_start_sec,
                self.timeline.song_end_sec,
            );
            self.paint_dynamic_hud(pm, &hud);
        }
    }

    fn paint_dynamic_hud(&self, pm: &mut PixmapMut<'_>, hud: &HudSnapshot) {
        let l = &self.layout;
        let min_dim = l.width.min(l.height);
        let accent = accent_for_keys(self.chart.settings.key_count);

        // Progress bar fill & glowing playhead tip.
        let [bx, by, bw, bh] = l.progress_rect;
        let fill_w = (bw * hud.progress).clamp(0.0, bw);
        if fill_w > 0.5 {
            fill_rounded_rect(pm, [bx, by, fill_w, bh], bh * 0.5, ACCENT_HEX, 0.95);
            fill_circle(pm, [bx + fill_w, by + bh * 0.5], bh * 1.15, WHITE_HEX, 0.95);
        }

        // Bottom-left timecode readout.
        let time_text = format!(
            "{} / {}",
            format_timecode(hud.now_sec),
            format_timecode(hud.duration_sec)
        );
        let time_y = by + bh + (min_dim * 0.008).max(4.0);
        self.time_atlas
            .draw_left(pm, bx, time_y, &time_text, 0xCBD5E1, 0.92);

        // Combo & BPM telemetry placed according to frame orientation.
        let combo_text = hud.combo.to_string();
        let combo_color = if hud.combo > 0 { WHITE_HEX } else { SUBTLE_HEX };
        let bpm_text = format!("BPM {}", format_bpm(hud.bpm));
        let bar_text = format!("{}:{}", hud.measure, hud.beat);

        match l.orientation {
            FrameOrientation::Landscape => {
                let right_x = l.width - l.margin;
                let combo_y = l.margin + (min_dim * 0.074).max(38.0);
                self.combo_atlas
                    .draw_right(pm, right_x, combo_y, &combo_text, combo_color, 1.0);
                let bpm_y = combo_y + self.combo_atlas.line_height + (min_dim * 0.012).max(6.0);
                self.stat_atlas
                    .draw_right(pm, right_x, bpm_y, &bpm_text, ACCENT_HEX, 0.95);
                let bar_y = bpm_y + self.stat_atlas.line_height + (min_dim * 0.004).max(2.0);
                self.stat_atlas
                    .draw_right(pm, right_x, bar_y, &bar_text, MUTED_HEX, 0.88);
            }
            FrameOrientation::Square => {
                let right_x = l.width - l.margin;
                let combo_y = l.margin + (min_dim * 0.022).max(16.0);
                self.combo_atlas
                    .draw_right(pm, right_x, combo_y, &combo_text, combo_color, 1.0);
                let bpm_y = combo_y + self.combo_atlas.line_height + 2.0;
                self.stat_atlas
                    .draw_right(pm, right_x, bpm_y, &bpm_text, accent, 0.95);
            }
            FrameOrientation::Vertical => {
                let stats_y = l.height * 0.128;
                let right_x = l.width - l.margin;
                self.combo_atlas
                    .draw_left(pm, l.margin, stats_y, &combo_text, combo_color, 1.0);
                self.stat_atlas.draw_right(
                    pm,
                    right_x,
                    stats_y + self.combo_atlas.line_height * 0.12,
                    &bpm_text,
                    ACCENT_HEX,
                    0.95,
                );
                self.stat_atlas.draw_right(
                    pm,
                    right_x,
                    stats_y + self.combo_atlas.line_height * 0.12 + self.stat_atlas.line_height,
                    &bar_text,
                    MUTED_HEX,
                    0.88,
                );
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_static_base(
    pm: &mut PixmapMut<'_>,
    chart: &ChartData,
    index: &NoteIndex,
    combo: &ComboIndex,
    layout: &FrameLayout,
    note_speed: f32,
    timeline: &ResolvedTimeline,
    font_system: &mut FontSystem,
    swash_cache: &mut SwashCache,
) {
    let w = layout.width;
    let h = layout.height;
    let keys = chart.settings.key_count;
    let cube = keys == 6;
    let accent = accent_for_keys(keys);

    // 1. Opaque base fill (#0B0D12) ensuring alpha == 255 everywhere.
    pm.fill(color(BG_HEX, 1.0));

    // 2. Subtle atmospheric radial glow behind stage for depth without hurting note contrast.
    if layout.judge > 0.0 {
        let glow_r = layout.judge * 1.65;
        let center = Point::from_xy(layout.stage_center[0], layout.stage_center[1]);
        if let Some(shader) = RadialGradient::new(
            center,
            center,
            glow_r,
            vec![
                GradientStop::new(0.0, color(accent, 0.065)),
                GradientStop::new(0.58, color(0x161A28, 0.03)),
                GradientStop::new(1.0, color(BG_HEX, 0.0)),
            ],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            let paint = Paint {
                shader,
                anti_alias: true,
                ..Paint::default()
            };
            if let Some(rect) = Rect::from_xywh(0.0, 0.0, w, h) {
                pm.fill_rect(rect, &paint, Transform::identity(), None);
            }
        }
    }

    // 3. Static stage geometry (exact parity with preview_canvas.rs).
    let judge = layout.judge;
    let center = layout.stage_center;
    let rays: [Ray; 8] = std::array::from_fn(|lane| {
        let (dy, dx) = theta(lane as u8, keys).sin_cos();
        Ray {
            center,
            dx: dx as f32,
            dy: dy as f32,
        }
    });
    if cube {
        let half = std::f32::consts::FRAC_PI_6.tan();
        let face: [_; 6] = std::array::from_fn(|lane| rays[lane].point(judge, -judge * half));
        fill_polygon(pm, &face, FACE_HEX, 1.0);
        for ray in &rays[..6] {
            paint_hex_side_static(pm, ray, judge);
        }
    } else {
        fill_circle(pm, center, judge, FACE_HEX, 1.0);
        stroke_circle(pm, center, judge, (judge * 0.008).max(1.2), WHITE_HEX, 0.83);
        for ray in &rays {
            fill_circle(pm, ray.point(judge, 0.0), judge * 0.025, WHITE_HEX, 0.96);
        }
    }

    // 4. Static HUD chrome (title, artist, charter, difficulty & mode pills, progress track, watermark).
    if !layout.show_hud {
        return;
    }

    let hud = HudSnapshot::at(
        chart,
        index,
        combo,
        note_speed,
        timeline.song_start_sec,
        timeline.song_start_sec,
        timeline.song_end_sec,
    );
    let min_dim = w.min(h);
    let margin = layout.margin;

    // Progress track background.
    let [bx, by, bw, bh] = layout.progress_rect;
    fill_rounded_rect(pm, [bx, by, bw, bh], bh * 0.5, 0x222736, 1.0);

    // Subtle bottom-right watermark.
    let wm_size = (min_dim * 0.0155).clamp(10.0, 22.0);
    let wm_y = by + bh + (min_dim * 0.008).max(4.0);
    draw_rich_text_right(
        pm,
        font_system,
        swash_cache,
        w - margin,
        wm_y,
        "Arcade Music Editor",
        wm_size,
        Weight::MEDIUM,
        Family::SansSerif,
        SUBTLE_HEX,
        0.75,
        w * 0.45,
    );

    let title_size = (min_dim * 0.031).clamp(16.0, 44.0);
    let sub_size = (min_dim * 0.0175).clamp(11.0, 26.0);
    let pill_font = (min_dim * 0.0155).clamp(10.0, 22.0);
    let eyebrow_size = (min_dim * 0.0145).clamp(10.0, 20.0);

    match layout.orientation {
        FrameOrientation::Landscape => {
            // Left column width stops well clear of the circular stage.
            let max_left_w = ((center[0] - judge * 1.24) - margin).max(w * 0.22);
            let bar_w = (min_dim * 0.0045).clamp(3.0, 6.0);
            let bar_h = title_size * 1.35
                + if hud.subtitle.is_empty() {
                    4.0
                } else {
                    sub_size * 1.45
                };
            fill_rounded_rect(pm, [margin, margin, bar_w, bar_h], bar_w * 0.5, accent, 1.0);

            let text_x = margin + bar_w + (min_dim * 0.013).max(8.0);
            draw_rich_text_left(
                pm,
                font_system,
                swash_cache,
                text_x,
                margin - 2.0,
                &hud.title,
                title_size,
                Weight::BOLD,
                Family::SansSerif,
                0xF8FAFC,
                1.0,
                max_left_w,
            );
            let mut cursor_y = margin + title_size * 1.32;
            if !hud.subtitle.is_empty() {
                draw_rich_text_left(
                    pm,
                    font_system,
                    swash_cache,
                    text_x,
                    cursor_y,
                    &hud.subtitle,
                    sub_size,
                    Weight::NORMAL,
                    Family::SansSerif,
                    MUTED_HEX,
                    0.95,
                    max_left_w,
                );
                cursor_y += sub_size * 1.5;
            } else {
                cursor_y += 6.0;
            }
            let diff_w = draw_pill(
                pm,
                font_system,
                swash_cache,
                text_x,
                cursor_y,
                &hud.difficulty_badge,
                pill_font,
                accent,
                0.20,
                accent,
                WHITE_HEX,
            );
            draw_pill(
                pm,
                font_system,
                swash_cache,
                text_x + diff_w + (min_dim * 0.009).max(6.0),
                cursor_y,
                &hud.mode_badge,
                pill_font,
                CARD_BG_HEX,
                0.95,
                CARD_BORDER_HEX,
                0xCBD5E1,
            );

            // Top-right static labels (AUTO PLAY badge + COMBO eyebrow + Tap/Hold summary).
            let right_x = w - margin;
            let badge_w = measure_rich_text(
                font_system,
                "AUTO PLAY",
                pill_font,
                Weight::SEMIBOLD,
                Family::SansSerif,
            ) + pill_font * 1.4;
            draw_pill(
                pm,
                font_system,
                swash_cache,
                right_x - badge_w,
                margin,
                "AUTO PLAY",
                pill_font,
                0x132A38,
                0.95,
                0x2B5B73,
                ACCENT_HEX,
            );
            draw_rich_text_right(
                pm,
                font_system,
                swash_cache,
                right_x,
                margin + pill_font * 2.7,
                "COMBO",
                eyebrow_size,
                Weight::SEMIBOLD,
                Family::SansSerif,
                ACCENT_HEX,
                0.9,
                200.0,
            );

            // Bottom-right above progress bar: note counts card.
            let counts = format!(
                "TAP {}  ·  HOLD {}  ·  TOTAL {}",
                hud.taps,
                hud.holds,
                hud.taps + hud.holds
            );
            draw_rich_text_right(
                pm,
                font_system,
                swash_cache,
                right_x,
                by - eyebrow_size * 1.75,
                &counts,
                eyebrow_size,
                Weight::MEDIUM,
                Family::SansSerif,
                MUTED_HEX,
                0.85,
                w * 0.45,
            );
        }
        FrameOrientation::Square => {
            let bar_w = (min_dim * 0.0045).clamp(3.0, 5.0);
            fill_rounded_rect(
                pm,
                [margin, margin, bar_w, title_size * 1.25],
                bar_w * 0.5,
                accent,
                1.0,
            );
            let text_x = margin + bar_w + 10.0;
            draw_rich_text_left(
                pm,
                font_system,
                swash_cache,
                text_x,
                margin - 2.0,
                &hud.title,
                title_size * 0.9,
                Weight::BOLD,
                Family::SansSerif,
                0xF8FAFC,
                1.0,
                w * 0.58,
            );
            let pill_y = margin + title_size * 1.25;
            let diff_w = draw_pill(
                pm,
                font_system,
                swash_cache,
                text_x,
                pill_y,
                &hud.difficulty_badge,
                pill_font * 0.92,
                accent,
                0.20,
                accent,
                WHITE_HEX,
            );
            draw_pill(
                pm,
                font_system,
                swash_cache,
                text_x + diff_w + 8.0,
                pill_y,
                &hud.mode_badge,
                pill_font * 0.92,
                CARD_BG_HEX,
                0.95,
                CARD_BORDER_HEX,
                0xCBD5E1,
            );
            draw_rich_text_right(
                pm,
                font_system,
                swash_cache,
                w - margin,
                margin,
                "COMBO",
                eyebrow_size,
                Weight::SEMIBOLD,
                Family::SansSerif,
                ACCENT_HEX,
                0.9,
                180.0,
            );
        }
        FrameOrientation::Vertical => {
            let max_w = w - margin * 2.0;
            let bar_w = (min_dim * 0.005).clamp(4.0, 6.0);
            fill_rounded_rect(
                pm,
                [margin, margin, bar_w, title_size * 1.3],
                bar_w * 0.5,
                accent,
                1.0,
            );
            let text_x = margin + bar_w + 12.0;
            draw_rich_text_left(
                pm,
                font_system,
                swash_cache,
                text_x,
                margin - 2.0,
                &hud.title,
                title_size,
                Weight::BOLD,
                Family::SansSerif,
                0xF8FAFC,
                1.0,
                max_w - 20.0,
            );
            let mut y = margin + title_size * 1.32;
            if !hud.subtitle.is_empty() {
                draw_rich_text_left(
                    pm,
                    font_system,
                    swash_cache,
                    text_x,
                    y,
                    &hud.subtitle,
                    sub_size,
                    Weight::NORMAL,
                    Family::SansSerif,
                    MUTED_HEX,
                    0.92,
                    max_w - 20.0,
                );
                y += sub_size * 1.48;
            }
            let diff_w = draw_pill(
                pm,
                font_system,
                swash_cache,
                text_x,
                y,
                &hud.difficulty_badge,
                pill_font,
                accent,
                0.22,
                accent,
                WHITE_HEX,
            );
            draw_pill(
                pm,
                font_system,
                swash_cache,
                text_x + diff_w + 8.0,
                y,
                &hud.mode_badge,
                pill_font,
                CARD_BG_HEX,
                0.95,
                CARD_BORDER_HEX,
                0xCBD5E1,
            );
            draw_rich_text_left(
                pm,
                font_system,
                swash_cache,
                margin,
                h * 0.111,
                "COMBO",
                eyebrow_size,
                Weight::SEMIBOLD,
                Family::SansSerif,
                ACCENT_HEX,
                0.9,
                200.0,
            );
            let counts = format!(
                "TAP {}  ·  HOLD {}  ·  TOTAL {}",
                hud.taps,
                hud.holds,
                hud.taps + hud.holds
            );
            draw_rich_text_left(
                pm,
                font_system,
                swash_cache,
                margin,
                by - eyebrow_size * 1.85,
                &counts,
                eyebrow_size,
                Weight::MEDIUM,
                Family::SansSerif,
                MUTED_HEX,
                0.85,
                max_w,
            );
        }
    }
}

fn paint_hex_side_static(pm: &mut PixmapMut<'_>, ray: &Ray, judge: f32) {
    let at = |r: f32, side: f32| ray.point(judge * r, judge * side);
    let half_side = std::f32::consts::FRAC_PI_6.tan();
    let left = at(1.0, -half_side);
    let right = at(1.0, half_side);
    let rim = [
        left,
        at(1.16, -1.16 * half_side),
        at(1.16, 1.16 * half_side),
        right,
    ];
    fill_polygon(pm, &rim, 0x302E45, 1.0);
    stroke_polyline(pm, &rim, (judge * 0.004).max(1.0), 0x80799D, 0.62, true);
    stroke_segment(pm, left, right, (judge * 0.01).max(1.2), 0xC6BEE9, 0.85);
    for sign in [-1.0, 1.0] {
        let strip = [
            at(1.065, sign * 0.21),
            at(1.12, sign * 0.25),
            at(1.12, sign * 0.59),
            at(1.065, sign * 0.56),
        ];
        fill_polygon(pm, &strip, 0xA694D9, 0.58);
    }
}

fn paint_hex_pad_dynamic(pm: &mut PixmapMut<'_>, ray: &Ray, judge: f32, hue: u32, level: f32) {
    let at = |r: f32, side: f32| ray.point(judge * r, judge * side);
    let pad = [
        at(1.035, -0.13),
        at(1.155, -0.16),
        at(1.155, 0.16),
        at(1.035, 0.13),
    ];
    fill_polygon(pm, &pad, 0x424054, 1.0);
    if level > 0.0 {
        fill_polygon(pm, &pad, hue, level);
    }
    stroke_polyline(
        pm,
        &pad,
        (judge * 0.004).max(1.0),
        WHITE_HEX,
        0.24 + 0.65 * level,
        true,
    );
    fill_circle(pm, at(1.0, 0.0), judge * 0.021, WHITE_HEX, 0.9);
}

fn paint_ring(pm: &mut PixmapMut<'_>, at: [f32; 2], r: f32, hue: u32, opacity: f32, cube: bool) {
    fill_circle(pm, at, r, FACE_HEX, 0.8 * opacity);
    stroke_circle(pm, at, r, (r * 0.12).max(0.8), WHITE_HEX, 0.95 * opacity);
    stroke_circle(
        pm,
        at,
        r * 0.90,
        r * if cube { 0.17 } else { 0.30 },
        hue,
        opacity,
    );
    if cube {
        fill_circle(pm, at, r * 0.30, hue, 0.9 * opacity);
    } else {
        stroke_circle(
            pm,
            at,
            r * 0.61,
            (r * 0.07).max(0.6),
            WHITE_HEX,
            0.8 * opacity,
        );
    }
}

fn paint_hit(pm: &mut PixmapMut<'_>, ray: &Ray, judge: f32, hue: u32, level: f32, cube: bool) {
    let age = 1.0 - level;
    let radius = judge * (0.055 + age * if cube { 0.09 } else { 0.16 });
    let at = ray.point(judge, 0.0);
    if cube {
        stroke_circle(pm, at, radius, (judge * 0.009).max(1.0), hue, 0.9 * level);
    } else {
        let alpha = (age * 10.0 + 0.45).min(1.0) * (level * 2.5).min(1.0);
        for (shift, scale) in [(0.0, 0.75), (-0.77, 0.42), (0.77, 0.42)] {
            let corners: [_; 6] = std::array::from_fn(|i| {
                let (s, c) = (i as f32 * std::f32::consts::TAU / 6.0).sin_cos();
                ray.point(judge + c * radius * scale, radius * (shift + s * scale))
            });
            stroke_polyline(
                pm,
                &corners,
                (judge * 0.012).max(1.0),
                0xFFE977,
                alpha,
                true,
            );
        }
    }
    fill_circle(pm, at, radius * 0.35 * level, WHITE_HEX, level);
}

fn hold_rails(ray: &Ray, head: f32, tail: f32, half_width: f32) -> [[f32; 2]; 4] {
    [
        ray.point(tail, -half_width),
        ray.point(head, -half_width),
        ray.point(head, half_width),
        ray.point(tail, half_width),
    ]
}

#[allow(clippy::too_many_arguments)]
fn paint_hold(
    pm: &mut PixmapMut<'_>,
    ray: &Ray,
    width: f32,
    [head, tail]: [f32; 2],
    hue: u32,
    opacity: f32,
    cube: bool,
    pressed: bool,
) {
    let head_at = ray.point(head, 0.0);
    let tail_at = ray.point(tail, 0.0);
    if cube {
        let edge = width * 0.18;
        let rails = hold_rails(ray, head, tail, width - edge * 0.5);
        if head > tail {
            fill_polygon(pm, &rails, hue, 0.065 * opacity);
            stroke_segment(pm, rails[0], rails[1], edge, hue, opacity);
            stroke_segment(pm, rails[3], rails[2], edge, hue, opacity);
            fill_circle(pm, tail_at, width, FACE_HEX, opacity);
            stroke_circle(pm, tail_at, width, edge, hue, opacity);
        }
        fill_circle(pm, head_at, width, FACE_HEX, opacity);
        stroke_circle(pm, head_at, width, edge, hue, opacity);
        if pressed {
            stroke_circle(pm, head_at, width * 0.66, edge * 0.5, hue, 0.8 * opacity);
        }
    } else {
        let outline = |w: f32| {
            let bevel = w * 0.64;
            let rails = hold_rails(ray, head + w * 0.18, tail - w * 0.18, w);
            [
                rails[0],
                rails[1],
                ray.point(head + w, -w + bevel),
                ray.point(head + w, w - bevel),
                rails[2],
                rails[3],
                ray.point(tail - w, w - bevel),
                ray.point(tail - w, -w + bevel),
            ]
        };
        fill_polygon(pm, &outline(width), WHITE_HEX, opacity);
        fill_polygon(pm, &outline(width * 0.92), hue, opacity);
        fill_polygon(pm, &outline(width * 0.66), FACE_HEX, opacity);
    }

    let mut pin = |at, radius| {
        fill_circle(pm, at, radius, hue, 0.12 * opacity);
        fill_circle(pm, at, radius * 0.65, hue, 0.38 * opacity);
        fill_circle(pm, at, radius * 0.34, hue, opacity);
        fill_circle(pm, at, radius * 0.14, WHITE_HEX, opacity);
    };
    if head - tail > width {
        pin(tail_at, width * 0.52);
    }
    pin(head_at, width * if pressed { 0.85 } else { 0.62 });
}

// ---------------- tiny-skia vector helpers ----------------

fn color(hex: u32, alpha: f32) -> Color {
    let r = ((hex >> 16) & 0xFF) as u8;
    let g = ((hex >> 8) & 0xFF) as u8;
    let b = (hex & 0xFF) as u8;
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color::from_rgba8(r, g, b, a)
}

fn solid_paint(hex: u32, alpha: f32) -> Paint<'static> {
    let mut paint = Paint {
        anti_alias: true,
        ..Paint::default()
    };
    paint.set_color(color(hex, alpha));
    paint
}

fn fill_circle(pm: &mut PixmapMut<'_>, [x, y]: [f32; 2], r: f32, hex: u32, alpha: f32) {
    if r <= 0.0 || alpha <= 0.0 {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        let paint = solid_paint(hex, alpha);
        pm.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke_circle(
    pm: &mut PixmapMut<'_>,
    [x, y]: [f32; 2],
    r: f32,
    width: f32,
    hex: u32,
    alpha: f32,
) {
    if r <= 0.0 || width <= 0.0 || alpha <= 0.0 {
        return;
    }
    if let Some(path) = PathBuilder::from_circle(x, y, r) {
        let paint = solid_paint(hex, alpha);
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn fill_polygon(pm: &mut PixmapMut<'_>, points: &[[f32; 2]], hex: u32, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut pb = PathBuilder::new();
    pb.move_to(first[0], first[1]);
    for p in rest {
        pb.line_to(p[0], p[1]);
    }
    pb.close();
    if let Some(path) = pb.finish() {
        let paint = solid_paint(hex, alpha);
        pm.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke_segment(
    pm: &mut PixmapMut<'_>,
    start: [f32; 2],
    end: [f32; 2],
    width: f32,
    hex: u32,
    alpha: f32,
) {
    stroke_polyline(pm, &[start, end], width, hex, alpha, false);
}

fn stroke_polyline(
    pm: &mut PixmapMut<'_>,
    points: &[[f32; 2]],
    width: f32,
    hex: u32,
    alpha: f32,
    closed: bool,
) {
    if width <= 0.0 || alpha <= 0.0 {
        return;
    }
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut pb = PathBuilder::new();
    pb.move_to(first[0], first[1]);
    for p in rest {
        pb.line_to(p[0], p[1]);
    }
    if closed {
        pb.close();
    }
    if let Some(path) = pb.finish() {
        let paint = solid_paint(hex, alpha);
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

fn rounded_rect_path([x, y, w, h]: [f32; 4], radius: f32) -> Option<Path> {
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    let r = radius.min(w * 0.5).min(h * 0.5).max(0.0);
    if r <= 0.01 {
        return Rect::from_xywh(x, y, w, h).map(PathBuilder::from_rect);
    }
    let k = r * 0.552_284_8;
    let mut pb = PathBuilder::new();
    pb.move_to(x + r, y);
    pb.line_to(x + w - r, y);
    pb.cubic_to(x + w - r + k, y, x + w, y + r - k, x + w, y + r);
    pb.line_to(x + w, y + h - r);
    pb.cubic_to(x + w, y + h - r + k, x + w - r + k, y + h, x + w - r, y + h);
    pb.line_to(x + r, y + h);
    pb.cubic_to(x + r - k, y + h, x, y + h - r + k, x, y + h - r);
    pb.line_to(x, y + r);
    pb.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    pb.close();
    pb.finish()
}

fn fill_rounded_rect(pm: &mut PixmapMut<'_>, rect: [f32; 4], radius: f32, hex: u32, alpha: f32) {
    if alpha <= 0.0 {
        return;
    }
    if let Some(path) = rounded_rect_path(rect, radius) {
        let paint = solid_paint(hex, alpha);
        pm.fill_path(
            &path,
            &paint,
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }
}

fn stroke_rounded_rect(
    pm: &mut PixmapMut<'_>,
    rect: [f32; 4],
    radius: f32,
    width: f32,
    hex: u32,
    alpha: f32,
) {
    if width <= 0.0 || alpha <= 0.0 {
        return;
    }
    if let Some(path) = rounded_rect_path(rect, radius) {
        let paint = solid_paint(hex, alpha);
        let stroke = Stroke {
            width,
            ..Stroke::default()
        };
        pm.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
    }
}

// ---------------- cosmic-text & alpha mask helpers ----------------

#[allow(clippy::too_many_arguments)]
fn draw_pill(
    pm: &mut PixmapMut<'_>,
    font_system: &mut FontSystem,
    cache: &mut SwashCache,
    x: f32,
    y: f32,
    text: &str,
    font_size: f32,
    bg_hex: u32,
    bg_alpha: f32,
    border_hex: u32,
    text_hex: u32,
) -> f32 {
    let pad_x = (font_size * 0.72).max(8.0);
    let pad_y = (font_size * 0.30).max(4.0);
    let text_w = measure_rich_text(
        font_system,
        text,
        font_size,
        Weight::SEMIBOLD,
        Family::SansSerif,
    );
    let pill_w = text_w + pad_x * 2.0;
    let pill_h = font_size * 1.25 + pad_y * 2.0;
    let radius = pill_h * 0.32;
    fill_rounded_rect(pm, [x, y, pill_w, pill_h], radius, bg_hex, bg_alpha);
    stroke_rounded_rect(pm, [x, y, pill_w, pill_h], radius, 1.0, border_hex, 0.65);
    draw_rich_text_left(
        pm,
        font_system,
        cache,
        x + pad_x,
        y + pad_y,
        text,
        font_size,
        Weight::SEMIBOLD,
        Family::SansSerif,
        text_hex,
        1.0,
        text_w + 16.0,
    );
    pill_w
}

fn measure_rich_text(
    font_system: &mut FontSystem,
    text: &str,
    font_size: f32,
    weight: Weight,
    family: Family<'_>,
) -> f32 {
    if font_system.db().is_empty() {
        return text.chars().count() as f32 * font_size * 0.58;
    }
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, font_size * 1.25));
    buffer.set_wrap(font_system, Wrap::None);
    let attrs = Attrs::new().family(family).weight(weight);
    buffer.set_text(font_system, text, &attrs, Shaping::Advanced);
    buffer.shape_until_scroll(font_system, false);
    buffer
        .layout_runs()
        .map(|run| run.line_w)
        .fold(0.0_f32, f32::max)
}

#[allow(clippy::too_many_arguments)]
fn draw_rich_text_left(
    pm: &mut PixmapMut<'_>,
    font_system: &mut FontSystem,
    cache: &mut SwashCache,
    x: f32,
    y: f32,
    text: &str,
    font_size: f32,
    weight: Weight,
    family: Family<'_>,
    hex: u32,
    alpha: f32,
    max_width: f32,
) {
    if text.is_empty() || font_system.db().is_empty() {
        return;
    }
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, font_size * 1.25));
    buffer.set_wrap(font_system, Wrap::None);
    buffer.set_size(
        font_system,
        Some(max_width.max(24.0)),
        Some(font_size * 1.6),
    );
    let attrs = Attrs::new().family(family).weight(weight);
    buffer.set_text(font_system, text, &attrs, Shaping::Advanced);
    buffer.shape_until_scroll(font_system, false);

    let r = ((hex >> 16) & 0xFF) as u8;
    let g = ((hex >> 8) & 0xFF) as u8;
    let b = (hex & 0xFF) as u8;
    let base_a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u8;
    let text_color = TextColor::rgba(r, g, b, base_a);

    let ox = x.round() as i32;
    let oy = y.round() as i32;
    let clip_right = (x + max_width).round() as i32;
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let data = pm.data_mut();

    buffer.draw(font_system, cache, text_color, |gx, gy, gw, gh, c| {
        if c.a() == 0 {
            return;
        }
        let px0 = ox + gx;
        let py0 = oy + gy;
        for dy in 0..gh as i32 {
            let py = py0 + dy;
            if py < 0 || py >= ph {
                continue;
            }
            for dx in 0..gw as i32 {
                let px = px0 + dx;
                if px < 0 || px >= pw || px >= clip_right {
                    continue;
                }
                blend_pixel(
                    data,
                    (py * pw + px) as usize * 4,
                    c.r(),
                    c.g(),
                    c.b(),
                    c.a(),
                );
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn draw_rich_text_right(
    pm: &mut PixmapMut<'_>,
    font_system: &mut FontSystem,
    cache: &mut SwashCache,
    right_x: f32,
    y: f32,
    text: &str,
    font_size: f32,
    weight: Weight,
    family: Family<'_>,
    hex: u32,
    alpha: f32,
    max_width: f32,
) {
    let w = measure_rich_text(font_system, text, font_size, weight, family).min(max_width);
    draw_rich_text_left(
        pm,
        font_system,
        cache,
        right_x - w,
        y,
        text,
        font_size,
        weight,
        family,
        hex,
        alpha,
        max_width,
    );
}

fn rasterize_single_glyph(
    font_system: &mut FontSystem,
    cache: &mut SwashCache,
    ch: char,
    font_size: f32,
    line_height: f32,
    weight: Weight,
) -> GlyphBitmap {
    let mut s = [0_u8; 4];
    let text = ch.encode_utf8(&mut s);
    let mut buffer = Buffer::new(font_system, Metrics::new(font_size, line_height));
    buffer.set_wrap(font_system, Wrap::None);
    let attrs = Attrs::new().family(Family::Monospace).weight(weight);
    buffer.set_text(font_system, text, &attrs, Shaping::Advanced);
    buffer.shape_until_scroll(font_system, false);

    let advance = buffer
        .layout_runs()
        .next()
        .map_or(font_size * 0.6, |run| run.line_w)
        .max(font_size * 0.25);

    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    let mut pixels: Vec<(i32, i32, u8)> = Vec::new();

    buffer.draw(
        font_system,
        cache,
        TextColor::rgba(255, 255, 255, 255),
        |x, y, w, h, c| {
            if c.a() == 0 {
                return;
            }
            for dy in 0..h as i32 {
                for dx in 0..w as i32 {
                    let px = x + dx;
                    let py = y + dy;
                    min_x = min_x.min(px);
                    min_y = min_y.min(py);
                    max_x = max_x.max(px);
                    max_y = max_y.max(py);
                    pixels.push((px, py, c.a()));
                }
            }
        },
    );

    if pixels.is_empty() {
        return GlyphBitmap {
            width: 0,
            height: 0,
            offset_x: 0,
            offset_y: 0,
            advance,
            alpha: Vec::new(),
        };
    }

    let width = (max_x - min_x + 1) as usize;
    let height = (max_y - min_y + 1) as usize;
    let mut alpha = vec![0_u8; width * height];
    for (px, py, a) in pixels {
        let idx = (py - min_y) as usize * width + (px - min_x) as usize;
        alpha[idx] = alpha[idx].max(a);
    }

    GlyphBitmap {
        width,
        height,
        offset_x: min_x,
        offset_y: min_y,
        advance,
        alpha,
    }
}

/// Minimal crisp fallback for headless Linux CI containers without installed system fonts.
fn fallback_bitmap_glyph(ch: char, font_size: f32) -> GlyphBitmap {
    let scale = (font_size / 8.0).round().max(1.0) as usize;
    let rows: [u8; 7] = match ch {
        '0' => [0x0E, 0x11, 0x13, 0x15, 0x19, 0x11, 0x0E],
        '1' => [0x04, 0x0C, 0x04, 0x04, 0x04, 0x04, 0x0E],
        '2' => [0x0E, 0x11, 0x01, 0x02, 0x04, 0x08, 0x1F],
        '3' => [0x1E, 0x01, 0x01, 0x0E, 0x01, 0x01, 0x1E],
        '4' => [0x02, 0x06, 0x0A, 0x12, 0x1F, 0x02, 0x02],
        '5' => [0x1F, 0x10, 0x1E, 0x01, 0x01, 0x11, 0x0E],
        '6' => [0x0E, 0x10, 0x1E, 0x11, 0x11, 0x11, 0x0E],
        '7' => [0x1F, 0x01, 0x02, 0x04, 0x08, 0x08, 0x08],
        '8' => [0x0E, 0x11, 0x11, 0x0E, 0x11, 0x11, 0x0E],
        '9' => [0x0E, 0x11, 0x11, 0x0F, 0x01, 0x01, 0x0E],
        ':' => [0x00, 0x04, 0x04, 0x00, 0x04, 0x04, 0x00],
        '.' => [0x00, 0x00, 0x00, 0x00, 0x00, 0x06, 0x06],
        '-' => [0x00, 0x00, 0x00, 0x1F, 0x00, 0x00, 0x00],
        '/' => [0x01, 0x02, 0x02, 0x04, 0x08, 0x08, 0x10],
        'B' => [0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E],
        'P' => [0x1E, 0x11, 0x11, 0x1E, 0x10, 0x10, 0x10],
        'M' => [0x11, 0x1B, 0x15, 0x11, 0x11, 0x11, 0x11],
        _ => [0; 7],
    };
    let width = 5 * scale;
    let height = 7 * scale;
    let mut alpha = vec![0_u8; width * height];
    for (ry, &bits) in rows.iter().enumerate() {
        for rx in 0..5 {
            if (bits >> (4 - rx)) & 1 != 0 {
                for sy in 0..scale {
                    for sx in 0..scale {
                        alpha[(ry * scale + sy) * width + (rx * scale + sx)] = 255;
                    }
                }
            }
        }
    }
    GlyphBitmap {
        width,
        height,
        offset_x: 0,
        offset_y: (font_size * 0.18).round() as i32,
        advance: (6 * scale) as f32,
        alpha,
    }
}

#[allow(clippy::too_many_arguments)]
fn blit_mask(
    pm: &mut PixmapMut<'_>,
    ox: i32,
    oy: i32,
    mw: usize,
    mh: usize,
    mask: &[u8],
    hex: u32,
    opacity: f32,
) {
    if mw == 0 || mh == 0 || opacity <= 0.0 {
        return;
    }
    let pw = pm.width() as i32;
    let ph = pm.height() as i32;
    let sr = ((hex >> 16) & 0xFF) as u8;
    let sg = ((hex >> 8) & 0xFF) as u8;
    let sb = (hex & 0xFF) as u8;
    let scale = (opacity.clamp(0.0, 1.0) * 255.0).round() as u32;
    let data = pm.data_mut();

    for my in 0..mh {
        let py = oy + my as i32;
        if py < 0 || py >= ph {
            continue;
        }
        let row_src = my * mw;
        let row_dst = (py * pw) as usize;
        for mx in 0..mw {
            let px = ox + mx as i32;
            if px < 0 || px >= pw {
                continue;
            }
            let a = mask[row_src + mx];
            if a == 0 {
                continue;
            }
            let sa = ((u32::from(a) * scale + 127) / 255) as u8;
            if sa > 0 {
                blend_pixel(data, (row_dst + px as usize) * 4, sr, sg, sb, sa);
            }
        }
    }
}

#[inline]
fn blend_pixel(data: &mut [u8], idx: usize, sr: u8, sg: u8, sb: u8, sa: u8) {
    let sa_u = u32::from(sa);
    let inv = 255 - sa_u;
    data[idx] = ((u32::from(sr) * sa_u + u32::from(data[idx]) * inv + 127) / 255) as u8;
    data[idx + 1] = ((u32::from(sg) * sa_u + u32::from(data[idx + 1]) * inv + 127) / 255) as u8;
    data[idx + 2] = ((u32::from(sb) * sa_u + u32::from(data[idx + 2]) * inv + 127) / 255) as u8;
    data[idx + 3] = 255;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Note;

    #[test]
    fn renders_opaque_8k_and_6k_frames_with_visible_note_motion() {
        for keys in [8_u8, 6_u8] {
            let mut chart = ChartData::default();
            chart.settings.key_count = keys;
            chart.metadata.title = "测试谱面".into();
            chart.metadata.charter = "测试谱师".into();
            chart.notes = vec![
                Note::tap(1, 0, 1920),
                Note::hold(2, 2, 1920, 1920),
                Note::tap(3, 4, 2880),
            ];
            let mut cfg = ExportConfig::for_chart(&chart);
            cfg.width = 640;
            cfg.height = 360;
            cfg.fps = 30;
            let timeline = cfg.resolve_timeline(&chart, 4.0).unwrap();
            let renderer = VideoRenderer::new(chart, &cfg, timeline).unwrap();

            let idle_frame = renderer.render_at_time(0.0);
            let active_frame = renderer.render_at_time(0.45);
            let hit_frame = renderer.render_at_time(0.55);

            // Every rendered pixel must be fully opaque so premul RGBA == straight RGBA for FFmpeg.
            assert!(
                idle_frame
                    .data()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[3] == 255)
            );
            assert!(
                active_frame
                    .data()
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .all(|px| px[3] == 255)
            );
            assert_ne!(idle_frame.data(), active_frame.data());
            assert_ne!(active_frame.data(), hit_frame.data());
        }
    }
}
