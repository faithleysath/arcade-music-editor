# Contributing to Arcade Music Editor

Thank you for your interest in contributing to **Arcade Music Editor**! Contributions of all kinds—bug reports, feature ideas, documentation improvements, chart tooling, and pull requests—are warmly welcome.

## Development Prerequisites

- **Rust toolchain**: Rust 1.85+ (supports Rust 2024 edition; tested on current stable `rustc`). Install via [rustup](https://rustup.rs/).
- **Platform build dependencies**:
  - **macOS**: Xcode Command Line Tools (`xcode-select --install`).
  - **Linux (Debian/Ubuntu)**:
    ```bash
    sudo apt-get update
    sudo apt-get install -y \
      pkg-config clang libclang-dev \
      libasound2-dev libfontconfig1-dev libgtk-3-dev \
      libwayland-dev libvulkan-dev \
      libxcb1-dev libxcb-shape0-dev libxcb-xfixes0-dev \
      libxkbcommon-dev libxkbcommon-x11-dev
    ```
  - **Windows**: Visual Studio Build Tools (C++ workload) with Windows SDK.

## Repository Layout

```text
src/
├── main.rs          # Desktop binary entry point
├── lib.rs           # Crate feature gates (default: desktop -> audio -> core)
├── model/           # Pure chart schema, tick/BPM/meter timing, rules, index, undo history
├── project/         # Atomic .arcproj ZIP archive reader/writer
├── audio/           # Symphonia decoder, waveform mip pyramid, tempo analyzer, lock-free engine
└── ui/              # GPUI editor view, timeline & radial canvases, dialogs, IME text field
tests/
└── audio_alignment.rs  # End-to-end audio/tempo alignment integration tests
```

## Running Tests and Checks

Before opening a pull request, verify all three feature tiers, formatting, and lints:

```bash
# 1. Code formatting
cargo fmt --all -- --check

# 2. Linting (zero warnings)
cargo clippy --all-targets -- -D warnings

# 3. Tests across feature tiers
cargo test --no-default-features
cargo test --no-default-features --features audio
cargo test
```

## Pull Request Guidelines

1. **Fork and branch** from `main` using a descriptive branch name (`feat/...`, `fix/...`, `docs/...`).
2. **Keep changes focused**: one logical change per PR. Include regression tests for bug fixes and new behavior (the codebase includes unit tests for `model`, `project`, and `audio`, plus GPUI visual/interaction tests in `src/ui/*_tests.rs`).
3. **Preserve audio-thread & archive guarantees**:
   - Real-time audio callbacks in `src/audio/engine.rs` must remain lock-free and allocation-free.
   - `.arcproj` saves must preserve atomic write semantics (`tempfile` + `sync_all` + `persist`).
4. **Update documentation** (`README.md`, `README.zh-CN.md`, `docs/`, or `CHANGELOG.md`) when adding user-visible features or changing shortcuts/formats.

## Reporting Issues

- For bugs, use the **Bug Report** issue template and include your OS, version, audio format, and minimal reproduction steps.
- For security issues, please follow [SECURITY.md](SECURITY.md) instead of opening a public issue.
