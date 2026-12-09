//! hdrmapviewer library: format-independent Ultra-HDR (ISO 21496-1) parsing,
//! gain-map math, analysis and rendering.
//!
//! Implemented pure-Rust backends: JPEG (XMP `hdrgm` + APP2 MPF + APP2
//! `urn:iso:std:iso:ts:21496:-1`), AVIF (`tmap`/`auxC` + `avif-rust`),
//! HEIF/HEIC (`tmap`/`auxC`/Apple HDRGainMap + `heic-rs`), and JPEG XL
//! (`jhgm` + `jxl-oxide`). See `docs/ARCHITECTURE.md`.

pub mod analyze;
pub mod app;
pub mod avif;
pub mod colorspace;
pub mod exif;
pub mod gainmap;
pub mod heif;
pub mod hist_widget;
pub mod i18n;
pub mod iso21496;
pub mod iso21496_meta;
pub mod isobmff;
pub mod jpeg_segments;
pub mod jxl;
pub mod model;
pub mod mpf;
pub mod render;
pub mod rotate;
pub mod xmp;
