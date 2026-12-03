pub mod audio_mix;
pub mod config;
pub mod encoder;
pub mod layout;
pub mod renderer;

pub use audio_mix::{mix_audio_to_wav, render_mixed_stereo};
pub use config::{
    ExportConfig, ExportFormat, ExportPreset, ExportRange, QualityPreset, ResolvedTimeline,
    format_bytes, suggested_export_name,
};
pub use encoder::{
    ExportOutcome, ExportProgress, ExportStage, ExportSummary, FfmpegInfo, build_ffmpeg_args,
    detect_ffmpeg, export_video, ffmpeg_install_hint, open_media_file, probe_ffmpeg,
    reveal_in_file_manager,
};
pub use layout::{
    ACCENT_HEX, BG_HEX, CARD_BG_HEX, CARD_BORDER_HEX, ComboIndex, FACE_HEX, FrameLayout,
    FrameOrientation, HudSnapshot, KEY_LABELS, MUTED_HEX, SUBTLE_HEX, WHITE_HEX, accent_for_keys,
    format_bpm, format_timecode, note_hex, spawn_opacity, visible_states,
};
pub use renderer::VideoRenderer;
