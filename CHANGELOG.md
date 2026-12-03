# Changelog

All notable changes to **Arcade Music Editor** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/faithleysath/arcade-music-editor/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.2.0
[0.1.0]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.1.0
