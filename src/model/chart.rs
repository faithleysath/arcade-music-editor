use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChartData {
    pub format_version: u32,
    pub metadata: Metadata,
    pub settings: Settings,
    pub bpm_events: Vec<BpmEvent>,
    pub time_signature_events: Vec<TimeSignatureEvent>,
    pub notes: Vec<Note>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Metadata {
    pub title: String,
    pub artist: String,
    pub charter: String,
    pub difficulty_name: String,
    pub difficulty_level: String,
    pub audio_filename: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    pub key_count: u8,
    pub offset_ms: f64,
    pub default_note_speed: f32,
}
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BpmEvent {
    pub tick: i64,
    pub bpm: f64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimeSignatureEvent {
    pub tick: i64,
    pub numerator: u32,
    pub denominator: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoteKind {
    Tap,
    Hold,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Note {
    pub id: u64,
    pub kind: NoteKind,
    pub lane: u8,
    pub start_tick: i64,
    #[serde(
        default,
        deserialize_with = "read_duration",
        skip_serializing_if = "Option::is_none"
    )]
    pub duration_ticks: Option<i64>,
}
fn read_duration<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<i64>, D::Error> {
    i64::deserialize(deserializer).map(Some)
}
impl Note {
    pub fn tap(id: u64, lane: u8, start_tick: i64) -> Self {
        Self {
            id,
            kind: NoteKind::Tap,
            lane,
            start_tick,
            duration_ticks: None,
        }
    }
    pub fn hold(id: u64, lane: u8, start_tick: i64, duration_ticks: i64) -> Self {
        Self {
            kind: NoteKind::Hold,
            duration_ticks: Some(duration_ticks),
            ..Self::tap(id, lane, start_tick)
        }
    }
    pub fn end_tick(self) -> i64 {
        self.start_tick
            .saturating_add(self.duration_ticks.unwrap_or(0))
    }
}
impl Default for ChartData {
    fn default() -> Self {
        Self {
            format_version: 1,
            metadata: Metadata {
                title: "未命名".into(),
                artist: String::new(),
                charter: String::new(),
                difficulty_name: "Master".into(),
                difficulty_level: String::new(),
                audio_filename: "audio.wav".into(),
            },
            settings: Settings {
                key_count: 8,
                offset_ms: 0.0,
                default_note_speed: 8.0,
            },
            bpm_events: vec![BpmEvent {
                tick: 0,
                bpm: 120.0,
            }],
            time_signature_events: vec![TimeSignatureEvent {
                tick: 0,
                numerator: 4,
                denominator: 4,
            }],
            notes: Vec::new(),
        }
    }
}
impl ChartData {
    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.format_version == 1,
            "不支持的工程版本 {}",
            self.format_version
        );
        ensure!(
            matches!(self.settings.key_count, 6 | 8),
            "键数必须为 6 或 8"
        );
        ensure!(self.settings.offset_ms.is_finite(), "Offset 必须是有限数值");
        let speed = self.settings.default_note_speed;
        ensure!(
            (1.0..=10.0).contains(&speed) && (speed * 2.0).fract() == 0.0,
            "流速范围为 1–10，步进为 0.5"
        );
        let ext = self.metadata.audio_filename.strip_prefix("audio.");
        ensure!(
            ext.is_some_and(|s| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric())),
            "工程音频名必须为 audio.<扩展名>"
        );
        validate_ticks(self.bpm_events.iter().map(|e| e.tick))?;
        validate_ticks(self.time_signature_events.iter().map(|e| e.tick))?;
        ensure!(
            self.bpm_events
                .iter()
                .all(|e| e.bpm.is_finite() && e.bpm > 0.0 && (60.0 / e.bpm).is_finite()),
            "BPM 必须是有效正数"
        );
        ensure!(
            self.time_signature_events
                .iter()
                .all(|e| e.numerator > 0 && matches!(e.denominator, 2 | 4 | 8 | 16)),
            "拍号分子必须大于零，分母须为 2、4、8 或 16"
        );
        super::validate_notes(&self.notes, self.settings.key_count)
    }
}
fn validate_ticks(mut ticks: impl Iterator<Item = i64>) -> Result<()> {
    ensure!(ticks.next() == Some(0), "事件表首条记录必须在 tick 0");
    let mut previous = 0;
    for tick in ticks {
        ensure!(tick > previous, "事件 Tick 必须严格递增");
        previous = tick;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unordered_or_incomplete_event_tables() {
        let mut chart = ChartData::default();
        chart.bpm_events.push(BpmEvent { tick: 0, bpm: 60.0 });
        assert!(chart.validate().is_err());
        chart.bpm_events[1].tick = 1;
        chart.bpm_events[1].bpm = f64::NAN;
        assert!(chart.validate().is_err());
        chart.bpm_events.pop();
        chart.time_signature_events.clear();
        assert!(chart.validate().is_err());
    }
    #[test]
    fn rejects_overflowing_or_malformed_notes() {
        let mut chart = ChartData::default();
        for invalid in [
            Note::hold(0, 0, i64::MAX, 1),
            Note::hold(0, 0, 0, 0),
            Note::tap(0, 8, 0),
            Note::tap(0, 0, -1),
            Note {
                duration_ticks: Some(1),
                ..Note::tap(1, 0, 0)
            },
        ] {
            chart.notes = vec![invalid];
            assert!(chart.validate().is_err());
        }
    }
    #[test]
    fn note_json_contains_only_chart_data() {
        let null_duration =
            serde_json::json!({"id":1,"kind":"Tap","lane":0,"start_tick":0,"duration_ticks":null});
        assert!(serde_json::from_value::<Note>(null_duration).is_err());
        assert_eq!(
            serde_json::to_value(Note::tap(9, 1, 0)).unwrap(),
            serde_json::json!({"id":9,"kind":"Tap","lane":1,"start_tick":0})
        );
        assert_eq!(
            serde_json::to_value(Note::hold(3, 0, 1920, 120)).unwrap()["duration_ticks"],
            120
        );
    }
}
