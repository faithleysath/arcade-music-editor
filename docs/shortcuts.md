# Keyboard Shortcuts & Timeline Gestures

> On macOS use `⌘` (`Cmd`) and `⌥` (`Option`); on Linux and Windows use `Ctrl` and `Alt`.

## File & Project

| Shortcut | Action |
| --- | --- |
| `⌘/Ctrl + N` | New project (import audio file) |
| `⌘/Ctrl + O` | Open `.arcproj` project |
| `⌘/Ctrl + S` | Save |
| `⌘/Ctrl + Shift + S` | Save As |
| `⌘/Ctrl + E` | Export chart confirmation video (Premiere-style export dialog) |
| `⌘/Ctrl + W` | Close window (prompts if unsaved) |
| `⌘ + Q` | Quit editor (macOS) |

## Tools & Modes

| Shortcut | Action |
| --- | --- |
| `V` or `1` | Select tool (click, marquee, move, resize holds) |
| `A` | Select Forward tool (select from click to end of chart; hold `Shift` for single lane) |
| `2` | Tap note tool |
| `3` | Hold note tool (click and drag to set length) |
| `4` | Eraser tool |
| `Esc` | Cancel active drag, or clear selection and return to Select tool |

## Editing & Selection

| Shortcut / Gesture | Action |
| --- | --- |
| `⌘/Ctrl + Z` | Undo |
| `⌘/Ctrl + Shift + Z` or `⌘/Ctrl + Y` | Redo |
| `⌘/Ctrl + A` | Select all notes |
| `⌘/Ctrl + X` | Cut selected notes |
| `⌘/Ctrl + C` | Copy selected notes |
| `⌘/Ctrl + V` | Paste notes aligned to the current snapped playhead tick |
| `Delete` / `Backspace` | Delete selected notes |
| `Alt/⌥ + ↑` / `Alt/⌥ + ↓` | Nudge selected notes later / earlier by one snap grid cell |
| `Alt/⌥ + ←` / `Alt/⌥ + →` | Shift selected notes one lane left / right |
| **Right-click / Right-drag on notes** | Quick delete or swipe-erase multiple notes in any tool as one undo step (`Esc` cancels mid-drag; Eraser tool supports left-drag too) |
| **Drag empty space (Select tool)** | Rectangular marquee selection (intersects hold bodies) |
| **`Shift` + Click / Marquee** | Add to or toggle selection |
| **`Alt/⌥` + Drag selection** | Duplicate and drag selected notes |
| **`Shift` + Drag selection** | Lock movement to initial axis (time-only or lane-only) |
| **Drag Hold head or tail cap** | Trim start or release endpoint of a single Hold |

## Playback, Navigation & Grid

| Shortcut / Gesture | Action |
| --- | --- |
| `Space` | Play / Pause (with approach lead-in pre-roll) |
| `↑` / `↓` | Step playhead forward / backward by one snap cell (with forward/reverse audio scrubbing when paused) |
| `[` / `]` | Coarser / finer snap grid (`1/4` ↔ `1/64`) |
| **Mouse wheel on timeline** | Scrub timeline forward / backward (with forward/reverse audio scrubbing when paused) |
| **`⌘/Ctrl` + Mouse wheel** | Zoom timeline vertically around the judge line |
| **Click left time ruler** | Jump playhead directly to clicked position |
| **Drag center divider** | Resize split ratio between timeline (`20%–80%`) and radial preview |
| **Set A / Set B / Loop toggle** | Mark and loop a snapped A–B rehearsal region |

## Toolbar & Dialogs

- **BPM / Offset**: Quick dialog for initial BPM and global millisecond offset.
- **Measure BPM**: Tap along with `Space` or run full-track automatic tempo analysis with multi-section candidates.
- **Tempo & Time Signature (`变速与拍号`)**: Manage piecewise BPM changes and meter changes (`2/4`, `3/4`, `4/4`, `6/8`, etc.).
- **Metadata (`元数据`)**: Edit song title, artist, charter, difficulty name, and difficulty level with CJK IME support.
- **6K / 8K Toggle**: Switch between 6-key hexagonal and 8-key circular layouts (warns before removing lane 7–8 notes, fully undoable).
- **Export Video (`导出视频` / `⌘/Ctrl + E`)**:
  - `Space`: Play / Pause live Program Monitor preview inside the export dialog.
  - `I` / `O`: Mark custom In / Out points at the current monitor playhead.
  - `Esc`: Cancel an active render (cleaning up partial temp files) or close the export dialog.
