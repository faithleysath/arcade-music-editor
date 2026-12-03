use crate::model::{
    ChartData, NoteColor, NoteIndex, NoteKind, RadialState, RadialTiming, TimedNote,
};

pub const BG_HEX: u32 = 0x0B0D12;
pub const FACE_HEX: u32 = 0x181924;
pub const WHITE_HEX: u32 = 0xFFF9FA;
pub const ACCENT_HEX: u32 = 0x7DD3FC;
pub const MUTED_HEX: u32 = 0x9AA6BA;
pub const SUBTLE_HEX: u32 = 0x64748B;
pub const CARD_BG_HEX: u32 = 0x141722;
pub const CARD_BORDER_HEX: u32 = 0x2B3142;
pub const KEY_LABELS: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];

pub fn note_hex(keys: u8, color: NoteColor) -> u32 {
    match (keys, color) {
        (6, NoteColor::Blue) => 0x41DCFF,
        (6, NoteColor::Yellow) => 0xFFAD43,
        (_, NoteColor::Blue) => 0xFF58AD,
        (_, NoteColor::Yellow) => 0xFFDA45,
    }
}

pub fn accent_for_keys(keys: u8) -> u32 {
    if keys == 6 { 0x41DCFF } else { 0xFF58AD }
}

pub fn spawn_opacity(cube: bool, scale: f32) -> f32 {
    if cube {
        return 1.0;
    }
    let remaining = (1.0 - 1.5 * scale).max(0.0);
    1.0 - remaining.powi(3)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameOrientation {
    Landscape,
    Square,
    Vertical,
}

#[derive(Clone, Copy, Debug)]
pub struct FrameLayout {
    pub width: f32,
    pub height: f32,
    pub orientation: FrameOrientation,
    pub show_hud: bool,
    pub stage_center: [f32; 2],
    pub judge: f32,
    pub margin: f32,
    pub footer_height: f32,
    pub progress_rect: [f32; 4],
}

impl FrameLayout {
    pub fn compute(width: f32, height: f32, keys: u8, show_hud: bool) -> Self {
        let ratio = width / height.max(1.0);
        let orientation = if ratio > 1.18 {
            FrameOrientation::Landscape
        } else if ratio < 0.85 {
            FrameOrientation::Vertical
        } else {
            FrameOrientation::Square
        };
        let cube = keys == 6;
        let min_dim = width.min(height);
        let margin = (min_dim * 0.036).max(12.0);
        let footer_height = if show_hud {
            (height
                * match orientation {
                    FrameOrientation::Landscape => 0.068,
                    FrameOrientation::Square => 0.072,
                    FrameOrientation::Vertical => 0.052,
                })
            .max(24.0)
        } else {
            0.0
        };

        let (stage_center, judge) = if !show_hud {
            let j = min_dim * if cube { 0.365 } else { 0.425 };
            ([width * 0.5, height * 0.5], j)
        } else {
            match orientation {
                FrameOrientation::Landscape => {
                    let usable_h = (height - footer_height).max(1.0);
                    let j = width.min(usable_h) * if cube { 0.355 } else { 0.415 };
                    ([width * 0.5, usable_h * 0.505], j)
                }
                FrameOrientation::Square => {
                    let top_band = height * 0.105;
                    let usable_h = (height - top_band - footer_height).max(1.0);
                    let j = width.min(usable_h) * if cube { 0.35 } else { 0.405 };
                    ([width * 0.5, top_band + usable_h * 0.51], j)
                }
                FrameOrientation::Vertical => {
                    let top_band = height * 0.19;
                    let bottom_band = height * 0.15;
                    let usable_h = (height - top_band - bottom_band).max(1.0);
                    let j = width.min(usable_h) * if cube { 0.355 } else { 0.415 };
                    ([width * 0.5, top_band + usable_h * 0.5], j)
                }
            }
        };

        let bar_h = (min_dim * 0.0055).clamp(2.5, 6.0);
        let bar_y = height - footer_height + (footer_height * 0.16);
        let progress_rect = [margin, bar_y, (width - margin * 2.0).max(1.0), bar_h];

        Self {
            width,
            height,
            orientation,
            show_hud,
            stage_center,
            judge,
            margin,
            footer_height,
            progress_rect,
        }
    }
}

/// Sorted onset timestamps for O(log N) auto-play combo lookup at any frame time.
#[derive(Clone, Debug)]
pub struct ComboIndex {
    /// Sorted timestamps (seconds) when each note contributes to auto-play combo.
    onsets_sec: Vec<f64>,
}

impl ComboIndex {
    pub fn new(chart: &ChartData, song_start: f64, song_end: f64) -> Self {
        let tempo = chart.tempo_map();
        let mut onsets_sec: Vec<f64> = chart
            .notes
            .iter()
            .map(|n| tempo.tick_to_sec(n.start_tick))
            .filter(|&t| t >= song_start && t < song_end)
            .collect();
        onsets_sec.sort_unstable_by(f64::total_cmp);
        Self { onsets_sec }
    }

    pub fn combo_at(&self, now: f64) -> usize {
        self.onsets_sec.partition_point(|&t| t <= now)
    }

    pub fn total(&self) -> usize {
        self.onsets_sec.len()
    }
}

#[derive(Clone, Debug)]
pub struct HudSnapshot {
    pub title: String,
    pub subtitle: String,
    pub difficulty_badge: String,
    pub mode_badge: String,
    pub combo: usize,
    pub max_combo: usize,
    pub bpm: f64,
    pub measure: i64,
    pub beat: u32,
    pub taps: usize,
    pub holds: usize,
    pub now_sec: f64,
    pub duration_sec: f64,
    pub progress: f32,
}

impl HudSnapshot {
    pub fn at(
        chart: &ChartData,
        index: &NoteIndex,
        combo_index: &ComboIndex,
        note_speed: f32,
        now_sec: f64,
        song_start: f64,
        song_end: f64,
    ) -> Self {
        let meta = &chart.metadata;
        let title = if meta.title.trim().is_empty() {
            "未命名谱面".to_owned()
        } else {
            meta.title.trim().to_owned()
        };
        let mut sub_parts = Vec::new();
        if !meta.artist.trim().is_empty() {
            sub_parts.push(meta.artist.trim().to_owned());
        }
        if !meta.charter.trim().is_empty() {
            sub_parts.push(format!("谱师 {}", meta.charter.trim()));
        }
        let subtitle = sub_parts.join("  ·  ");

        let mut diff = meta.difficulty_name.trim().to_owned();
        if !meta.difficulty_level.trim().is_empty() {
            if !diff.is_empty() {
                diff.push(' ');
            }
            diff.push_str(meta.difficulty_level.trim());
        }
        if diff.is_empty() {
            diff = "Chart".to_owned();
        }
        let mode_badge = format!(
            "{}K {} · SPD {:.1}",
            chart.settings.key_count,
            if chart.settings.key_count == 6 {
                "HEX"
            } else {
                "CIRCLE"
            },
            note_speed
        );

        let clamped_now = now_sec.clamp(song_start, song_end);
        let tick = index.tempo.sec_to_tick_f64(clamped_now.max(0.0)).floor() as i64;
        let (measure, beat) = chart.measure_beat(tick.max(0));
        let bpm = index.tempo.bpm_at(tick.max(0));
        let span = (song_end - song_start).max(1e-6);
        let progress = ((now_sec - song_start) / span).clamp(0.0, 1.0) as f32;

        Self {
            title,
            subtitle,
            difficulty_badge: diff,
            mode_badge,
            combo: combo_index.combo_at(now_sec),
            max_combo: combo_index.total(),
            bpm,
            measure,
            beat,
            taps: index.taps,
            holds: index.holds,
            now_sec: clamped_now,
            duration_sec: song_end,
            progress,
        }
    }
}

pub fn visible_states(
    index: &NoteIndex,
    now: f64,
    timing: RadialTiming,
    finish_at: Option<f64>,
) -> Vec<(&TimedNote, RadialState)> {
    let from = (now - timing.afterglow).next_down();
    let through = (now + timing.approach).next_up();
    index
        .visible(from, through)
        .filter_map(move |entry| {
            let state = timing.state(entry.note.kind, entry.start_sec, entry.end_sec, now)?;
            if finish_at.is_none_or(|end| {
                entry.start_sec < end
                    && entry.end_sec <= end
                    && matches!(state, RadialState::Flash { .. })
            }) {
                Some((entry, state))
            } else {
                None
            }
        })
        .collect()
}

pub fn format_timecode(seconds: f64) -> String {
    let millis = (seconds.abs() * 1000.0).round() as u64;
    let sign = if seconds < 0.0 && millis > 0 { "-" } else { "" };
    format!(
        "{sign}{:02}:{:02}.{:03}",
        millis / 60_000,
        millis / 1000 % 60,
        millis % 1000
    )
}

pub fn format_bpm(bpm: f64) -> String {
    if (bpm - bpm.round()).abs() < 0.05 {
        format!("{:.0}", bpm.round())
    } else {
        format!("{bpm:.1}")
    }
}

/// Check whether a note's visual state should be restricted to notes inside `[song_start, song_end]`.
pub fn note_in_range(entry: &TimedNote, song_start: f64, song_end: f64) -> bool {
    match entry.note.kind {
        NoteKind::Tap => entry.start_sec >= song_start && entry.start_sec < song_end,
        NoteKind::Hold => entry.end_sec > song_start && entry.start_sec < song_end,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Note;

    #[test]
    fn combo_counts_notes_monotonically_at_exact_hit_times() {
        let chart = ChartData {
            notes: vec![
                Note::tap(1, 0, 1920),       // 0.5s at 120 BPM
                Note::tap(2, 4, 1920),       // chord at 0.5s
                Note::hold(3, 1, 3840, 960), // 1.0s
            ],
            ..Default::default()
        };
        let combo = ComboIndex::new(&chart, 0.0, 4.0);
        assert_eq!(combo.total(), 3);
        assert_eq!(combo.combo_at(0.499), 0);
        assert_eq!(combo.combo_at(0.5), 2);
        assert_eq!(combo.combo_at(0.999), 2);
        assert_eq!(combo.combo_at(1.0), 3);
    }

    #[test]
    fn layout_classifies_landscape_square_and_vertical() {
        let wide = FrameLayout::compute(1920.0, 1080.0, 8, true);
        let sq = FrameLayout::compute(1080.0, 1080.0, 8, true);
        let tall = FrameLayout::compute(1080.0, 1920.0, 6, true);
        assert_eq!(wide.orientation, FrameOrientation::Landscape);
        assert_eq!(sq.orientation, FrameOrientation::Square);
        assert_eq!(tall.orientation, FrameOrientation::Vertical);
        assert!(wide.judge > 350.0);
        assert!(sq.judge > 300.0);
        assert!(tall.judge > 300.0);
    }
}
