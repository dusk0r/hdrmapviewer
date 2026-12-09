//! HEIF/HEIC backend (pure Rust via `heic-rs`).
//!
//! Container handling reuses the generic ISOBMFF parser from `avif.rs`
//! (HEIF is the same container, with `hvc1` HEVC items instead of `av01`).
//! Gain map detection supports:
//! - ISO 21496-1 `tmap` derived items (`dimg` refs to base + gain map,
//!   metadata = 1 version byte + ISO 21496-1 Annex C.2)
//! - ISO 21496-1 `auxC` auxiliary items (`urn:iso:std:iso:ts:21496:-1` + XMP)
//! - Apple HDR gain map `auxC` items (`urn:com:apple:photo:2020:aux:hdrgainmap`
//!   + XMP `HDRGainMapHeadroom` or EXIF Apple MakerNote tags 33 & 48)
//!
//! Gain-map items (both `hvc1` and `grid`, 4:0:0 monochrome as well as 4:2:0+)
//! are decoded directly from the container via `heic-rs` to their raw
//! full-range luma plane and transformed with `clap`/`irot`/`imir`.

use crate::avif::{
    auxc_urn, item_extent, mk_box, parse as parse_container, prop_of, refs_from, refs_to,
};
use crate::colorspace;
use crate::exif;
use crate::gainmap::{GainCurve, GainMapMetadata};
use crate::iso21496_meta;
use crate::model::{self, GainMap, LoadedImage};
use crate::xmp;
use image::{GrayImage, RgbImage};
use std::path::Path;

pub const AUXC_URN: &[u8] = b"urn:iso:std:iso:ts:21496:-1";
pub const APPLE_AUXC_URN: &[u8] = b"urn:com:apple:photo:2020:aux:hdrgainmap";

fn is_explicit_heif_fourcc(b: &[u8]) -> bool {
    matches!(
        b,
        b"heic" | b"heix" | b"heif" | b"hevc" | b"hevx" | b"heim" | b"heis" | b"hevm" | b"hevs"
    )
}

fn is_explicit_avif_fourcc(b: &[u8]) -> bool {
    matches!(b, b"avif" | b"avis")
}

/// Detect whether an ISOBMFF `ftyp` box indicates HEIF/HEIC (rather than AVIF).
///
/// Explicit HEIF brands (`heic`, `heix`, `hevc`, `hevx`, ...) return `true`.
/// Structural brands (`mif1`, `msf1`) inspect the `compatible_brands` list so
/// AVIF files with `major_brand = mif1` and `compatible_brand = avif` are
/// routed to the AVIF backend.
pub fn is_heif_brand(data: &[u8]) -> bool {
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return false;
    }
    let major = &data[8..12];
    if is_explicit_heif_fourcc(major) {
        return true;
    }
    if is_explicit_avif_fourcc(major) {
        return false;
    }
    if matches!(major, b"mif1" | b"msf1") {
        let box_size = u32::from_be_bytes([data[0], data[1], data[2], data[3]]) as usize;
        let ftyp_end = if box_size >= 16 {
            box_size.min(data.len())
        } else {
            data.len()
        };
        let mut saw_avif = false;
        let mut pos = 16usize;
        while pos + 4 <= ftyp_end {
            let compat = &data[pos..pos + 4];
            if is_explicit_heif_fourcc(compat) {
                return true;
            }
            if is_explicit_avif_fourcc(compat) {
                saw_avif = true;
            }
            pos += 4;
        }
        return !saw_avif;
    }
    false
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

/// Decode a HEIF gain-map item (`hvc1` or `grid`, including 4:0:0 monochrome)
/// directly to its raw full-range 8-bit luma plane, then apply its
/// transformative properties (`clap`, `irot`, `imir`) so it stays aligned with
/// the decoded base image.
fn decode_heif_gain_map(data: &[u8], gm_id: u32, base_id: u32) -> Result<GrayImage, String> {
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
    let mut nclx = props.nclx.unwrap_or_default();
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
    let transformed = heic_rs::transform::apply_all(img, &transforms)
        .map_err(|e| format!("HEIF Gain-Map Transform: {e}"))?;
    RgbImage::from_raw(transformed.width, transformed.height, transformed.data)
        .ok_or_else(|| "HEIF Gain-Map: ungültige Bildgrösse".to_string())
}

/// Split an Annex-B HEVC codestream into NAL units (3- and 4-byte start codes).
pub fn split_annex_b(data: &[u8]) -> Vec<&[u8]> {
    // Store `(start_code_offset, payload_offset)` so 3- and 4-byte start codes
    // are both stripped cleanly without leaving trailing 0x00 bytes on NALs.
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
    mk_box(b"hvcC", &body)
}

/// Convert an Annex-B HEVC codestream into `(hvcC box, length-prefixed item
/// payload)` the way a HEIF muxer would.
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

/// Build a spec-compliant `hdlr` FullBox for still-image `pict` meta boxes
/// (ISO/IEC 14496-12 §8.4.3).
fn pict_hdlr_box() -> Vec<u8> {
    let mut p = Vec::with_capacity(25);
    p.extend_from_slice(&0u32.to_be_bytes()); // version + flags
    p.extend_from_slice(&0u32.to_be_bytes()); // pre_defined
    p.extend_from_slice(b"pict"); // handler_type
    p.extend_from_slice(&[0; 12]); // reserved[3]
    p.push(0); // empty null-terminated name
    mk_box(b"hdlr", &p)
}

/// Wrap a length-prefixed HEVC item payload (+ its `hvcC` property box) into
/// a minimal single-item HEIF container.
pub fn wrap_hevc_item(item_payload: &[u8], w: u32, h: u32, hvcc: &[u8]) -> Vec<u8> {
    let ftyp = mk_box(b"ftyp", {
        let mut p = Vec::new();
        p.extend_from_slice(b"heic");
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"mif1");
        p.extend_from_slice(b"heic");
        p
    });
    let hdlr = pict_hdlr_box();
    let pitm = mk_box(b"pitm", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    });
    let infe = mk_box(b"infe", {
        let mut p = Vec::new();
        p.extend_from_slice(&[2, 0, 0, 0]);
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&0u16.to_be_bytes());
        p.extend_from_slice(b"hvc1");
        p.push(0);
        p
    });
    let iinf = mk_box(b"iinf", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&infe);
        p
    });
    let ispe = mk_box(b"ispe", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&w.to_be_bytes());
        p.extend_from_slice(&h.to_be_bytes());
        p
    });
    let ipco = mk_box(b"ipco", {
        let mut p = ispe;
        p.extend_from_slice(hvcc);
        p
    });
    let ipma = mk_box(b"ipma", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.push(2);
        p.push(1);
        p.push(2);
        p
    });
    let iprp = mk_box(b"iprp", {
        let mut p = ipco;
        p.extend_from_slice(&ipma);
        p
    });
    let mk_iloc = |off: u32| {
        mk_box(b"iloc", {
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.push(0x44);
            p.push(0x00);
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&off.to_be_bytes());
            p.extend_from_slice(&(item_payload.len() as u32).to_be_bytes());
            p
        })
    };
    let mk_meta = |iloc: &[u8]| {
        mk_box(b"meta", {
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&hdlr);
            p.extend_from_slice(&pitm);
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iprp);
            p.extend_from_slice(iloc);
            p
        })
    };
    // construction_method 0 => absolute file offset of the mdat payload
    let mdat_data_start = (ftyp.len() + mk_meta(&mk_iloc(0)).len() + 8) as u32;
    let iloc = mk_iloc(mdat_data_start);
    let meta = mk_meta(&iloc);
    let mdat = mk_box(b"mdat", item_payload);
    let mut out = ftyp;
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    out
}

/// Find an auxiliary image item matching `urn`, preferring items linked via
/// `auxl` to `base_id`.
fn find_aux_item(c: &crate::avif::AvifContainer, urn: &str) -> Option<u32> {
    for id in refs_to(c, c.base_id, b"auxl") {
        if auxc_urn(c, id).as_deref() == Some(urn) {
            return Some(id);
        }
    }
    for it in &c.items {
        if auxc_urn(c, it.id).as_deref() == Some(urn) {
            return Some(it.id);
        }
    }
    None
}

/// Collect candidate XMP documents for a gain-map item in priority order:
/// gain-map's own `cdsc` XMP, base item's `cdsc` XMP, then any other XMP item.
fn candidate_xmps<'a>(c: &'a crate::avif::AvifContainer, gm_id: u32) -> Vec<&'a str> {
    let mut out: Vec<&str> = Vec::new();
    let mut push_unique = |s: &'a str| {
        if !out.contains(&s) {
            out.push(s);
        }
    };
    if let Some(x) = c.xmp_by_item.get(&gm_id) {
        push_unique(x);
    }
    if let Some(x) = c.xmp_by_item.get(&c.base_id) {
        push_unique(x);
    }
    for x in &c.all_xmp {
        push_unique(x);
    }
    out
}

/// Compressed byte size of an item (`hvc1` directly, or sum of tile extents for `grid`).
fn compressed_item_bytes(
    c: &crate::avif::AvifContainer,
    data: &[u8],
    item_id: u32,
) -> Option<usize> {
    let is_grid = c
        .items
        .iter()
        .any(|i| i.id == item_id && &i.item_type == b"grid");
    if is_grid {
        let tiles = refs_from(c, item_id, b"dimg");
        let total: usize = tiles
            .iter()
            .filter_map(|&tid| item_extent(c, data, tid).map(|v| v.len()))
            .sum();
        if total > 0 {
            return Some(total);
        }
    }
    item_extent(c, data, item_id).map(|v| v.len())
}

/// Load a HEIF/HEIC file into the common LoadedImage model.
pub fn load_heif(path: &Path, data: &[u8]) -> Result<LoadedImage, String> {
    let c = parse_container(data)?;
    let base = decode_heif_rgb(data)?;
    // note: heic-rs applies container transforms (`clap`, `irot`, `imir`) to
    // the decoded base image, so we do NOT apply EXIF orientation on top.

    // --- gain map detection ---
    let mut metadata: Option<GainMapMetadata> = None;
    let mut gm_item: Option<u32> = None;
    let mut tmap_item: Option<u32> = None;
    let mut meta_source: Option<&'static str> = None;
    let mut extra_raw_meta: Vec<(String, String)> = Vec::new();

    // (1) ISO 21496-1 `tmap` derived item (iOS 18+ Adaptive HDR, Android/ISO HEIF)
    for it in &c.items {
        if it.item_type == *b"tmap" {
            tmap_item = Some(it.id);
            if let Some(body) = item_extent(&c, data, it.id) {
                if let Some((0, rest)) = body.split_first() {
                    if let Ok((m, _)) = iso21496_meta::parse_annex_c2(rest) {
                        metadata = Some(m);
                        meta_source = Some("ISO 21496-1 tmap (Annex C.2)");
                    }
                }
                for t in refs_from(&c, it.id, b"dimg") {
                    if t != c.base_id
                        && c.items
                            .iter()
                            .any(|i| i.id == t && matches!(&i.item_type, b"hvc1" | b"grid"))
                    {
                        gm_item = Some(t);
                    }
                }
            }
        }
    }

    // (2) ISO 21496-1 `auxC` auxiliary item (`urn:iso:std:iso:ts:21496:-1`)
    if gm_item.is_none() {
        let iso_urn = String::from_utf8_lossy(AUXC_URN);
        if let Some(id) = find_aux_item(&c, &iso_urn) {
            gm_item = Some(id);
            if metadata.is_none() {
                for xml in candidate_xmps(&c, id) {
                    let d = xmp::parse_xmp(xml);
                    if let Some(mut m) =
                        GainMapMetadata::from_hdrgm_with_channels(&d.hdrgm, &d.hdrgm_channels)
                    {
                        m.multichannel |= d.hdrgm_multichannel;
                        metadata = Some(m);
                        meta_source = Some("XMP hdrgm (ISO auxC)");
                        break;
                    }
                }
            }
        }
    }

    // (3) Apple HDR Gain Map `auxC` item (`urn:com:apple:photo:2020:aux:hdrgainmap`)
    if gm_item.is_none() {
        let apple_urn = String::from_utf8_lossy(APPLE_AUXC_URN);
        if let Some(id) = find_aux_item(&c, &apple_urn) {
            gm_item = Some(id);
            let mut apple_version = String::new();
            let mut xmp_headroom: Option<f32> = None;
            for xml in candidate_xmps(&c, id) {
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
                    // Gain map present without explicit headroom metadata; fall back to 1 stop.
                    metadata = Some(GainMapMetadata::from_apple_headroom(2.0, apple_version));
                    meta_source = Some("Apple HDRGainMap (Standard-Headroom 2x)");
                }
            }
        }
    }

    // --- gain map pixels ---
    let mut gain_map: Option<GainMap> = None;
    let mut gm_bytes_len: Option<usize> = None;
    if let (Some(meta), Some(gm_id)) = (metadata.clone(), gm_item) {
        gm_bytes_len = compressed_item_bytes(&c, data, gm_id);
        if meta.multichannel {
            match decode_heif_gain_map_rgb(data, gm_id, c.base_id) {
                Ok(rgb) => {
                    gain_map = Some(model::build_gain_map_rgb(rgb, base.width(), base.height()));
                }
                Err(e) => eprintln!("Warnung: HEIF-Gain-Map-Dekode fehlgeschlagen: {e}"),
            }
        } else {
            match decode_heif_gain_map(data, gm_id, c.base_id) {
                Ok(gray) => {
                    gain_map = Some(model::build_gain_map(gray, base.width(), base.height()));
                }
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

    let color_space = prop_of(&c, c.base_id, b"colr")
        .or_else(|| {
            refs_from(&c, c.base_id, b"dimg")
                .first()
                .and_then(|&tid| prop_of(&c, tid, b"colr"))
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

    let alt_color_space = tmap_item
        .and_then(|id| prop_of(&c, id, b"colr"))
        .and_then(|p| colorspace::from_isobmff_colr(&p.payload));

    Ok(LoadedImage {
        path: path.to_path_buf(),
        format: "HEIF".into(),
        file_bytes: data.len(),
        color_space,
        alt_color_space,
        base,
        gain_map,
        gain_map_bytes: gm_bytes_len,
        metadata,
        raw_meta,
        iso21496_raw: None,
    })
}

/// Build a synthetic Ultra-HDR HEIF from a plain HEIC base and an Annex-B
/// 64×64 grayscale HEVC gain-map codestream (tests/demo; mirrors the AVIF builder).
pub fn build_synthetic_ultrahdr_heif(
    base_heic: &[u8],
    gm_annex_b: &[u8],
) -> Result<Vec<u8>, String> {
    let bc = parse_container(base_heic)?;
    let base_cs =
        item_extent(&bc, base_heic, bc.base_id).ok_or("Basis-Codestream nicht gefunden")?;
    let (bw, bh) = prop_of(&bc, bc.base_id, b"ispe")
        .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
        .unwrap_or((0, 0));
    let hvcc_base = prop_of(&bc, bc.base_id, b"hvcC")
        .map(|p| mk_box(b"hvcC", &p.payload))
        .ok_or("hvcC des Basisbilds nicht gefunden")?;
    let (hvcc_gm, gm_cs) = annex_b_to_item(gm_annex_b);
    let (gw, gh) = (64, 64); // flat_gray_64.h265 fixture

    // tmap body: version byte 0 + Annex C.2 metadata (gain map max = 2.0, log2 headroom 0..2)
    let mut tmap_body = vec![0u8];
    tmap_body.extend_from_slice(&iso21496_meta::write_annex_c2_mono(
        0.0, 2.0, 1.0, 0.0, 0.0, 0.0, 2.0,
    ));

    let ftyp = mk_box(b"ftyp", {
        let mut p = Vec::new();
        p.extend_from_slice(b"heic");
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"mif1");
        p.extend_from_slice(b"heic");
        p
    });
    let hdlr = pict_hdlr_box();
    let pitm = mk_box(b"pitm", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    });
    let infe = |id: u16, ty: &[u8; 4]| {
        mk_box(b"infe", {
            let mut p = Vec::new();
            p.extend_from_slice(&[2, 0, 0, 0]);
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(ty);
            p.push(0);
            p
        })
    };
    let iinf = mk_box(b"iinf", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&3u16.to_be_bytes());
        p.extend_from_slice(&infe(1, b"hvc1"));
        p.extend_from_slice(&infe(2, b"tmap"));
        p.extend_from_slice(&infe(3, b"hvc1"));
        p
    });
    let ispe = |w: u32, h: u32| {
        mk_box(b"ispe", {
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&w.to_be_bytes());
            p.extend_from_slice(&h.to_be_bytes());
            p
        })
    };
    let mut ipco_payload = ispe(bw, bh);
    ipco_payload.extend_from_slice(&hvcc_base);
    ipco_payload.extend_from_slice(&ispe(gw, gh));
    ipco_payload.extend_from_slice(&hvcc_gm);
    let ipco = mk_box(b"ipco", &ipco_payload);
    let ipma = mk_box(b"ipma", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&3u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.push(2);
        p.push(1);
        p.push(2);
        p.extend_from_slice(&2u16.to_be_bytes());
        p.push(0);
        p.extend_from_slice(&3u16.to_be_bytes());
        p.push(2);
        p.push(3);
        p.push(4);
        p
    });
    let iprp = mk_box(b"iprp", {
        let mut p = ipco;
        p.extend_from_slice(&ipma);
        p
    });
    let dimg = mk_box(b"dimg", {
        let mut p = Vec::new();
        p.extend_from_slice(&2u16.to_be_bytes());
        p.extend_from_slice(&2u16.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&3u16.to_be_bytes());
        p
    });
    let iref = mk_box(b"iref", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&dimg);
        p
    });
    let mk_iloc = |base_off: u32, gm_off: u32, tmap_off: u32| {
        mk_box(b"iloc", {
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.push(0x44);
            p.push(0x00);
            p.extend_from_slice(&3u16.to_be_bytes());
            for (id, off, len) in [
                (1u16, base_off, base_cs.len() as u32),
                (2, tmap_off, tmap_body.len() as u32),
                (3, gm_off, gm_cs.len() as u32),
            ] {
                p.extend_from_slice(&id.to_be_bytes());
                p.extend_from_slice(&0u16.to_be_bytes());
                p.extend_from_slice(&1u16.to_be_bytes());
                p.extend_from_slice(&off.to_be_bytes());
                p.extend_from_slice(&len.to_be_bytes());
            }
            p
        })
    };
    let mk_meta = |iloc: &[u8]| {
        mk_box(b"meta", {
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&hdlr);
            p.extend_from_slice(&pitm);
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iprp);
            p.extend_from_slice(&iref);
            p.extend_from_slice(iloc);
            p
        })
    };
    let probe = mk_meta(&mk_iloc(0, 0, 0));
    let mdat_data_start = (ftyp.len() + probe.len() + 8) as u32;
    let base_off = mdat_data_start;
    let gm_off = base_off + base_cs.len() as u32;
    let tmap_off = gm_off + gm_cs.len() as u32;
    let iloc = mk_iloc(base_off, gm_off, tmap_off);
    let meta = mk_meta(&iloc);
    let mut mdat_payload = base_cs;
    mdat_payload.extend_from_slice(&gm_cs);
    mdat_payload.extend_from_slice(&tmap_body);
    let mdat = mk_box(b"mdat", &mdat_payload);
    let mut out = ftyp;
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heif_brand_detection_handles_heix_and_mif1_compat() {
        let mk_ftyp = |major: &[u8; 4], compats: &[&[u8; 4]]| {
            let mut p = Vec::new();
            p.extend_from_slice(major);
            p.extend_from_slice(&0u32.to_be_bytes());
            for c in compats {
                p.extend_from_slice(*c);
            }
            mk_box(b"ftyp", &p)
        };
        assert!(is_heif_brand(&mk_ftyp(b"heic", &[b"mif1", b"heic"])));
        assert!(is_heif_brand(&mk_ftyp(b"heix", &[b"mif1", b"heix"])));
        assert!(is_heif_brand(&mk_ftyp(b"hevx", &[b"msf1"])));
        assert!(is_heif_brand(&mk_ftyp(b"mif1", &[b"mif1", b"heic"])));
        assert!(is_heif_brand(&mk_ftyp(b"mif1", &[b"mif1"])));
        assert!(!is_heif_brand(&mk_ftyp(b"mif1", &[b"mif1", b"avif"])));
        assert!(!is_heif_brand(&mk_ftyp(b"avif", &[b"mif1", b"avif"])));
    }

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
