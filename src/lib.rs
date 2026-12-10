//! hdrmapviewer library: format-independent Ultra-HDR (ISO 21496-1) parsing,
//! gain-map math, analysis, rendering, and egui UI.
//!
//! Pure-Rust format backends implementing [`model::FormatBackend`]:
//! JPEG (`jpeg`), AVIF (`avif`), HEIF/HEIC (`heif`), and JPEG XL (`jxl`).
//! See `docs/ARCHITECTURE.md`.

// Public API used by GUI entry points, CLI (`hdrinfo`), integration tests, and tools.
pub mod analyze;
pub mod app;
pub mod colorspace;
pub mod exif;
pub mod gainmap;
pub mod heif;
pub mod i18n;
pub mod iso21496;
pub mod iso21496_meta;
pub mod isobmff;
pub mod jpeg_segments;
pub mod jxl;
pub mod model;
pub mod mpf;
pub mod png;
pub mod render;
pub mod xmp;

// Internal implementation modules (kept crate-private so rustc catches dead code).
pub(crate) mod avif;
pub(crate) mod hist_widget;
pub(crate) mod jpeg;
pub(crate) mod rotate;
