<div align="center">

<img src="docs/assets/logo.svg" alt="Arcade Music Editor Logo" width="96" height="96" />

# Arcade Music Editor

**A native, GPU-accelerated rhythm game chart editor for 8-key circular & 6-key hexagonal radial arcade layouts — written in Rust with GPUI.**

[English](README.md) · [简体中文](README.zh-CN.md) · [Project Website](https://faithleysath.github.io/arcade-music-editor/) · [Charting Guide](docs/guide.md) · [`.arcproj` Format Spec](docs/format.md)

[![CI](https://github.com/faithleysath/arcade-music-editor/actions/workflows/ci.yml/badge.svg)](https://github.com/faithleysath/arcade-music-editor/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/faithleysath/arcade-music-editor?color=7DD3FC)](https://github.com/faithleysath/arcade-music-editor/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-FF58AD.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024_Edition-FFDA45.svg)](Cargo.toml)
[![Built with GPUI](https://img.shields.io/badge/UI-GPUI_0.2-41DCFF.svg)](https://www.gpui.rs/)

<br />

<img src="docs/assets/screenshot-8k-editor.png" alt="Arcade Music Editor — 8-key circular workspace with timeline waveform and radial preview" width="100%" />

</div>

---

## Why Arcade Music Editor?

Most rhythm-game chart editors are either browser-bound wrappers or tightly coupled to legacy toolchains. **Arcade Music Editor** is engineered from the ground up in **Rust** on top of Zed's GPU-accelerated **[GPUI](https://www.gpui.rs/)** framework:

- **~8.9 MB single native binary** — zero Electron/WebView runtime overhead, instant startup, crisp Retina/HiDPI rendering.
- **Premiere-style Chart Confirmation Video Export (`⌘/Ctrl + E`)** — live aspect-ratio preview monitor with `I`/`O` In/Out range trimming, `1080p`/`720p`/`2K`/`1:1`/`9:16` presets, `MP4 (H.264/AAC)`, `MOV (ProRes)`, `WebM (VP9)`, and zero-dependency `PNG Sequence + WAV`, multi-core `tiny-skia` + `rayon` rendering (>70 fps @ 1080p), broadcast HUD overlay (title, difficulty, live combo, BPM, progress bar), and sample-accurate 48 kHz music + hitsound + metronome mix.
- **Dual radial layouts (8K Circular & 6K Hexagonal)** — live radial approach preview (`1.0–10.0` note speed in `0.5` steps) with chord guide arcs, receptor hit afterglow, and safe, undoable layout conversion.
- **Lock-free real-time audio engine** — multi-format Symphonia decoding (`WAV`, `MP3`, `FLAC`, `OGG`, `M4A`/`AAC`) with `ArcSwap` schedule updates, sample-accurate `Playhead` interpolation, synthesized hitsounds, downbeat/beat metronome, `0.25×–1.0×` playback rate, lead-in pre-roll, and snapped **A–B loop** rehearsal.
- **Premiere-inspired timeline workflow** — 1920 TPQ beat grid (`1/4` to `1/64` snap), mip-pyramid stereo waveform, rectangular marquee selection (including Hold bodies), `Select Forward (A)`, `Shift` axis-locked dragging, `Alt/Option` drag-to-duplicate, direct Hold cap trimming, clipboard paste aligned to playhead, and atomic multi-step undo/redo.
- **Built-in BPM Measurement & Variable Tempo** — combine manual `Space`-tap BPM (median-filtered against missed beats) with background onset-correlation tempo analysis and multi-section candidates, plus full piecewise BPM & time-signature event tables (`2/4`, `3/4`, `4/4`, `6/8`, etc.).
- **Self-contained, crash-safe `.arcproj` archives** — ZIP packages bundling strictly validated `chart.json` alongside original audio bytes, persisted atomically via `tempfile` + `fsync` + `rename`.

---

## Visual Tour

<table>
  <tr>
    <td width="50%">
      <img src="docs/assets/screenshot-export-video.png" alt="Premiere Pro-style Chart Confirmation Video Export dialog with live monitor and settings" />
      <p align="center"><b>Chart Confirmation Video Export</b> — Live Program Monitor with In/Out scrubbing, presets, HUD toggle, audio mix &amp; FFmpeg / PNG+WAV output.</p>
    </td>
    <td width="50%">
      <img src="docs/assets/screenshot-6k-editor.png" alt="6-key hexagonal radial mode" />
      <p align="center"><b>6-Key Hexagonal Mode</b> — Flat-side hexagonal receptors, electric cyan single notes, amber chords &amp; hold rails.</p>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/assets/screenshot-bpm-measure.png" alt="Measure BPM dialog with tap and automatic segmented analysis" width="72%" />
      <p align="center"><b>Measure BPM Tool</b> — Real-time Tap BPM paired with automatic whole-track &amp; per-section tempo detection.</p>
    </td>
  </tr>
</table>

---

## Installation

### Download Pre-built Binaries

Grab the latest native build for **macOS (Apple Silicon / Intel)**, **Linux (x86_64)**, or **Windows (x86_64)** from [**GitHub Releases**](https://github.com/faithleysath/arcade-music-editor/releases/latest).

> **macOS note:** Release builds are currently unsigned. If macOS Gatekeeper blocks the first launch, run `xattr -dr com.apple.quarantine ./arcade-music-editor` or right-click → **Open**.

### Build from Source

Requires **Rust 1.85+** (Rust 2024 edition). On Linux, install ALSA, GTK3, Vulkan/Wayland/X11, and `libclang` headers first (see [CONTRIBUTING.md](CONTRIBUTING.md#development-prerequisites)).

```bash
git clone https://github.com/faithleysath/arcade-music-editor.git
cd arcade-music-editor
cargo run --release --locked
```

You can also open an existing `.arcproj` file directly from the command line:

```bash
arcade-music-editor path/to/my-song.arcproj
```

Launching with no arguments opens the built-in synthesized practice chart (**折射练习**) so you can explore playback, timeline editing, and radial preview immediately.

---

## Essential Shortcuts

> Use `⌘` / `⌥` on macOS and `Ctrl` / `Alt` on Linux & Windows. See [docs/shortcuts.md](docs/shortcuts.md) for the complete reference.

| Action | Shortcut / Gesture |
| --- | --- |
| Play / Pause (with approach lead-in) | `Space` |
| Step playhead by one snap cell | `↑` / `↓` |
| Change snap divisor (`1/4` ↔ `1/64`) | `[` / `]` |
| Switch tools: Select / Select Forward / Tap / Hold / Eraser | `V` or `1` / `A` / `2` / `3` / `4` |
| Marquee select / additive select | Drag empty space / `Shift` + Drag or Click |
| Duplicate selection / lock drag axis | `Alt/⌥` + Drag / `Shift` + Drag |
| Nudge selection (time / lane) | `Alt/⌥ + ↑ ↓` / `Alt/⌥ + ← →` |
| Cut / Copy / Paste to playhead | `⌘/Ctrl + X` / `C` / `V` |
| Scrub timeline / Zoom at judge line | Mouse wheel / `⌘/Ctrl` + Mouse wheel |
| Undo / Redo | `⌘/Ctrl + Z` / `⌘/Ctrl + Shift + Z` (or `Y`) |
| New (import audio) / Open / Save / Save As | `⌘/Ctrl + N` / `O` / `S` / `Shift + S` |
| Export chart confirmation video (`MP4`/`MOV`/`WebM`/`PNG+WAV`) | `⌘/Ctrl + E` |

---

## Architecture & Modular Crate

The repository is structured into five cleanly separated modules gated by Cargo features:

```mermaid
flowchart LR
  UI["ui (GPUI)<br/>Timeline · Radial Canvas · Dialogs · IME"]
  EXPORT["export<br/>tiny-skia · cosmic-text · rayon · Audio Mix · FFmpeg"]
  AUDIO["audio<br/>Symphonia · Peak Pyramid · Tempo · Lock-Free Engine"]
  MODEL["model<br/>ChartData · TempoMap · NoteIndex · Rules · History"]
  PROJ["project<br/>Atomic .arcproj ZIP Archive"]

  UI --> EXPORT
  UI --> AUDIO
  UI --> MODEL
  UI --> PROJ
  EXPORT --> AUDIO
  EXPORT --> MODEL
  AUDIO --> MODEL
  PROJ --> MODEL
```

| Cargo Feature Tier | Command | Included Modules |
| --- | --- | --- |
| **Core only** (`--no-default-features`) | `cargo test --no-default-features` | `model` + `project` (zero GUI/audio deps — ideal for CLI tools, validators, or converters) |
| **Headless audio** (`--features audio`) | `cargo test --no-default-features --features audio` | Core + Symphonia decoding, waveform peak pyramid, onset BPM analysis, playback clock |
| **Headless video export** (`--features export`) | `cargo test --no-default-features --features export` | Audio + `tiny-skia` vector frame renderer, 48 kHz offline hitsound mixer, FFmpeg / PNG+WAV encoder |
| **Full desktop app** (default `desktop`) | `cargo test` | Full GPUI desktop editor (112 unit, visual, interaction, export & audio-alignment tests) |

---

## Documentation

- [**Charting Guide (English)**](docs/guide.md) · [**写谱入门指南（中文）**](docs/guide.zh-CN.md) — End-to-end guide from importing an audio file to shipping a verified `.arcproj` chart.
- [**Keyboard Shortcuts & Gestures**](docs/shortcuts.md) — Every binding, modifier drag, and toolbar control.
- [**`.arcproj` Format Specification**](docs/format.md) — ZIP archive layout, `chart.json` v1 schema, tick/BPM math, validation invariants, and radial motion equations.
- [**Contributing Guide**](CONTRIBUTING.md) · [**Changelog**](CHANGELOG.md) · [**Security Policy**](SECURITY.md)

---

## Roadmap

- [ ] Real-time 6K/8K keyboard playtest input & timing judgement feedback in preview mode
- [ ] English / bilingual UI localization switch (current desktop UI is in Simplified Chinese)
- [ ] Additional chart format importers & exporters
- [ ] Code-signed macOS `.dmg` & Windows installers

Have an idea or charting pain point? Open a [Feature Request](https://github.com/faithleysath/arcade-music-editor/issues/new?template=feature_request.yml) or join [GitHub Discussions](https://github.com/faithleysath/arcade-music-editor/discussions).

---

## License

Licensed under the [MIT License](LICENSE) © 2026 [faithleysath](https://github.com/faithleysath).
