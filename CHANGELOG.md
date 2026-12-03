# Changelog

All notable changes to **Arcade Music Editor** will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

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

[Unreleased]: https://github.com/faithleysath/arcade-music-editor/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/faithleysath/arcade-music-editor/releases/tag/v0.1.0
