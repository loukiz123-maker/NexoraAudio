//! Палитра и метрики интерфейса (тёмная тема).

/// ARGB-цвет.
pub type Color = u32;

pub const BG: Color = 0xFF14161A;
pub const PANEL: Color = 0xFF1D2026;
pub const PANEL_LIGHT: Color = 0xFF262A32;
pub const BORDER: Color = 0xFF3A3F4A;
pub const TEXT: Color = 0xFFE8EAED;
pub const TEXT_DIM: Color = 0xFF9AA0A6;
pub const ACCENT: Color = 0xFF4C8DFF;
pub const ACCENT_DIM: Color = 0xFF2A4A8A;
pub const DANGER: Color = 0xFFE2574C;
pub const OK: Color = 0xFF43A047;
pub const WARN: Color = 0xFFE0A030;

pub const CLIP_A: Color = 0xFF2F6FEB;
pub const CLIP_B: Color = 0xFF3FA34D;
pub const CLIP_SELECTED: Color = 0xFFFFC94D;
pub const WAVEFORM: Color = 0xFFDDE7FF;
pub const PLAYHEAD: Color = 0xFFFF5F52;
pub const RULER: Color = 0xFF22262E;

pub const TOOLBAR_H: i32 = 40;
pub const RULER_H: i32 = 26;
pub const STATUS_H: i32 = 26;
pub const TRANSPORT_H: i32 = 56;
pub const TRACK_H: i32 = 96;
pub const HEADER_W: i32 = 172;
pub const METER_W: i32 = 12;

/// Пикселей на секунду таймлайна (уровень масштаба — в App).
pub const PX_PER_SEC_BASE: f64 = 80.0;
