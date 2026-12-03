use super::{ChartData, Chords, Note, NoteColor, NoteKind, TempoMap};

/// Per-lane intervals are disjoint, so both start and end times are ordered.
/// Rebuild on chart edits and share the same derived colors between both canvases.
#[derive(Clone, Copy, Debug)]
pub struct TimedNote {
    pub note: Note,
    pub start_sec: f64,
    pub end_sec: f64,
    pub color: NoteColor,
}
impl TimedNote {
    pub fn exceeds_audio(&self, duration: f64) -> bool {
        // Heads are scheduled in [0, EOF); a release on EOF is still visible.
        self.start_sec >= duration || self.end_sec > duration
    }

    pub fn boundary_message(&self, duration: f64) -> String {
        format!(
            "第 {} 轨 {:?} #{} 到 {:.3} 秒，超出可播放范围（曲尾 {:.3} 秒）",
            self.note.lane + 1,
            self.note.kind,
            self.note.id,
            self.end_sec,
            duration
        )
    }
}

pub struct NoteIndex {
    lanes: Vec<Vec<TimedNote>>,
    pub tempo: TempoMap,
    pub taps: usize,
    pub holds: usize,
}
impl NoteIndex {
    pub fn new(chart: &ChartData) -> Self {
        let mut lanes = vec![Vec::new(); usize::from(chart.settings.key_count)];
        let tempo = chart.tempo_map();
        let chords = Chords::new(&chart.notes);
        let mut taps = 0;
        for &note in &chart.notes {
            taps += usize::from(note.kind == NoteKind::Tap);
            lanes[usize::from(note.lane)].push(TimedNote {
                note,
                start_sec: tempo.tick_to_sec(note.start_tick),
                end_sec: tempo.tick_to_sec(note.end_tick()),
                color: chords.color(note.start_tick),
            });
        }
        for lane in &mut lanes {
            lane.sort_unstable_by_key(|entry| entry.note.start_tick);
        }
        Self {
            lanes,
            tempo,
            taps,
            holds: chart.notes.len() - taps,
        }
    }
    pub fn past_end(&self, duration: f64) -> impl Iterator<Item = TimedNote> {
        self.lanes.iter().flat_map(move |lane| {
            let first = lane.partition_point(|entry| !entry.exceeds_audio(duration));
            lane[first..].iter().copied()
        })
    }

    pub fn visible(&self, from: f64, through: f64) -> impl Iterator<Item = &TimedNote> {
        self.lanes.iter().flat_map(move |lane| {
            let first = lane.partition_point(|n| n.end_sec < from);
            lane[first..]
                .iter()
                .take_while(move |n| n.start_sec <= through)
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visibility_includes_sustaining_holds_and_closed_boundaries() {
        let chart = ChartData {
            notes: vec![
                Note::tap(1, 1, 1920),
                Note::hold(2, 0, 0, 7680),
                Note::tap(3, 1, 3840),
            ],
            ..Default::default()
        };
        let index = NoteIndex::new(&chart);
        assert_eq!(
            index
                .visible(0.5, 0.5)
                .map(|n| n.note.id)
                .collect::<Vec<_>>(),
            vec![2, 1]
        );
        assert_eq!(index.visible(1.5, 1.7).count(), 1);
        assert_eq!(index.visible(2.1, 9.0).count(), 0);
    }
}
