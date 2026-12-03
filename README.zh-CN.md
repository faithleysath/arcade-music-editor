<div align="center">

<img src="docs/assets/logo.svg" alt="Arcade Music Editor 图标" width="96" height="96" />

# Arcade Music Editor（圆形街机谱面编辑器）

**基于 Rust 与 GPUI 打造的原生 GPU 加速街机音游谱面编辑器，支持 8 键圆形与 6 键六边形径向预览。**

[简体中文](README.zh-CN.md) · [English](README.md) · [项目主页](https://faithleysath.github.io/arcade-music-editor/) · [写谱入门指南](docs/guide.zh-CN.md) · [`.arcproj` 格式规范](docs/format.md)

[![CI](https://github.com/faithleysath/arcade-music-editor/actions/workflows/ci.yml/badge.svg)](https://github.com/faithleysath/arcade-music-editor/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/faithleysath/arcade-music-editor?color=7DD3FC)](https://github.com/faithleysath/arcade-music-editor/releases)
[![License: MIT](https://img.shields.io/badge/License-MIT-FF58AD.svg)](LICENSE)
[![Rust 2024](https://img.shields.io/badge/Rust-2024_Edition-FFDA45.svg)](Cargo.toml)
[![Built with GPUI](https://img.shields.io/badge/UI-GPUI_0.2-41DCFF.svg)](https://www.gpui.rs/)

<br />

<img src="docs/assets/screenshot-8k-editor.png" alt="Arcade Music Editor — 8 键圆形模式实机界面，左侧波形与轨道时间线，右侧圆形径向预览" width="100%" />

</div>

---

## 核心特性

**Arcade Music Editor** 使用 **Rust** 和 Zed 开源的 GPU 加速 UI 框架 **[GPUI](https://www.gpui.rs/)** 原生编写，专为街机式径向音游写谱打造：

- **仅 ~8.9 MB 单一原生可执行文件** — 告别 Electron/WebView 内存开销，冷启动秒开，原生支持高分屏（Retina/HiDPI）硬件加速渲染。
- **类 Premiere 谱面确认视频导出（`⌘/Ctrl + E`）** — 内置实时预览监视器与入/出点（`I`/`O`）裁剪、一键切换 `1080p` / `720p` / `2K` / `1:1 方形` / `9:16 竖屏` 预设，支持 `MP4 (H.264/AAC)`、`MOV (ProRes)`、`WebM (VP9)` 及无需 FFmpeg 的 **`PNG 序列 + WAV`**；采用 `tiny-skia` + `rayon` 多核并行渲染（1080p 实测 >70 fps），可选谱面信息 HUD（曲名、谱师、难度、实时 Combo、BPM、进度条）与 48 kHz 音乐 + 打击音 + 节拍器离线精准混音。
- **8 键圆形 & 6 键六边形双布局** — 左侧轨道时间线 + 右侧实时径向预览可自由拖拽分屏（`20%–80%`）；支持 `1.0–10.0`（步进 `0.5`）预览流速、同押自动变色与引导弧、击打余晖，切换键数带安全确认且可一键撤销。
- **无锁采样级实时音频引擎** — 通过 Symphonia 原生解码 `WAV` / `MP3` / `FLAC` / `OGG` / `M4A` / `AAC`；音频回调线程零分配（`ArcSwap` + 单调 `Playhead`），内置实时合成打击音、强弱拍节拍器、`0.25× / 0.5× / 0.75× / 1.0×` 慢放、起播前置预卷以及吸附到网格的 **A–B 区间循环**。
- **类 Premiere 效率时间线编辑** — `1920 TPQ` 高精度时间网格（支持 `1/4` 至 `1/64` 吸附）、多级金字塔立体声波形图、矩形框选（接触 Hold 条身即选中）、向后选择（`A`）、`Shift` 锁轴平移、`Option/Alt` 拖动复制、Hold 首尾端点直接修剪、对齐播放头的跨段粘贴，以及自动拒绝同轨重叠的多步撤销/重做。
- **内置测速与变速拍号工具** — **测量 BPM** 弹窗融合手动空格敲拍（中位数抗漏拍滤波）与后台全曲/分段自动 BPM 分析，配合 **变速与拍号** 表格轻松驾驭多段变速与 `2/4`、`3/4`、`4/4`、`6/8` 等复杂拍号；元数据输入框原生支持中文 IME 输入法组合编辑。
- **自包含、防损坏的 `.arcproj` 工程包** — 将严格校验的 `chart.json` 与原始音频一并打包为标准 ZIP 文件，保存采用「临时文件 + `fsync` + 原子替换」，避免意外中断导致工程损坏。

---

## 界面一览

<table>
  <tr>
    <td width="50%">
      <img src="docs/assets/screenshot-export-video.png" alt="类 Premiere 谱面确认视频导出弹窗实机截图" />
      <p align="center"><b>谱面确认视频导出</b> — 类 Premiere 双栏预览监视器与入/出点裁剪、多分辨率预设、HUD 叠加、音轨混音与实时渲染进度。</p>
    </td>
    <td width="50%">
      <img src="docs/assets/screenshot-6k-editor.png" alt="6 键六边形径向模式实机截图" />
      <p align="center"><b>6 键六边形模式</b> — 六边形外框与平边判定键，电光青单点、琥珀色同押与 Hold 长条。</p>
    </td>
  </tr>
  <tr>
    <td colspan="2" align="center">
      <img src="docs/assets/screenshot-bpm-measure.png" alt="测量 BPM 弹窗实机截图" width="72%" />
      <p align="center"><b>测量 BPM 工具</b> — 实时敲拍测速与后台全曲 / 分段候选 BPM 检测一键联动。</p>
    </td>
  </tr>
</table>

---

## 安装与运行

### 直接下载预编译版本

前往 [**GitHub Releases**](https://github.com/faithleysath/arcade-music-editor/releases/latest) 下载对应系统的原生压缩包（支持 **macOS Apple Silicon / Intel**、**Linux x86_64**、**Windows x86_64**）。

> **macOS 提示：** 当前预编译包尚未进行苹果公证签名。如首次运行被系统拦截，可在终端执行 `xattr -dr com.apple.quarantine ./arcade-music-editor`，或在访达中右键 → **打开**。

### 从源码编译

需要 **Rust 1.85+**（Rust 2024 Edition）。Linux 环境下请先安装 ALSA、GTK3、Vulkan/Wayland/X11 及 `libclang` 开发包（详见 [CONTRIBUTING.md](CONTRIBUTING.md#development-prerequisites)）。

```bash
git clone https://github.com/faithleysath/arcade-music-editor.git
cd arcade-music-editor
cargo run --release --locked
```

也支持直接通过命令行打开指定 `.arcproj` 工程：

```bash
arcade-music-editor path/to/my-song.arcproj
```

不带参数直接启动会自动载入内置合成练习曲（**折射练习**），开箱即可体验播放、时间线编辑与圆盘预览。

---

## 常用快捷键速查

> macOS 使用 `⌘` / `⌥`，Linux 与 Windows 使用 `Ctrl` / `Alt`。完整操作列表见 [docs/shortcuts.md](docs/shortcuts.md)。

| 功能 | 快捷键 / 手势 |
| --- | --- |
| 播放 / 暂停（含前置预卷） | `Space` |
| 按当前吸附格步进播放头 | `↑` / `↓` |
| 调整网格吸附精度（`1/4` ↔ `1/64`） | `[` / `]` |
| 工具切换：选择 / 向后选择 / Tap / Hold / 橡皮擦 | `V` 或 `1` / `A` / `2` / `3` / `4` |
| 框选 / 追加或反选 | 空白处拖动 / `Shift` + 框选或单击 |
| 复制整组音符 / 锁定时间或轨道轴 | `⌥/Alt` + 拖动 / `Shift` + 拖动 |
| 微调选中音符（时间 / 轨道） | `⌥/Alt + ↑ ↓` / `⌥/Alt + ← →` |
| 剪切 / 复制 / 粘贴到播放头 | `⌘/Ctrl + X` / `C` / `V` |
| 滚动时间线 / 围绕判定线缩放 | 鼠标滚轮 / `⌘/Ctrl` + 鼠标滚轮 |
| 撤销 / 重做 | `⌘/Ctrl + Z` / `⌘/Ctrl + Shift + Z`（或 `Y`） |
| 新建（导入音频）/ 打开 / 保存 / 另存为 | `⌘/Ctrl + N` / `O` / `S` / `Shift + S` |
| 导出谱面确认视频（`MP4`/`MOV`/`WebM`/`PNG+WAV`） | `⌘/Ctrl + E` |

---

## 架构与模块化复用

项目按 Cargo Feature 划分为四层清晰架构，既可作为桌面端直接运行，也可作为 Rust 库嵌入第三方谱面解析/校验/视频渲染工具：

```mermaid
flowchart LR
  UI["ui (GPUI)<br/>轨道画布 · 径向预览 · 弹窗 · IME"]
  EXPORT["export<br/>tiny-skia · cosmic-text · rayon · 离线混音 · FFmpeg"]
  AUDIO["audio<br/>Symphonia · 波形金字塔 · 测速 · 无锁引擎"]
  MODEL["model<br/>ChartData · TempoMap · NoteIndex · 规则与历史"]
  PROJ["project<br/>原子化 .arcproj ZIP 读写"]

  UI --> EXPORT
  UI --> AUDIO
  UI --> MODEL
  UI --> PROJ
  EXPORT --> AUDIO
  EXPORT --> MODEL
  AUDIO --> MODEL
  PROJ --> MODEL
```

- **纯数据与工程层**（`cargo test --no-default-features`）：仅含 `model` 与 `project`，零图形/音频依赖。
- **无头音频分析层**（`cargo test --no-default-features --features audio`）：增加多格式解码、波形峰值金字塔、BPM 分段分析与无设备播放调度。
- **无头视频导出层**（`cargo test --no-default-features --features export`）：增加 `tiny-skia` 矢量帧渲染器、48 kHz 离线混音与 FFmpeg / PNG 序列导出管道。
- **完整桌面编辑器**（`cargo test`）：包含完整 GPUI 交互界面与 112 项单元/渲染/交互/视频导出/音频对齐测试。

---

## 相关文档

- [**写谱入门指南（中文）**](docs/guide.zh-CN.md) · [**Charting Guide (English)**](docs/guide.md)
- [**完整快捷键与时间线手势表**](docs/shortcuts.md)
- [**`.arcproj` 工程与 `chart.json` 格式规范**](docs/format.md)
- [**贡献指南**](CONTRIBUTING.md) · [**更新日志**](CHANGELOG.md) · [**安全策略**](SECURITY.md)

---

## 开源许可

本项目采用 [MIT 协议](LICENSE) 开源 © 2026 [faithleysath](https://github.com/faithleysath)。
