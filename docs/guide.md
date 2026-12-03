# Charting Guide: From Audio File to Your First Chart

This guide walks through creating your first 6-key or 8-key radial chart in **Arcade Music Editor**.

## 1. Import Audio & Pick a Layout

1. Launch `arcade-music-editor`. On first launch, it opens the built-in practice chart (**折射练习**) so you can test playback and preview immediately.
2. Press `⌘N` (macOS) or `Ctrl+N` (Linux/Windows) to import an audio file (`WAV`, `MP3`, `FLAC`, `OGG`, `M4A`/`AAC`).
3. Click **`键数 8K` / `键数 6K`** on the toolbar to select **8-key circular** or **6-key hexagonal** layout.

## 2. Align Tempo & Offset

Before placing notes, make sure the grid matches the music:

1. Click **测量 BPM** (`Measure BPM`) to open the tempo tool.
2. Tap `Space` along with the main pulse, or run automatic background analysis to inspect both overall and per-section BPM candidates.
3. Turn on the **节拍器** (`Metronome`) and listen to both the beginning and later sections of the song:
   - **Consistently early or late everywhere**: Adjust **Offset (`偏移`)** in the **BPM / 偏移** dialog. Positive values shift tick `0` later in the audio (e.g. `+1000 ms` puts measure 1 beat 1 at `1.000 s`).
   - **Aligned at first, drifts later**: Refine the BPM across a longer span (16+ measures).
   - **Aligned until a specific section changes speed**: Add a BPM event in **变速与拍号** (`Tempo & Time Signature`) at the exact transition tick.
   - **Pulse matches, but downbeats (`1`) feel shifted**: Re-check the first measure offset, or add a time signature event (`3/4`, `6/8`, etc.).

## 3. Place Tap & Hold Notes

- Set grid snap density with `[` / `]` (`1/4` for beats, `1/8` for half-beats, `1/16` for sixteenth subdivisions, up to `1/64`).
- Press **`2`** (Tap tool) and click any lane on the timeline to place a Tap note. While moving the cursor over the lanes, the right radial preview projects the ghost note at its actual position, scale, and shape (or as a subtle center spawn hint when beyond the approach window).
- Press **`3`** (Hold tool), click the start tick, and drag upward to the release tick to create a Hold note.
- Right-click any note—or hold right-click and sweep across notes—in any tool to erase continuously as a single undo step (the Eraser tool `4` supports left-drag sweeping too).
- Two or more notes starting on the exact same tick are automatically highlighted as a **chord** (yellow in 8K, amber in 6K) with a radial chord arc in the circular preview.

## 4. Arrange & Refine Efficiently

- Press **`V`** (or `1`) for the Select tool:
  - Drag across empty timeline space to marquee-select phrases (intersecting a Hold body selects it too).
  - Hold **`Alt/⌥`** while dragging a selection to duplicate a chorus or motif to another bar.
  - Hold **`Shift`** while dragging to lock movement to either time-only or lane-only.
  - Drag the top or bottom cap of a single Hold to adjust its start or release tick.
  - Use **`Alt/⌥ + Arrow keys`** to nudge selected notes by one snap cell or one lane.
- Press **`A`** (`Select Forward`) and click a tick to select everything from that point to the end of the chart (`Shift`-click limits to one lane).
- Use **`⌘C` / `⌘X` / `⌘V`** (`Ctrl` on Linux/Windows) to copy/cut phrases and paste them directly onto the snapped playhead position.

## 5. Rehearse & Verify

- Press **`Space`** to preview in the radial canvas alongside real-time audio.
- Toggle **打击音** (`Hitsound`) to verify onset alignment by ear, and slow down with **播放倍速** (`0.25×` / `0.5×` / `0.75×`) to inspect dense streams.
- Use **设 A** / **设 B** / **循环** (`A–B Loop`) on the bottom transport bar to loop tricky phrases without manually seeking.
- Check **预览流速** (`1.0–10.0`) to evaluate chart readability at different radial approach speeds.
- Press **`⌘S` / `Ctrl+S`** to save everything into a single self-contained `.arcproj` file.

## 6. Export a Chart Confirmation Video

When you are ready to share your chart on Bilibili, YouTube, Discord, or QQ:

1. Press **`⌘E` / `Ctrl+E`** or click **导出视频** (`Export Video`) on the toolbar.
2. Inspect your framing inside the **Preview Monitor**: scrub the timeline bar, press **`Space`** to audition audio + hitsounds, or press **`I` / `O`** to mark a custom In/Out clip range (or select your existing **A–B Loop**).
3. Choose a preset (`1080p 60fps`, `720p 60fps`, `2K 60fps`, `1:1 Square`, or `9:16 Vertical`), output format (`MP4 H.264/AAC`, `MOV ProRes`, `WebM VP9`, or zero-dependency `PNG Sequence + WAV`), export note speed, HUD toggle, and BGM / hitsound mix levels.
4. Click **选择位置并导出** (`Choose Location & Export`). Watch live frame progress and speed, then click **在文件夹中显示** (`Reveal in Folder`) or **打开播放** (`Open Video`) once complete.

> **FFmpeg note:** `MP4`, `MOV`, and `WebM` encoding uses your local `ffmpeg` binary (auto-detected from `PATH`, Homebrew, WinGet, Scoop, or custom path). Without FFmpeg installed, you can still export **PNG Sequence + WAV** natively and import it straight into Premiere Pro, After Effects, or DaVinci Resolve.
