#![cfg(feature = "audio")]

use anyhow::Result;
use arcade_music_editor::{
    audio::AudioData,
    model::{BpmEvent, ChartData, Note, NoteColor, NoteIndex, RadialState, radial_state},
};

#[test]
fn a_device_free_editor_can_seek_and_stays_paused() -> Result<()> {
    let audio = std::sync::Arc::new(AudioData::from_stereo(vec![0.0; 20], 10)?);
    let engine = arcade_music_editor::audio::Engine::without_device(audio, &ChartData::default());
    assert!(engine.device_error().is_some());
    engine.seek(0.5);
    engine.toggle();
    assert!(!engine.is_playing());
    assert_eq!(engine.time(), 0.5);
    engine.seek(2.0);
    assert_eq!(engine.time(), 1.0);
    Ok(())
}

#[test]
fn tempo_change_aligns_pcm_transients_chord_heads_and_hold_release() -> Result<()> {
    let mut chart = ChartData::default();
    chart.settings.offset_ms = 125.0;
    chart.bpm_events.push(BpmEvent {
        tick: 1920,
        bpm: 60.0,
    });
    chart.notes = vec![
        Note::hold(1, 0, 2880, 960),
        Note::tap(2, 1, 2880),
        Note::tap(3, 2, 3840),
    ];
    chart.validate()?;
    let rate = 8_000;
    let mut pcm = vec![0.0; 2 * rate as usize * 2];
    // 0.125 s lead-in + one 120 BPM beat + half a 60 BPM beat = frame 9000.
    // The hold releases half a beat later, at frame 13000.
    for frame in [9000, 13000] {
        pcm[2 * frame] = 1.0;
        pcm[2 * frame + 1] = -1.0;
    }
    let audio = AudioData::from_stereo(pcm, rate)?;
    let index = NoteIndex::new(&chart);
    for entry in index.visible(0.0, 2.0) {
        let now = entry.start_sec;
        assert_eq!(audio.amplitude(now, now + 1.0 / f64::from(rate)), 1.0);
        let expected = if entry.note.start_tick == 2880 {
            NoteColor::Yellow
        } else {
            NoteColor::Blue
        };
        assert_eq!(entry.color, expected);
        let visual = radial_state(entry.note.kind, now, entry.end_sec, now, 3.0);
        assert!(matches!(
            visual,
            Some(
                RadialState::Flash { intensity: 1.0 }
                    | RadialState::Hold {
                        head: 1.0,
                        pressed: true,
                        ..
                    }
            )
        ));
    }
    assert_eq!(audio.amplitude(1.0, 1.1), 0.0);
    Ok(())
}
