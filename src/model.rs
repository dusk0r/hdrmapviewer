//! Loading and format sniffing. Dispatches to a per-format backend and
//! produces a format-independent [`LoadedImage`].

use crate::gainmap::GainMapMetadata;
use crate::jpeg_segments::{self, Segment, APP2};
use crate::{avif, colorspace, exif, heif, iso21496, iso21496_meta, jxl, mpf, rotate, xmp};
use image::{imageops, GrayImage, RgbImage};
use std::path::{Path, PathBuf};

/// Gain map resampled (bilinear) to the base image size, samples in [0, 1].
pub struct GainMap {
    pub width: u32,
    pub height: u32,
    /// Native (pre-upscale) dimensions of the decoded gain-map image.
    pub native_width: u32,
    pub native_height: u32,
    /// Single-channel samples in `[0, 1]` (for 3-channel maps: per-pixel average
    /// across R, G, B for luminance/gain histogram compatibility).
    pub samples: Vec<f32>,
    /// Independent `[R, G, B]` samples in `[0, 1]` for 3-channel RGB gain maps
    /// (`None` for 1-channel monochrome gain maps — zero extra memory).
    pub rgb_samples: Option<Vec<[f32; 3]>>,
}

pub struct LoadedImage {
    pub path: PathBuf,
    pub format: String,
    /// Total file size in bytes (compressed).
    pub file_bytes: usize,
    /// Detected color space of the base image (e.g. `Display P3 (ICC)`, `sRGB (nclx)`).
    pub color_space: Option<String>,
    /// Detected alternate/HDR color space when present (e.g. Display P3 ICC on
    /// the gain-map JPEG or `colr` on a `tmap` item).
    pub alt_color_space: Option<String>,
    /// SDR base rendition, 8-bit sRGB.
    pub base: RgbImage,
    /// Gain map (resampled to base size) if present.
    pub gain_map: Option<GainMap>,
    /// Compressed size of the gain map in bytes (JPEG: MPF item length,
    /// AVIF: iloc extent of the gain-map item, JXL: codestream length in jhgm).
    pub gain_map_bytes: Option<usize>,
    /// Parsed `hdrgm:` metadata if present.
    pub metadata: Option<GainMapMetadata>,
    /// Raw key/value metadata for the info panel.
    pub raw_meta: Vec<(String, String)>,
    /// Raw ISO 21496-1 APP2 payload if present.
    pub iso21496_raw: Option<Vec<u8>>,
}

impl LoadedImage {
    /// Working color space in which the gain map should be evaluated.
    pub fn gain_color_space(&self) -> colorspace::GainColorSpace {
        let use_base = self
            .metadata
            .as_ref()
            .map(|m| m.use_base_colour_space)
            .unwrap_or(true);
        colorspace::resolve_gain_color_space(
            use_base,
            self.color_space.as_deref(),
            self.alt_color_space.as_deref(),
        )
    }

    /// RGB primaries of the decoded base image.
    pub fn base_primaries(&self) -> colorspace::ColorPrimaries {
        colorspace::ColorPrimaries::from_description(self.color_space.as_deref())
    }

    /// Effective RGB primaries of the HDR rendition (alternate color space when
    /// `use_base_colour_space == false`, otherwise the base image's primaries).
    pub fn hdr_primaries(&self) -> colorspace::ColorPrimaries {
        match self.gain_color_space() {
            colorspace::GainColorSpace::AlternateDisplayP3 => colorspace::ColorPrimaries::DisplayP3,
            colorspace::GainColorSpace::Base => self.base_primaries(),
        }
    }

    /// By how much percent the gain map makes the file bigger, relative to the
    /// rest of the file (everything compressed): `gm / (file - gm) * 100`.
    pub fn gain_map_size_percent(&self) -> Option<f32> {
        let gm = self.gain_map_bytes?;
        let rest = self.file_bytes.checked_sub(gm)?;
        if rest == 0 {
            return None;
        }
        Some(gm as f32 / rest as f32 * 100.0)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Format {
    Jpeg,
    Avif,
    Heif,
    Jxl,
    Unknown,
}

pub fn sniff(data: &[u8]) -> Format {
    if data.len() >= 3 && data[0] == 0xFF && data[1] == 0xD8 && data[2] == 0xFF {
        return Format::Jpeg;
    }
    if data.len() >= 12 && &data[4..8] == b"ftyp" {
        // ISOBMFF: HEIF brands -> HEIC, AVIF brands (or unknown) -> AVIF path
        return if crate::heif::is_heif_brand(data) {
            Format::Heif
        } else {
            Format::Avif
        };
    }
    if data.len() >= 12 && &data[0..12] == b"\x00\x00\x00\x0C\x4A\x58\x4C\x20\x0D\x0A\x87\x0A" {
        return Format::Jxl; // JXL container signature box
    }
    if data.len() >= 2 && data[0] == 0xFF && data[1] == 0x0A {
        return Format::Jxl; // raw JXL codestream
    }
    Format::Unknown
}

pub fn load(path: &Path) -> Result<LoadedImage, String> {
    let data = std::fs::read(path).map_err(|e| format!("Lesefehler: {e}"))?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    load_from_bytes(&name, &data)
}

/// Load from an in-memory buffer (used by the wasm web version).
pub fn load_from_bytes(name: &str, data: &[u8]) -> Result<LoadedImage, String> {
    match sniff(data) {
        Format::Jpeg => load_jpeg(Path::new(name), data),
        Format::Avif => avif::load_avif(Path::new(name), data),
        Format::Heif => heif::load_heif(Path::new(name), data),
        Format::Jxl => jxl::load_jxl(Path::new(name), data),
        Format::Unknown => Err("unbekanntes Bildformat".into()),
    }
}

/// Resample a 1-channel gain map to the base image size (bilinear) and normalize to [0,1].
pub fn build_gain_map(gray: GrayImage, w: u32, h: u32) -> GainMap {
    let (native_width, native_height) = gray.dimensions();
    let resized = imageops::resize(&gray, w, h, imageops::FilterType::Triangle);
    let samples = resized.iter().map(|&v| v as f32 / 255.0).collect();
    GainMap {
        width: w,
        height: h,
        native_width,
        native_height,
        samples,
        rgb_samples: None,
    }
}

/// Resample a 3-channel RGB gain map to the base image size (bilinear) and normalize to [0,1].
pub fn build_gain_map_rgb(rgb: RgbImage, w: u32, h: u32) -> GainMap {
    let (native_width, native_height) = rgb.dimensions();
    let resized = imageops::resize(&rgb, w, h, imageops::FilterType::Triangle);
    let raw = resized.as_raw();
    let n = (w as usize) * (h as usize);
    let mut samples = Vec::with_capacity(n);
    let mut rgb_samples = Vec::with_capacity(n);
    for px in raw.as_chunks::<3>().0 {
        let r = px[0] as f32 / 255.0;
        let g = px[1] as f32 / 255.0;
        let b = px[2] as f32 / 255.0;
        samples.push((r + g + b) / 3.0);
        rgb_samples.push([r, g, b]);
    }
    GainMap {
        width: w,
        height: h,
        native_width,
        native_height,
        samples,
        rgb_samples: Some(rgb_samples),
    }
}

fn load_jpeg(path: &Path, data: &[u8]) -> Result<LoadedImage, String> {
    let segments = jpeg_segments::parse_segments(data)?;

    let mut xmp = xmp::extract_xmp(&segments)
        .map(|x| xmp::parse_xmp(&x))
        .unwrap_or_default();
    let mut iso21496_raw = iso21496::find(&segments);

    // --- locate the gain-map JPEG bytes ---
    let mut gm_bytes: Option<&[u8]> = None;
    let mut mpf_count = 0usize;
    for s in &segments {
        if s.marker == APP2 && s.payload.starts_with(mpf::MPF_MAGIC) {
            if let Some(entries) = mpf::parse_mpf(&s.payload) {
                mpf_count = entries.len();
                for e in &entries {
                    if e.offset != 0 && e.size >= 4 {
                        let abs = s.file_offset + 4 + e.offset as usize;
                        let end = abs + e.size as usize;
                        if end <= data.len() && &data[abs..abs + 2] == b"\xFF\xD8" {
                            gm_bytes = Some(&data[abs..end]);
                            break;
                        }
                    }
                }
            }
        }
    }
    // Fallback: Adobe GContainer style - gain map appended at end of file,
    // length taken from XMP Container Item:Length.
    if gm_bytes.is_none() {
        if let Some(len) = xmp
            .items
            .iter()
            .find(|i| i.semantic == "GainMap")
            .and_then(|i| i.length)
        {
            let len = len as usize;
            if len >= 4
                && len <= data.len()
                && &data[data.len() - len..data.len() - len + 2] == b"\xFF\xD8"
            {
                gm_bytes = Some(&data[data.len() - len..]);
            }
        }
    }

    // Ultra-HDR / ISO 21496-1 JPEGs store the full `hdrgm:*` XMP and binary
    // ISO 21496-1 APP2 payload inside the secondary (gain-map) JPEG, while the
    // primary JPEG typically carries only `hdrgm:Version` and the container
    // directory. Merge the gain-map metadata on top of the primary XMP.
    let mut alt_color_space: Option<String> = None;
    if let Some(bytes) = gm_bytes {
        if let Ok(gm_segments) = jpeg_segments::parse_segments(bytes) {
            alt_color_space = colorspace::from_jpeg_segments(&gm_segments);
            if let Some(gm_xml) = xmp::extract_xmp(&gm_segments) {
                let gm_xmp = xmp::parse_xmp(&gm_xml);
                xmp.hdrgm_multichannel |= gm_xmp.hdrgm_multichannel;
                for (k, v) in gm_xmp.hdrgm {
                    xmp.hdrgm.insert(k, v);
                }
                for (k, v) in gm_xmp.hdrgm_channels {
                    xmp.hdrgm_channels.insert(k, v);
                }
                for (k, v) in gm_xmp.raw {
                    if let Some(existing) = xmp.raw.iter_mut().find(|(ek, _)| ek == &k) {
                        existing.1 = v;
                    } else {
                        xmp.raw.push((k, v));
                    }
                }
            }
            if let Some(gm_iso) = iso21496::find(&gm_segments) {
                iso21496_raw = Some(gm_iso);
            }
        }
    }

    // Prefer XMP `hdrgm:*`; fall back to binary ISO 21496-1 Annex C.2 metadata
    // so ISO-21496-1-only JPEGs without Adobe XMP are still supported.
    let iso_meta = iso21496_raw
        .as_deref()
        .and_then(|raw| iso21496_meta::parse_annex_c2(raw).ok())
        .map(|(m, _)| m);
    let metadata = match GainMapMetadata::from_hdrgm_with_channels(&xmp.hdrgm, &xmp.hdrgm_channels)
    {
        Some(mut m) => {
            if let Some(im) = &iso_meta {
                m.use_base_colour_space = im.use_base_colour_space;
                if im.multichannel {
                    m.multichannel = true;
                    if m.channels.is_none() {
                        m.channels = im.channels;
                    }
                }
            }
            m.multichannel |= xmp.hdrgm_multichannel;
            Some(m)
        }
        None => iso_meta,
    };

    let color_space = colorspace::from_jpeg_segments(&segments)
        .or_else(|| exif::color_space_from_segments(&segments).map(str::to_string));

    // --- EXIF orientation (applied to base image AND gain map) ---
    let orient = exif::orientation(&segments).unwrap_or(1);

    // --- decode base image (first JPEG in the file) ---
    let base_dec = image::load_from_memory(data)
        .map_err(|e| format!("Basis-JPEG kann nicht dekodiert werden: {e}"))?
        .to_rgb8();
    let base = if orient == 1 {
        base_dec
    } else {
        rotate::apply_orientation(&base_dec, orient)
    };

    // --- decode gain map and resample to base size (bilinear) ---
    let is_multichannel = metadata.as_ref().is_some_and(|m| m.multichannel);
    let gain_map = match gm_bytes {
        Some(bytes) => {
            let dyn_img = image::load_from_memory(bytes)
                .map_err(|e| format!("Gain-Map-JPEG kann nicht dekodiert werden: {e}"))?;
            let (w, h) = base.dimensions();
            if is_multichannel {
                let g_dec = dyn_img.to_rgb8();
                let g = if orient == 1 {
                    g_dec
                } else {
                    rotate::apply_orientation(&g_dec, orient)
                };
                Some(build_gain_map_rgb(g, w, h))
            } else {
                let g_dec = dyn_img.to_luma8();
                let g = if orient == 1 {
                    g_dec
                } else {
                    rotate::apply_orientation(&g_dec, orient)
                };
                Some(build_gain_map(g, w, h))
            }
        }
        None => None,
    };

    let mut raw_meta: Vec<(String, String)> = Vec::new();
    if orient != 1 {
        raw_meta.push((
            "EXIF-Orientierung".into(),
            format!(
                "{} (wurde angewendet)",
                exif::orientation_description(orient)
            ),
        ));
    }
    raw_meta.push(("MPF-Einträge".into(), mpf_count.to_string()));
    raw_meta.push((
        "ISO-21496-1 APP2".into(),
        match &iso21496_raw {
            Some(r) => format!("vorhanden ({} Bytes)", r.len()),
            None => "nicht vorhanden".into(),
        },
    ));
    raw_meta.extend(xmp.raw.iter().cloned());
    for it in &xmp.items {
        raw_meta.push((
            format!("Container Item ({})", it.semantic),
            format!(
                "Mime={}, Length={}",
                it.mime,
                it.length
                    .map(|l| l.to_string())
                    .unwrap_or_else(|| "-".into())
            ),
        ));
    }

    Ok(LoadedImage {
        path: path.to_path_buf(),
        format: "JPEG".into(),
        file_bytes: data.len(),
        color_space,
        alt_color_space,
        base,
        gain_map,
        gain_map_bytes: gm_bytes.map(|b| b.len()),
        metadata,
        raw_meta,
        iso21496_raw,
    })
}

/// Keep the segment type import used by helpers above explicit.
#[allow(dead_code)]
fn _seg_type(_: &Segment) {}
