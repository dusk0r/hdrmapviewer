//! HEIF/HEIC backend (pure Rust via `heic-rs`) on top of the shared ISOBMFF
//! container parser in [`crate::isobmff`].
//!
//! Gain map detection supports:
//! - ISO 21496-1 `tmap` derived items and ISO `auxC` auxiliary items (shared via `isobmff`)
//! - Apple HDR gain map `auxC` items (`urn:com:apple:photo:2020:aux:hdrgainmap`
//!   + XMP `HDRGainMapHeadroom` or EXIF Apple MakerNote tags 33 & 48)
//!
//! Gain-map items (both `hvc1` and `grid`, 4:0:0 monochrome as well as 4:2:0+)
//! are decoded directly from the container via `heic-rs` and aligned with
//! `clap`/`irot`/`imir`.

use crate::colorspace;
use crate::exif;
use crate::gainmap::{GainCurve, GainMapMetadata};
use crate::isobmff::{self, make_box, IsoContainer};
use crate::model::{DecodedImage, FormatBackend, RawGainMap};
use crate::xmp;
use image::{GrayImage, RgbImage};

pub const APPLE_AUXC_URN: &[u8] = b"urn:com:apple:photo:2020:aux:hdrgainmap";

pub struct HeifBackend;

impl FormatBackend for HeifBackend {
    fn decode(data: &[u8]) -> Result<DecodedImage, String> {
        decode_heif(data)
    }
}

fn decode_heif_rgb(data: &[u8]) -> Result<RgbImage, String> {
    let opts = heic_rs::DecodeOptions::default()
        .with_layout(heic_rs::PixelLayout::Rgb8)
        .with_alpha(false);
    let img =
        heic_rs::decode(data, &opts).map_err(|e| format!("HEIF-Dekode fehlgeschlagen: {e}"))?;
    RgbImage::from_raw(img.width, img.height, img.data)
        .ok_or_else(|| "HEIF: ungültige Bildgrösse".to_string())
}

/// Shared HEVC frame / grid-tile decoding + inherited orientation transform
/// collection for both monochrome and 3-channel RGB HEIF gain maps.
fn decode_heif_gain_frame(
    data: &[u8],
    gm_id: u32,
    base_id: u32,
) -> Result<
    (
        heic_rs::hevc::Frame,
        Option<heic_rs::props::colr::Nclx>,
        Vec<heic_rs::Transform>,
    ),
    String,
> {
    let ctx = heic_rs::context::Context::open(data)
        .map_err(|e| format!("HEIF-Container konnte nicht geöffnet werden: {e}"))?;
    let props = ctx
        .props(gm_id)
        .map_err(|e| format!("HEIF Gain-Map-Properties: {e}"))?;

    let decode_coded =
        |id: u32, p: &heic_rs::props::ItemProps<'_>| -> Result<heic_rs::hevc::Frame, String> {
            let hvcc = p
                .hvcc
                .as_ref()
                .ok_or_else(|| format!("HEIF Gain-Map-Item {id} hat kein hvcC"))?;
            let raw = ctx
                .item_data(id)
                .map_err(|e| format!("HEIF Gain-Map-Daten ({id}): {e}"))?;
            let nals = hvcc
                .split_nals(&raw)
                .map_err(|e| format!("HEIF Gain-Map NAL-Split: {e}"))?;
            let params = hvcc.parameter_sets();
            if params.is_empty() {
                return Err("HEIF Gain-Map hvcC enthält keine Parameter-Sets".into());
            }
            let frame = heic_rs::hevc::decode_still(&params, &nals)
                .map_err(|e| format!("HEIF Gain-Map HEVC-Dekode: {e}"))?;
            frame
                .validate()
                .map_err(|e| format!("HEIF Gain-Map ungültiger Frame: {e}"))?;
            Ok(frame)
        };

    let frame = match ctx
        .grid(gm_id)
        .map_err(|e| format!("HEIF Gain-Map Grid: {e}"))?
    {
        Some((grid, tiles)) => {
            let mut decoded = Vec::with_capacity(tiles.len());
            for tile_id in tiles {
                let tp = ctx
                    .props(tile_id)
                    .map_err(|e| format!("HEIF Gain-Map Tile-Properties: {e}"))?;
                decoded.push(decode_coded(tile_id, &tp)?);
            }
            heic_rs::grid::compose(&grid, &decoded, heic_rs::DEFAULT_MAX_PIXELS)
                .map_err(|e| format!("HEIF Gain-Map Grid-Compose: {e}"))?
        }
        None => decode_coded(gm_id, &props)?,
    };

    // Apply transformative properties (`clap`, `irot`, `imir`) in `ipma` order.
    // If the gain map itself carries no rotation/mirror, inherit rotate/mirror
    // from the base item so overlays stay aligned on portrait photos.
    let mut transforms = props.transforms.clone();
    let gm_has_orient = transforms.iter().any(|t| {
        matches!(
            t,
            heic_rs::Transform::Rotate(_) | heic_rs::Transform::Mirror(_)
        )
    });
    if !gm_has_orient {
        if let Ok(base_props) = ctx.props(base_id) {
            for t in &base_props.transforms {
                if matches!(
                    t,
                    heic_rs::Transform::Rotate(_) | heic_rs::Transform::Mirror(_)
                ) {
                    transforms.push(*t);
                }
            }
        }
    }

    Ok((frame, props.nclx, transforms))
}

/// Decode a HEIF gain-map item (`hvc1` or `grid`, including 4:0:0 monochrome)
/// directly to its raw full-range 8-bit luma plane, then apply transforms.
fn decode_heif_gain_map(data: &[u8], gm_id: u32, base_id: u32) -> Result<GrayImage, String> {
    let (frame, _, transforms) = decode_heif_gain_frame(data, gm_id, base_id)?;

    // Extract raw full-range luma plane directly (no limited-range expansion,
    // no colour-matrix distortion). Handles 4:0:0 monochrome as well as 4:2:0+.
    let w = frame.width as usize;
    let h = frame.height as usize;
    let stride = frame.y_stride as usize;
    let mut gray = Vec::with_capacity(w * h);
    let max_val = ((1u32 << frame.bit_depth.clamp(8, 16)) - 1).max(1);
    for y in 0..h {
        let row = &frame.y[y * stride..y * stride + w];
        if frame.bit_depth <= 8 {
            for &s in row {
                gray.push(s.min(255) as u8);
            }
        } else {
            for &s in row {
                gray.push((((s as u32) * 255 + max_val / 2) / max_val).min(255) as u8);
            }
        }
    }

    let img = heic_rs::Image {
        data: gray,
        width: frame.width,
        height: frame.height,
        layout: heic_rs::PixelLayout::Gray8,
    };
    let transformed = heic_rs::transform::apply_all(img, &transforms)
        .map_err(|e| format!("HEIF Gain-Map Transform: {e}"))?;
    GrayImage::from_raw(transformed.width, transformed.height, transformed.data)
        .ok_or_else(|| "HEIF Gain-Map: ungültige Bildgrösse".to_string())
}

/// Decode a HEIF gain-map item (`hvc1` or `grid`) as 3-channel RGB (used when
/// `multichannel == true`), applying its transformative properties.
fn decode_heif_gain_map_rgb(data: &[u8], gm_id: u32, base_id: u32) -> Result<RgbImage, String> {
    let (frame, nclx_opt, transforms) = decode_heif_gain_frame(data, gm_id, base_id)?;
    let mut nclx = nclx_opt.unwrap_or_default();
    nclx.range = heic_rs::Range::Full;
    let img = heic_rs::color::convert(
        &frame,
        None,
        nclx,
        heic_rs::PixelLayout::Rgb8,
        heic_rs::DEFAULT_MAX_PIXELS,
        None,
    )
    .map_err(|e| format!("HEIF Gain-Map RGB-Konvertierung: {e}"))?;

    let transformed = heic_rs::transform::apply_all(img, &transforms)
        .map_err(|e| format!("HEIF Gain-Map Transform: {e}"))?;
    RgbImage::from_raw(transformed.width, transformed.height, transformed.data)
        .ok_or_else(|| "HEIF Gain-Map: ungültige Bildgrösse".to_string())
}

/// Split an Annex-B HEVC codestream into NAL units (3- and 4-byte start codes).
pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    let mut starts: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if i + 4 <= data.len()
            && data[i] == 0
            && data[i + 1] == 0
            && data[i + 2] == 0
            && data[i + 3] == 1
        {
            starts.push((i, i + 4));
            i += 4;
        } else if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push((i, i + 3));
            i += 3;
        } else {
            i += 1;
        }
    }
    let mut nals = Vec::new();
    for (k, &(_, s)) in starts.iter().enumerate() {
        let e = if k + 1 < starts.len() {
            starts[k + 1].0
        } else {
            data.len()
        };
        if e > s {
            nals.push(&data[s..e]);
        }
    }
    nals
}

/// Build an `hvcC` property box from parameter-set NALs (VPS/SPS/PPS).
pub fn hvcc_box(param_sets: &[(u8, &[u8])], nal_length_size: u8) -> Vec<u8> {
    let mut body = Vec::new();
    body.push(1); // configurationVersion
    body.extend_from_slice(&[0u8; 20]); // profile/level fields
    body.push(0xFC | (nal_length_size - 1)); // reserved + lengthSizeMinusOne
    body.push(param_sets.len() as u8); // numOfArrays
    for (nal_type, d) in param_sets {
        body.push(nal_type & 0x3F);
        body.extend_from_slice(&1u16.to_be_bytes()); // numNalus
        body.extend_from_slice(&(d.len() as u16).to_be_bytes());
        body.extend_from_slice(d);
    }
    make_box(b"hvcC", &body)
}

/// Convert an Annex-B HEVC codestream into `(hvcC box, length-prefixed item
/// payload)` the way a HEIF muxer would (used by `tools/prepare_samples.rs`).
pub fn annex_b_to_item(annex_b: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let mut param_sets: Vec<(u8, Vec<u8>)> = Vec::new();
    let mut payload = Vec::new();
    for nal in split_annex_b(annex_b) {
        let nal_type = (nal[0] >> 1) & 0x3F;
        if (32..=34).contains(&nal_type) {
            param_sets.push((nal_type, nal.to_vec()));
        } else {
            payload.extend_from_slice(&(nal.len() as u32).to_be_bytes());
            payload.extend_from_slice(nal);
        }
    }
    let sets: Vec<(u8, &[u8])> = param_sets.iter().map(|(t, d)| (*t, d.as_slice())).collect();
    (hvcc_box(&sets, 4), payload)
}

/// Compressed byte size of an item (`hvc1` directly, or sum of tile extents for `grid`).
fn compressed_item_bytes(c: &IsoContainer, data: &[u8], item_id: u32) -> Option<usize> {
    let is_grid = c
        .items
        .iter()
        .any(|i| i.id == item_id && &i.item_type == b"grid");
    if is_grid {
        let tiles = c.refs_from(item_id, b"dimg");
        let total: usize = tiles
            .iter()
            .filter_map(|&tid| c.item_extent(data, tid).map(|v| v.len()))
            .sum();
        if total > 0 {
            return Some(total);
        }
    }
    c.item_extent(data, item_id).map(|v| v.len())
}

fn decode_heif(data: &[u8]) -> Result<DecodedImage, String> {
    let c = isobmff::parse_container(data)?;
    let base = decode_heif_rgb(data)?;
    // note: heic-rs applies container transforms (`clap`, `irot`, `imir`) to
    // the decoded base image, so we do NOT apply EXIF orientation on top.

    // (1) + (2): ISO 21496-1 `tmap` or ISO `auxC` gain map (shared with AVIF)
    let iso_match = c.find_iso_gain_map(data, &[b"hvc1", b"grid"]);
    let mut metadata = iso_match.metadata;
    let mut gm_item = iso_match.gm_item;
    let mut meta_source = iso_match.meta_source;
    let mut extra_raw_meta: Vec<(String, String)> = Vec::new();

    // (3) Apple HDR Gain Map `auxC` item (`urn:com:apple:photo:2020:aux:hdrgainmap`)
    if gm_item.is_none() {
        let apple_urn = String::from_utf8_lossy(APPLE_AUXC_URN);
        if let Some(id) = c.find_aux_item(&apple_urn) {
            gm_item = Some(id);
            let mut apple_version = String::new();
            let mut xmp_headroom: Option<f32> = None;
            for xml in c.candidate_xmps(id) {
                let d = xmp::parse_xmp(xml);
                if metadata.is_none() {
                    if let Some(mut m) =
                        GainMapMetadata::from_hdrgm_with_channels(&d.hdrgm, &d.hdrgm_channels)
                    {
                        m.multichannel |= d.hdrgm_multichannel;
                        metadata = Some(m);
                        meta_source = Some("XMP hdrgm (Apple auxC)");
                    }
                }
                if apple_version.is_empty() {
                    if let Some(v) = d.apple_hdrgm.get("HDRGainMapVersion") {
                        apple_version = v.clone();
                    }
                }
                if xmp_headroom.is_none() {
                    xmp_headroom = d
                        .apple_hdrgm
                        .get("HDRGainMapHeadroom")
                        .and_then(|v| v.parse::<f32>().ok())
                        .filter(|&h| h >= 1.0);
                }
            }
            if !apple_version.is_empty() {
                extra_raw_meta.push(("HDRGainMap:Version".into(), apple_version.clone()));
            }
            if metadata.is_none() {
                if let Some(headroom) = xmp_headroom {
                    metadata = Some(GainMapMetadata::from_apple_headroom(
                        headroom,
                        apple_version,
                    ));
                    meta_source = Some("Apple HDRGainMap (XMP)");
                } else if let Some((m33, m48)) = c
                    .exif_tiff
                    .as_deref()
                    .and_then(exif::apple_maker_tags_from_tiff)
                {
                    let stops = exif::apple_headroom_stops(m33, m48);
                    let headroom = 2f32.powf(stops);
                    extra_raw_meta.push((
                        "Apple MakerNote (33 / 48)".into(),
                        format!("{m33:.4} / {m48:.6}"),
                    ));
                    metadata = Some(GainMapMetadata::from_apple_headroom(
                        headroom,
                        apple_version,
                    ));
                    meta_source = Some("Apple HDRGainMap (EXIF MakerNote)");
                } else {
                    metadata = Some(GainMapMetadata::from_apple_headroom(2.0, apple_version));
                    meta_source = Some("Apple HDRGainMap (Standard-Headroom 2x)");
                }
            }
        }
    }

    let mut gain_map: Option<RawGainMap> = None;
    let mut gm_bytes_len: Option<usize> = None;
    if let (Some(meta), Some(gm_id)) = (&metadata, gm_item) {
        gm_bytes_len = compressed_item_bytes(&c, data, gm_id);
        if meta.multichannel {
            match decode_heif_gain_map_rgb(data, gm_id, c.base_id) {
                Ok(rgb) => gain_map = Some(RawGainMap::Rgb(rgb)),
                Err(e) => eprintln!("Warnung: HEIF-Gain-Map-Dekode fehlgeschlagen: {e}"),
            }
        } else {
            match decode_heif_gain_map(data, gm_id, c.base_id) {
                Ok(gray) => gain_map = Some(RawGainMap::Mono(gray)),
                Err(e) => eprintln!("Warnung: HEIF-Gain-Map-Dekode fehlgeschlagen: {e}"),
            }
        }
    }

    let mut raw_meta: Vec<(String, String)> = vec![("Primär-Item".into(), c.base_id.to_string())];
    if let Some(m) = &metadata {
        match m.curve {
            GainCurve::Iso21496 => {
                raw_meta.push(("hdrgm:GainMapMax".into(), format!("{:.3}", m.gain_map_max)));
                raw_meta.push((
                    "hdrgm:HDRCapacityMax".into(),
                    format!("{:.3}", m.hdr_capacity_max),
                ));
                raw_meta.push(("hdrgm:Gamma".into(), format!("{}", m.gamma)));
            }
            GainCurve::AppleLinear { headroom } => {
                raw_meta.push((
                    "Apple Headroom".into(),
                    format!("{headroom:.2}× ({:+.3} EV)", m.hdr_capacity_max),
                ));
                raw_meta.push(("Kurve".into(), "Apple Linear (BT.709)".into()));
            }
        }
        raw_meta.extend(extra_raw_meta);
        if let Some(src) = meta_source {
            raw_meta.push(("Metadaten-Quelle".into(), src.into()));
        }
    }

    let color_space = c
        .prop_of(c.base_id, b"colr")
        .or_else(|| {
            c.refs_from(c.base_id, b"dimg")
                .first()
                .and_then(|&tid| c.prop_of(tid, b"colr"))
        })
        .and_then(|p| colorspace::from_isobmff_colr(&p.payload))
        .or_else(|| {
            // Fall back to HEVC SPS VUI colour description if no `colr` box is present.
            let ctx = heic_rs::context::Context::open(data).ok()?;
            let coded_id = match ctx.grid(c.base_id).ok()? {
                Some((_, tiles)) => *tiles.first()?,
                None => c.base_id,
            };
            let hvcc = ctx.props(coded_id).ok()?.hvcc?;
            let sig = heic_rs::hevc::video_signal(&hvcc.parameter_sets()).ok()??;
            let [primaries, transfer, _] = sig.description?;
            if primaries == 2 {
                return None;
            }
            Some(format!(
                "{} (VUI)",
                colorspace::cicp_description(primaries as u16, transfer as u16)
            ))
        });

    Ok(DecodedImage {
        format_name: "HEIF",
        base,
        gain_map,
        gain_map_bytes: gm_bytes_len,
        metadata,
        color_space,
        alt_color_space: iso_match.alt_color_space,
        raw_meta,
        iso21496_raw: None,
        orientation: 1, // heic-rs already applies container transforms
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_annex_b_strips_3_and_4_byte_start_codes_cleanly() {
        let stream = [
            0, 0, 0, 1, 0x40, 0x01, 0xAA, // 4-byte start code
            0, 0, 0, 1, 0x42, 0x01, 0xBB, // 4-byte start code
            0, 0, 1, 0x44, 0x01, 0xCC, // 3-byte start code
        ];
        let nals = split_annex_b(&stream);
        assert_eq!(nals.len(), 3);
        assert_eq!(nals[0], &[0x40, 0x01, 0xAA]);
        assert_eq!(nals[1], &[0x42, 0x01, 0xBB]);
        assert_eq!(nals[2], &[0x44, 0x01, 0xCC]);
    }
}
