# Changelog

All notable changes to **Arcade Music Editor** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.1] - 2026-12-03

### Fixed

- **Video Export Startup Crash**:
  - Removed the illegal `window.request_animation_frame()` call inside `start_video_export` that panicked in GPUI (`Window::current_view()` outside render/prepaint/paint) immediately after picking an output file or clicking **开始导出**; `cx.notify()` now hands off animation-frame polling cleanly to `poll_dialog_runtime` during `Editor::render`.
  - Filtered empty parent paths before passing an initial directory to the native save dialog in `choose_export_output`.
  - Guarded the offline `export_video` worker with `catch_unwind` so unexpected worker panics surface as an error state instead of leaving the export modal stuck.
  - Added GPUI regression tests covering click-triggered export, post-async-file-picker export, and FFmpeg MP4 export through the export dialog.

## [0.3.0] - 2026-12-03

### Added

- **Paused Forward & Reverse Audio Scrubbing**:
  - Scrolling the timeline with mouse wheel/trackpad or stepping with `↑` / `↓` while paused now drives lock-free varispeed audio scrubbing (`0.35×–3.0×`, forward and reverse) across the traversed audio span with click-free attack/release ramps and hitsound triggering on crossed notes.
  - Resuming playback, pausing, or jumping directly via ruler/seek bar immediately silences any active scrub tail.
- **Continuous Right-Click & Eraser Drag-to-Erase**:
  - Right-clicking any note deletes it in any tool, and holding right-click (or left-click in the Eraser tool) while dragging sweeps continuously across multiple Tap and Hold notes using segment intersection so fast swipes never skip narrow notes.
  - Swept notes disappear live in both timeline and radial preview canvases, commit as a single Undo step on release (including releases outside the track canvas), and can be cancelled cleanly with `Esc`; hovering with the Eraser tool highlights the target note.
- **Live Cursor Note Projection in Radial Preview**:
  - Hovering with Tap (`2`) or Hold (`3`), dragging a new Hold, or dragging/copying notes now projects the ghost note directly onto the right-hand 6K/8K radial preview canvas using the exact `RadialTiming` radius, scale, shape, and chord color (including 8K yellow chord guide rings, full-size judge-line projection, and red conflict tinting).
  - Notes positioned beyond the current approach window render a subtle center spawn-origin indicator and lane guide ray so lane alignment stays clear before the note enters flight.

## [0.2.0] - 2026-12-03

### Added

- **Premiere Pro-style Chart Confirmation Video Export (`⌘/Ctrl + E` or `导出视频` toolbar button)**:
  - **Interactive Program Monitor**: Live aspect-ratio faithful preview (`16:9`, `1:1`, `9:16`) with draggable work-area scrubber, In/Out gold markers, real-time playback (`Space`), frame-stepping (`-1s`, `-1帧`, `+1帧`, `+1s`), and Premiere-style Mark In / Mark Out (`I` / `O`).
  - **Presets & Formats**: Built-in `1080p 60fps`, `720p 60fps`, `2K 60fps`, `1:1 Square`, and `9:16 Vertical` presets; supports `MP4 (H.264 + AAC, BT.709, +faststart)`, `MOV (ProRes 422)`, `WebM (VP9 + Opus)`, and zero-dependency **`PNG Sequence + 16-bit WAV`** export (works even without FFmpeg installed).
  - **High-speed offline renderer (`src/export/`)**: Pure-Rust SIMD `tiny-skia` + `cosmic-text` + `rayon` parallel batch frame rendering with 1:1 visual parity to the editor preview stage, optional broadcast confirmation HUD (title, artist, charter, difficulty/mode pills, live auto-play combo, live BPM, measure:beat, progress bar, timecode), and non-destructive export note speed override.
  - **Sample-accurate offline audio mixer**: 48 kHz stereo PCM resampling with exact chord-accented 8K/6K hitsounds, optional metronome, independent BGM / hitsound gain controls, automatic approach lead-in pre-roll, and post-EOF afterglow/audio tail.
  - **Live encoding telemetry & safe output**: Real-time progress bar, render FPS / realtime multiplier, elapsed & ETA readouts, instant cooperative cancellation with automatic temp-file cleanup, atomic output replacement, and post-export **Reveal in Finder/Explorer** & **Open Video** actions.
  - **Automatic FFmpeg discovery**: Auto-detects FFmpeg across `PATH`, app directory, Homebrew, WinGet, Scoop, and Chocolatey, plus manual binary path selection and platform install hints.
- **New `--features export` headless Cargo feature tier**: Enables programmatic offline rendering and audio mixing without GPUI desktop dependencies, validated in CI alongside `core`, `audio`, and `desktop`.

## [0.1.0] - 2026-12-03

### Added

- **Native GPU-accelerated desktop editor** powered by [GPUI](https://www.gpui.rs/), featuring a resizable split workspace with a scrolling vertical lane timeline and live radial preview canvas.
- **6-key hexagonal & 8-key circular arcade layouts** with chord highlighting (single-note blue vs. simultaneous chord yellow), radial approach timing (`1.0–10.0` speed in `0.5` steps), hit receptor afterglow, and safe key-count conversion with confirmation.
- **Precision timeline authoring**:
  - Tap (`2`), Hold (`3`), Select (`V`/`1`), Select Forward (`A`), and Eraser (`4`) tools, plus right-click quick delete.
  - Marquee selection (including hold-body intersection), Shift additive selection, Shift axis-locked dragging, Option/Alt drag-to-duplicate, direct hold head/tail endpoint trimming, and Esc drag cancellation.
  - Clipboard cut/copy/paste aligned to the snapped playhead tick, keyboard nudging (`Alt + Arrow`), bounded multi-step undo/redo, and automatic same-lane overlap rejection.
  - Beat/measure grid with `1920` ticks per quarter note and snap divisors from `1/4` to `1/64` (`[` / `]`), plus mip-pyramid stereo waveform rendering synchronized to recording time.
- **Sample-accurate real-time audio engine**:
  - Multi-format decoding via Symphonia (`WAV`, `MP3`, `OGG`/`Vorbis`, `FLAC`, `M4A`/`MP4`/`AAC`).
  - Lock-free audio thread (`ArcSwap` + monotonic `Playhead`) with synthesized hitsounds, downbeat/beat metronome, variable playback speed (`0.25×` / `0.5×` / `0.75×` / `1.0×`), lead-in pre-roll, and A–B loop regions.
  - Graceful device-free fallback so editing and seeking continue cleanly when audio output is unavailable.
- **Tempo & timing tools**:
  - Built-in **Measure BPM** dialog combining interactive Tap BPM (median-filtered outlier rejection) and background onset-correlation tempo analysis with multi-section candidate detection.
  - Piecewise BPM change and time signature event tables (`2/4`, `3/4`, `4/4`, `6/8`, etc.), global millisecond offset, and chart metadata editor with CJK IME support.
  - Out-of-bounds note detection and repair workflow for notes placed beyond audio EOF.
- **Atomic `.arcproj` project archives**:
  - Self-contained ZIP packages bundling validated `chart.json` (format v1) alongside the original audio file, written atomically via temporary file + `fsync` + rename.
  - Built-in practice chart (`折射练习`) synthesized on startup for immediate exploration.
- **Modular library crate** with `desktop`, `audio`, and `--no-default-features` (pure chart model + archive) Cargo feature tiers.

[Unreleased]: https://github.com/faithleysath/arcade-music-editor/compare/v0.3.1...HEAD
[0.3.1]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.3.1
[0.3.0]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.3.0
[0.2.0]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.2.0
[0.1.0]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.1.0
