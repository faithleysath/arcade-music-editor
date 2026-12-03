# `.arcproj` Project Format Specification (v1)

An **Arcade Music Editor** project file (`.arcproj`) is a standard ZIP archive bundling chart data and its source audio file together so every chart stays self-contained and portable.

## Archive Structure

```text
my-song.arcproj (ZIP archive)
├── chart.json         # Deflate-compressed UTF-8 JSON (format_version = 1)
└── audio.<ext>        # Stored uncompressed (original audio bytes)
```

- **`chart.json`** is compressed using `Deflated`.
- **`audio.<ext>`** is stored using `Stored` (no redundant recompression of MP3/FLAC/OGG/AAC/WAV).
- `audio_filename` in `metadata` **must** match `audio.<ext>` where `<ext>` consists only of ASCII alphanumeric characters (e.g., `audio.wav`, `audio.mp3`, `audio.flac`, `audio.m4a`, `audio.ogg`).
- Saves are atomic: the editor writes to a hidden sibling `.arcproj.tmp` file, calls `sync_all()` on both file and parent directory (on Unix), and atomically replaces the destination.

## `chart.json` Schema

All structs use `#[serde(deny_unknown_fields)]`, so unknown fields are rejected during deserialization.

```json
{
  "format_version": 1,
  "metadata": {
    "title": "Refraction Practice",
    "artist": "Example Artist",
    "charter": "Charter Name",
    "difficulty_name": "Master",
    "difficulty_level": "13+",
    "audio_filename": "audio.wav"
  },
  "settings": {
    "key_count": 8,
    "offset_ms": 0.0,
    "default_note_speed": 8.0
  },
  "bpm_events": [
    { "tick": 0, "bpm": 120.0 }
  ],
  "time_signature_events": [
    { "tick": 0, "numerator": 4, "denominator": 4 }
  ],
  "notes": [
    { "id": 1, "kind": "Tap", "lane": 0, "start_tick": 960 },
    { "id": 2, "kind": "Hold", "lane": 3, "start_tick": 1920, "duration_ticks": 1920 }
  ]
}
```

### Timing & Tick Resolution

- **Resolution**: `TICKS_PER_BEAT = 1920` ticks per quarter note (a whole note is `7680` ticks).
- **Supported snap divisors**: `1/4`, `1/8`, `1/12`, `1/16`, `1/24`, `1/32`, `1/48`, `1/64` (every divisor divides `7680` evenly).
- **BPM conversion**: BPM is measured in quarter notes per minute:

  $$\Delta t_{\text{sec}} = \frac{\Delta \text{tick}}{1920 \times \text{BPM} / 60}$$

- **`offset_ms`**: Global millisecond shift applied to `tick = 0`. A positive offset shifts the chart later in the audio recording (for example, `+1000.0` aligns beat 1 of measure 1 with `1.000 s` of the audio).

### Validation Rules

Every chart is validated on load and before save (`ChartData::validate`):

| Field | Constraint |
| --- | --- |
| `format_version` | Must be `1`. |
| `settings.key_count` | Must be `6` (hexagonal) or `8` (circular). |
| `settings.offset_ms` | Must be a finite `f64`. |
| `settings.default_note_speed` | Range `1.0..=10.0` in `0.5` increments. |
| `metadata.audio_filename` | Must start with `audio.` followed by non-empty ASCII alphanumeric extension. |
| `bpm_events` | First event at `tick == 0`; strictly increasing `tick`; finite positive `bpm` with finite `60.0 / bpm`. |
| `time_signature_events` | First event at `tick == 0`; strictly increasing `tick`; `numerator > 0`; `denominator` in `{2, 4, 8, 16}`. |
| `notes` | Unique `id`; `lane < key_count`; `start_tick >= 0`; `Tap` omits `duration_ticks`; `Hold` requires `duration_ticks > 0` without `i64` overflow; no overlapping intervals on the same lane (`prev.end_tick < next.start_tick`). |
| Audio EOF boundary | When saving with decoded audio duration available, all note start and end times must lie within the audio duration. |

## Radial Layout & Motion Law

Lanes are indexed clockwise starting from the top-right sector:

$$\theta(\text{lane}, K) = -\frac{\pi}{2} + \frac{\pi}{K} + \text{lane} \cdot \frac{2\pi}{K}$$

- **8-key circular (`K = 8`)**: 8 receptors placed on a circle; single notes render in `#FF58AD` (pink) and chords (`>= 2` notes sharing the same `start_tick`) render in `#FFDA45` (yellow) with a connecting guide ring.
- **6-key hexagonal (`K = 6`)**: 6 receptors centered on the flat sides of a regular hexagon; single notes render in `#41DCFF` (cyan) and chords render in `#FFAD43` (amber).

## Using `arcade-music-editor` as a Rust Library

If you want to parse, validate, or generate `.arcproj` charts in your own Rust tool without pulling in GUI or audio dependencies, depend on the crate with `default-features = false`:

```toml
[dependencies]
arcade-music-editor = { git = "https://github.com/faithleysath/arcade-music-editor", default-features = false }
```

Enable `features = ["audio"]` if you also want Symphonia decoding, waveform peak pyramids, onset-based tempo analysis, or the headless playback schedule.
