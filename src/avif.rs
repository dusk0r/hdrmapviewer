//! AVIF backend: ISOBMFF container parsing (own, pure Rust) + pixel decode via
//! the pure-Rust `avif-rust` crate. Gain map per ISO 21496-1 in ISOBMFF:
//! either an AVIF-1.2 `tmap` derived item (metadata in its body, ISO 21496-1
//! Annex C.2) or an auxiliary image item with `auxC` URN
//! `urn:iso:std:iso:ts:21496:-1` (+ XMP metadata).

use crate::colorspace;
use crate::exif;
use crate::gainmap::GainMapMetadata;
use crate::iso21496_meta;
use crate::isobmff::{self, IsoBox};
use crate::model::{GainMap, LoadedImage};
use crate::{model, xmp};
use image::{GrayImage, RgbImage};
use std::collections::HashMap;
use std::path::Path;

pub const AUXC_URN: &[u8] = b"urn:iso:std:iso:ts:21496:-1";

pub(crate) struct Item {
    pub(crate) id: u32,
    pub(crate) item_type: [u8; 4],
}

pub(crate) struct AvifContainer {
    pub(crate) base_id: u32,
    pub(crate) items: Vec<Item>,
    /// item_id -> property indices (1-based into ipco), in association order
    ipma: HashMap<u32, Vec<u16>>,
    pub(crate) ipco: Vec<IsoBox>,
    /// (from_id, ref_type, to_ids)
    pub(crate) iref: Vec<(u32, [u8; 4], Vec<u32>)>,
    /// item_id -> absolute file extents (offset, length)
    pub(crate) iloc: HashMap<u32, Vec<(usize, usize)>>,
    /// target item_id -> XMP payload attached via `cdsc`
    pub(crate) xmp_by_item: HashMap<u32, String>,
    /// all XMP payloads found in the container (in item order)
    pub(crate) all_xmp: Vec<String>,
    pub(crate) exif_tiff: Option<Vec<u8>>,
}

pub(crate) fn parse(data: &[u8]) -> Result<AvifContainer, String> {
    let top = isobmff::parse_boxes(data, 0, data.len(), 0)?;
    let meta = top
        .iter()
        .find(|b| &b.boxtype == b"meta")
        .ok_or("ISOBMFF: keine meta-Box")?;
    let kids = meta.full_box_children()?;

    let mut base_id = 0u32;
    let mut items = Vec::new();
    let mut ipco: Vec<IsoBox> = Vec::new();
    let mut ipma: HashMap<u32, Vec<u16>> = HashMap::new();
    let mut iref = Vec::new();
    // (construction_method, raw_offset, length) per item until idat offset is known
    let mut raw_iloc: HashMap<u32, Vec<(u16, usize, usize)>> = HashMap::new();
    let mut idat_offset: Option<usize> = None;
    let mut exif_tiff = None;

    for k in &kids {
        match &k.boxtype {
            b"pitm" => {
                // full box: version/flags(4) + item_ID (u16 if v0 else u32)
                let v = k.u8(0).unwrap_or(0);
                base_id = if v == 0 {
                    k.u16be(4).unwrap_or(0) as u32
                } else {
                    k.u32be(4).unwrap_or(0)
                };
            }
            b"iinf" => {
                let v = k.u8(0).unwrap_or(0);
                let _count = if v == 0 {
                    k.u16be(4).unwrap_or(0) as usize
                } else {
                    k.u32be(4).unwrap_or(0) as usize
                };
                // Per ISO/IEC 14496-12 §8.11.6.2: iinf v0 has u16 entry_count
                // (header 4 + 2 = 6), v1+ has u32 entry_count (header 4 + 4 = 8).
                let entry_start = if v == 0 { 6usize } else { 8usize };
                if let Ok(entries) = isobmff::parse_boxes(
                    &k.payload,
                    entry_start,
                    k.payload.len(),
                    k.file_offset + entry_start,
                ) {
                    for e in entries {
                        if &e.boxtype != b"infe" {
                            continue;
                        }
                        let ev = e.u8(0).unwrap_or(2);
                        if ev < 2 {
                            continue;
                        }
                        // infe v2: u16 item_ID (4..6) + u16 prot (6..8) + fourcc (8..12)
                        // infe v3: u32 item_ID (4..8) + u16 prot (8..10) + fourcc (10..14)
                        let (id, ty_off) = if ev >= 3 {
                            (e.u32be(4).unwrap_or(0), 10)
                        } else {
                            (e.u16be(4).unwrap_or(0) as u32, 8)
                        };
                        let item_type: [u8; 4] = e
                            .payload
                            .get(ty_off..ty_off + 4)
                            .map(|b| [b[0], b[1], b[2], b[3]])
                            .unwrap_or(*b"????");
                        items.push(Item { id, item_type });
                    }
                }
            }
            b"iprp" => {
                if let Ok(prp) = k.child_boxes() {
                    for p in &prp {
                        if &p.boxtype == b"ipco" {
                            ipco = p.child_boxes().unwrap_or_default();
                        } else if &p.boxtype == b"ipma" {
                            let v = p.u8(0).unwrap_or(0);
                            let flags = p.u32be(0).unwrap_or(0) & 0xFF_FF_FF;
                            let entry_count = p.u32be(4).unwrap_or(0) as usize;
                            let mut o = 8usize;
                            for _ in 0..entry_count {
                                let id = if v < 1 {
                                    p.u16be(o).unwrap_or(0) as u32
                                } else {
                                    p.u32be(o).unwrap_or(0)
                                };
                                o += if v < 1 { 2 } else { 4 };
                                let assoc_count = p.u8(o).unwrap_or(0) as usize;
                                o += 1;
                                let mut props = Vec::new();
                                for _ in 0..assoc_count {
                                    if flags & 1 != 0 {
                                        let b = p.u16be(o).unwrap_or(0);
                                        o += 2;
                                        props.push(b & 0x7FFF);
                                    } else {
                                        let b = p.u8(o).unwrap_or(0);
                                        o += 1;
                                        props.push((b & 0x7F) as u16);
                                    }
                                }
                                ipma.entry(id).or_default().extend(props);
                            }
                        }
                    }
                }
            }
            b"iref" => {
                // full box: version(1)+flags(3), then child boxes per reference type
                let v = k.u8(0).unwrap_or(0);
                if let Ok(refs) = k.full_box_children() {
                    for r in refs {
                        let from = if v == 0 {
                            r.u16be(0).unwrap_or(0) as u32
                        } else {
                            r.u32be(0).unwrap_or(0)
                        };
                        let count = if v == 0 {
                            r.u16be(2).unwrap_or(0) as usize
                        } else {
                            r.u16be(4).unwrap_or(0) as usize
                        };
                        let mut to = Vec::new();
                        let mut o = if v == 0 { 4usize } else { 6usize };
                        for _ in 0..count {
                            let id = if v == 0 {
                                let x = r.u16be(o).unwrap_or(0) as u32;
                                o += 2;
                                x
                            } else {
                                let x = r.u32be(o).unwrap_or(0);
                                o += 4;
                                x
                            };
                            to.push(id);
                        }
                        iref.push((from, r.boxtype, to));
                    }
                }
            }
            b"idat" => {
                idat_offset = Some(k.file_offset);
            }
            b"iloc" => {
                let v = k.u8(0).unwrap_or(0);
                let b = k.u8(4).unwrap_or(0);
                let offset_size = (b >> 4) as usize;
                let length_size = (b & 0xF) as usize;
                let b2 = k.u8(5).unwrap_or(0);
                let base_offset_size = (b2 >> 4) as usize;
                let mut o = 6usize;
                let index_size = if (1..=2).contains(&v) {
                    (b2 & 0xF) as usize
                } else {
                    0
                };
                let item_count = if v < 2 {
                    k.u16be(o).unwrap_or(0) as usize
                } else {
                    k.u32be(o).unwrap_or(0) as usize
                };
                o += if v < 2 { 2 } else { 4 };
                for _ in 0..item_count {
                    // Per ISO/IEC 14496-12: item_ID is u16 for iloc v0/v1, u32 for v2+.
                    let id = if v < 2 {
                        let id16 = k.u16be(o).unwrap_or(0) as u32;
                        o += 2;
                        id16
                    } else {
                        let id32 = k.u32be(o).unwrap_or(0);
                        o += 4;
                        id32
                    };
                    let construction_method = if v >= 1 {
                        let cm = k.u16be(o).unwrap_or(0) & 0xF;
                        o += 2;
                        cm
                    } else {
                        0
                    };
                    o += 2; // data_reference_index
                    let base_off = read_n(&k.payload, o, base_offset_size);
                    o += base_offset_size;
                    let extent_count = k.u16be(o).unwrap_or(0) as usize;
                    o += 2;
                    let mut exts = Vec::new();
                    for _ in 0..extent_count {
                        if (1..=2).contains(&v) && index_size > 0 {
                            o += index_size;
                        }
                        let eo = read_n(&k.payload, o, offset_size);
                        o += offset_size;
                        let el = read_n(&k.payload, o, length_size);
                        o += length_size;
                        exts.push((
                            construction_method,
                            (base_off as usize).saturating_add(eo as usize),
                            el as usize,
                        ));
                    }
                    raw_iloc.insert(id, exts);
                }
            }
            _ => {}
        }
    }

    // Resolve extents by ISO/IEC 14496-12 construction_method:
    //   0 = file_offset (absolute in file)
    //   1 = idat_offset (relative to the `idat` box payload inside `meta`)
    let mut iloc: HashMap<u32, Vec<(usize, usize)>> = HashMap::new();
    for (id, exts) in raw_iloc {
        let mut resolved = Vec::with_capacity(exts.len());
        for (cm, off, len) in exts {
            match cm {
                0 => resolved.push((off, len)),
                1 => {
                    if let Some(idat) = idat_offset {
                        resolved.push((idat.saturating_add(off), len));
                    }
                }
                _ => {}
            }
        }
        if !resolved.is_empty() {
            iloc.insert(id, resolved);
        }
    }

    // XMP / Exif item payloads
    let mut xmp_by_src: HashMap<u32, String> = HashMap::new();
    let mut all_xmp: Vec<String> = Vec::new();
    for it in &items {
        if let Some(payload) = read_item_bytes_from_map(&iloc, data, it.id) {
            if it.item_type == *b"mime"
                && (payload.starts_with(b"<?xpacket")
                    || String::from_utf8_lossy(&payload).contains("xmpmeta"))
            {
                let xml = String::from_utf8_lossy(&payload).into_owned();
                all_xmp.push(xml.clone());
                xmp_by_src.insert(it.id, xml);
            }
            if it.item_type == *b"Exif" && payload.len() >= 4 {
                // Per ISO/IEC 23008-12 Annex A.2.1, exif_tiff_header_offset is
                // measured from byte 4 (immediately after the 4-byte offset field).
                let toff =
                    u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
                if let Some(start) = 4usize.checked_add(toff) {
                    if start + 8 <= payload.len() {
                        exif_tiff = Some(payload[start..].to_vec());
                    }
                }
            }
        }
    }
    let mut xmp_by_item: HashMap<u32, String> = HashMap::new();
    for (from, ty, tos) in &iref {
        if ty == b"cdsc" {
            if let Some(xml) = xmp_by_src.get(from) {
                for &to in tos {
                    xmp_by_item.entry(to).or_insert_with(|| xml.clone());
                }
            }
        }
    }
    Ok(AvifContainer {
        base_id,
        items,
        ipma,
        ipco,
        iref,
        iloc,
        xmp_by_item,
        all_xmp,
        exif_tiff,
    })
}

fn read_n(p: &[u8], o: usize, n: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..n {
        v = (v << 8) | p.get(o + i).copied().unwrap_or(0) as u64;
    }
    v
}

fn read_item_bytes_from_map(
    iloc: &HashMap<u32, Vec<(usize, usize)>>,
    data: &[u8],
    id: u32,
) -> Option<Vec<u8>> {
    let exts = iloc.get(&id)?;
    let mut out = Vec::new();
    for &(off, len) in exts {
        let end = off.checked_add(len)?;
        out.extend_from_slice(data.get(off..end)?);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

pub(crate) fn item_extent(c: &AvifContainer, data: &[u8], id: u32) -> Option<Vec<u8>> {
    read_item_bytes_from_map(&c.iloc, data, id)
}

pub(crate) fn prop_of<'a>(
    c: &'a AvifContainer,
    item: u32,
    boxtype: &[u8; 4],
) -> Option<&'a IsoBox> {
    for &idx in c.ipma.get(&item)? {
        let Some(zero_based) = idx.checked_sub(1) else {
            continue;
        };
        if let Some(p) = c.ipco.get(zero_based as usize) {
            if &p.boxtype == boxtype {
                return Some(p);
            }
        }
    }
    None
}

/// All item IDs referenced by `from_id` via `ref_type` (across all `iref` boxes).
pub(crate) fn refs_from(c: &AvifContainer, from_id: u32, ref_type: &[u8; 4]) -> Vec<u32> {
    c.iref
        .iter()
        .filter(|(f, t, _)| *f == from_id && t == ref_type)
        .flat_map(|(_, _, tos)| tos.iter().copied())
        .collect()
}

/// All item IDs that reference `to_id` via `ref_type` (e.g. `auxl` or `cdsc`).
pub(crate) fn refs_to(c: &AvifContainer, to_id: u32, ref_type: &[u8; 4]) -> Vec<u32> {
    c.iref
        .iter()
        .filter(|(_, t, tos)| t == ref_type && tos.contains(&to_id))
        .map(|(f, _, _)| *f)
        .collect()
}

/// Parse the null-terminated `aux_type` URN of an item's `auxC` property
/// (ISO/IEC 23008-12 §6.5.8), ignoring any trailing `aux_subtype` bytes.
pub(crate) fn auxc_urn(c: &AvifContainer, item: u32) -> Option<String> {
    let auxc = prop_of(c, item, b"auxC")?;
    let body = auxc.payload.get(4..)?;
    let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
    Some(String::from_utf8_lossy(&body[..end]).into_owned())
}

pub(crate) fn mk_box(t: &[u8; 4], p: impl AsRef<[u8]>) -> Vec<u8> {
    isobmff::make_box(t, p.as_ref())
}

/// Decode a whole AVIF file to RGB8 via the pure-Rust decoder.
fn decode_avif_rgb(data: &[u8]) -> Result<RgbImage, String> {
    let img = avif_rust::image_from_bytes(data)
        .map_err(|e| format!("AVIF-Dekode fehlgeschlagen: {e}"))?;
    let (w, h) = (img.width as u32, img.height as u32);
    let mut v = vec![0u8; (w * h * 3) as usize];
    for i in 0..(w * h) as usize {
        v[i * 3] = img.rgba[i * 4];
        v[i * 3 + 1] = img.rgba[i * 4 + 1];
        v[i * 3 + 2] = img.rgba[i * 4 + 2];
    }
    RgbImage::from_vec(w, h, v).ok_or_else(|| "AVIF: Puffergrösse passt nicht".to_string())
}

/// Wrap a raw AV1 codestream in a minimal single-item AVIF container so it can
/// be decoded with `avif-rust` (used for the gain map item).
pub fn wrap_av1_codestream(cs: &[u8], w: u32, h: u32, av1c: Option<&[u8]>) -> Vec<u8> {
    let ftyp = mk_box(b"ftyp", {
        let mut p = Vec::new();
        p.extend_from_slice(b"avis");
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"avis");
        p.extend_from_slice(b"avif");
        p
    });
    let hdlr = mk_box(b"hdlr", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"pict");
        p.extend_from_slice(&[0; 12]);
        p
    });
    let pitm = mk_box(b"pitm", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    });
    let infe = mk_box(b"infe", {
        let mut p = Vec::new();
        p.extend_from_slice(&[2, 0, 0, 0]); // infe version 2, flags 0
        p.extend_from_slice(&1u16.to_be_bytes()); // item_ID
        p.extend_from_slice(&0u16.to_be_bytes()); // protection
        p.extend_from_slice(b"av01");
        p.push(0); // name
        p
    });
    let iinf = mk_box(b"iinf", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes()); // 1 entry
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
    let pixi = mk_box(b"pixi", [0, 0, 0, 0, 3, 8, 8, 8]); // RGB 8bit
    let mut ipco_payload = ispe;
    ipco_payload.extend_from_slice(&pixi);
    let n_props = if let Some(av1c) = av1c {
        let av1c_box = mk_box(b"av1C", av1c);
        ipco_payload.extend_from_slice(&av1c_box);
        3
    } else {
        2
    };
    let ipco = mk_box(b"ipco", &ipco_payload);
    let ipma = mk_box(b"ipma", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes()); // v0 flags 0
        p.extend_from_slice(&1u32.to_be_bytes()); // 1 entry
        p.extend_from_slice(&1u16.to_be_bytes()); // item_ID 1
        p.push(n_props as u8);
        p.push(1); // ispe
        p.push(2); // pixi
        if n_props == 3 {
            p.push(3); // av1C
        }
        p
    });
    let iprp = mk_box(b"iprp", &{
        let mut p = ipco;
        p.extend_from_slice(&ipma);
        p
    });
    let iloc = mk_box(b"iloc", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes()); // v0
        p.push(0x44); // offset_size=4, length_size=4
        p.push(0x00); // base_offset_size=0
        p.extend_from_slice(&1u16.to_be_bytes()); // 1 item
        p.extend_from_slice(&1u16.to_be_bytes()); // item_ID 1
        p.extend_from_slice(&0u16.to_be_bytes()); // data_ref
        p.extend_from_slice(&1u16.to_be_bytes()); // 1 extent
        p.extend_from_slice(&0u32.to_be_bytes()); // extent offset, patched below
        p.extend_from_slice(&(cs.len() as u32).to_be_bytes());
        p
    });
    let mk_meta = |iloc: &[u8]| {
        mk_box(b"meta", &{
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
    let mdat_data_start = (ftyp.len() + mk_meta(&iloc).len() + 8) as u32;
    let mut iloc = iloc;
    let off_pos = iloc.len() - 8;
    iloc[off_pos..off_pos + 4].copy_from_slice(&mdat_data_start.to_be_bytes());
    let meta = mk_meta(&iloc);
    let mdat = mk_box(b"mdat", cs);
    let mut out = ftyp;
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    out
}

/// Load an AVIF file into the common LoadedImage model.
pub fn load_avif(path: &Path, data: &[u8]) -> Result<LoadedImage, String> {
    let c = parse(data)?;
    let base = decode_avif_rgb(data)?;

    // EXIF orientation from the Exif item
    let orient = c
        .exif_tiff
        .as_deref()
        .and_then(exif::orientation_from_tiff)
        .unwrap_or(1);
    let base = if orient == 1 {
        base
    } else {
        crate::rotate::apply_orientation(&base, orient)
    };

    // --- gain map detection ---
    let mut metadata: Option<GainMapMetadata> = None;
    let mut gm_item: Option<u32> = None;
    let mut tmap_item: Option<u32> = None;

    // (a) AVIF 1.2 tmap item
    for it in &c.items {
        if &it.item_type == b"tmap" {
            tmap_item = Some(it.id);
            if let Some(body) = item_extent(&c, data, it.id) {
                if let Some((0, rest)) = body.split_first() {
                    if let Ok((m, _)) = iso21496_meta::parse_annex_c2(rest) {
                        metadata = Some(m);
                    }
                }
                // dimg refs from tmap: base + gain map
                for t in refs_from(&c, it.id, b"dimg") {
                    if t != c.base_id
                        && c.items.iter().any(|i| i.id == t && &i.item_type == b"av01")
                    {
                        gm_item = Some(t);
                    }
                }
            }
        }
    }
    // (b) auxC URN auxiliary item
    if gm_item.is_none() {
        let iso_urn = String::from_utf8_lossy(AUXC_URN);
        for it in &c.items {
            if auxc_urn(&c, it.id).as_deref() == Some(iso_urn.as_ref()) {
                gm_item = Some(it.id);
            }
        }
        if metadata.is_none() {
            for x in &c.all_xmp {
                let d = xmp::parse_xmp(x);
                if let Some(mut m) =
                    GainMapMetadata::from_hdrgm_with_channels(&d.hdrgm, &d.hdrgm_channels)
                {
                    m.multichannel |= d.hdrgm_multichannel;
                    metadata = Some(m);
                    break;
                }
            }
        }
    }

    // --- gain map pixels ---
    let mut gain_map: Option<GainMap> = None;
    let mut gm_bytes_len: Option<usize> = None;
    if let (Some(meta), Some(gm_id)) = (metadata.clone(), gm_item) {
        if let Some(cs) = item_extent(&c, data, gm_id) {
            gm_bytes_len = Some(cs.len()); // compressed AV1 item size (iloc extent)
                                           // gain map dimensions from its ispe property
            let (gw, gh) = prop_of(&c, gm_id, b"ispe")
                .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
                .unwrap_or((0, 0));
            if gw > 0 && gh > 0 {
                let av1c = prop_of(&c, gm_id, b"av1C").map(|p| p.payload.clone());
                let wrapped = wrap_av1_codestream(&cs, gw, gh, av1c.as_deref());
                match decode_avif_rgb(&wrapped) {
                    Ok(rgb) => {
                        if meta.multichannel {
                            let g = if orient == 1 {
                                rgb
                            } else {
                                crate::rotate::apply_orientation(&rgb, orient)
                            };
                            gain_map =
                                Some(model::build_gain_map_rgb(g, base.width(), base.height()));
                        } else {
                            let gray = GrayImage::from_fn(rgb.width(), rgb.height(), |x, y| {
                                let p = rgb.get_pixel(x, y).0;
                                image::Luma([((0.2126 * p[0] as f32
                                    + 0.7152 * p[1] as f32
                                    + 0.0722 * p[2] as f32)
                                    as u8)])
                            });
                            let g = if orient == 1 {
                                gray
                            } else {
                                crate::rotate::apply_orientation(&gray, orient)
                            };
                            gain_map = Some(model::build_gain_map(g, base.width(), base.height()));
                        }
                    }
                    Err(e) => {
                        metadata = Some(meta); // keep metadata, note missing pixels
                        eprintln!("Warnung: Gain-Map-Dekode fehlgeschlagen: {e}");
                    }
                }
            }
        }
    }

    let mut raw_meta: Vec<(String, String)> = vec![("Primär-Item".into(), c.base_id.to_string())];
    if orient != 1 {
        raw_meta.push((
            "EXIF-Orientierung".into(),
            format!("{} (angewendet)", exif::orientation_description(orient)),
        ));
    }
    if let Some(m) = &metadata {
        raw_meta.push(("hdrgm:GainMapMax".into(), format!("{}", m.gain_map_max)));
        raw_meta.push((
            "hdrgm:HDRCapacityMax".into(),
            format!("{}", m.hdr_capacity_max),
        ));
        raw_meta.push(("hdrgm:Gamma".into(), format!("{}", m.gamma)));
        raw_meta.push(("Metadaten-Quelle".into(), "ISO 21496-1 Annex C.2".into()));
    }

    let color_space = prop_of(&c, c.base_id, b"colr")
        .or_else(|| c.ipco.iter().find(|p| &p.boxtype == b"colr"))
        .and_then(|p| colorspace::from_isobmff_colr(&p.payload));
    let alt_color_space = tmap_item
        .and_then(|id| prop_of(&c, id, b"colr"))
        .and_then(|p| colorspace::from_isobmff_colr(&p.payload));

    Ok(LoadedImage {
        path: path.to_path_buf(),
        format: "AVIF".into(),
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

/// Build a synthetic Ultra-HDR AVIF from two plain AVIF files (base + gain map)
/// — used by tests/demo. `base_avif`/`gm_avif` must be still AVIFs.
pub fn build_synthetic_ultrahdr_avif(base_avif: &[u8], gm_avif: &[u8]) -> Result<Vec<u8>, String> {
    let bc = parse(base_avif)?;
    let gc = parse(gm_avif)?;
    let base_cs =
        item_extent(&bc, base_avif, bc.base_id).ok_or("Basis-Codestream nicht gefunden")?;
    let gm_id = gc.base_id;
    let gm_cs = item_extent(&gc, gm_avif, gm_id).ok_or("Gain-Map-Codestream nicht gefunden")?;
    let (gw, gh) = prop_of(&gc, gm_id, b"ispe")
        .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
        .unwrap_or((0, 0));
    let (bw, bh) = prop_of(&bc, bc.base_id, b"ispe")
        .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
        .unwrap_or((0, 0));

    // tmap body: version byte 0 + Annex C.2 metadata (gain map max = 2.0, log2 headroom 0..2)
    let mut tmap_body = vec![0u8];
    tmap_body.extend_from_slice(&iso21496_meta::write_annex_c2_mono(
        0.0, 2.0, 1.0, 0.0, 0.0, 0.0, 2.0,
    ));

    let ftyp = mk_box(b"ftyp", {
        let mut p = Vec::new();
        p.extend_from_slice(b"avif");
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"avif");
        p.extend_from_slice(b"avis");
        p
    });
    let hdlr = mk_box(b"hdlr", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"pict");
        p.extend_from_slice(&[0; 12]);
        p
    });
    let pitm = mk_box(b"pitm", {
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    });
    let infe = |id: u16, ty: &[u8; 4]| {
        mk_box(b"infe", &{
            let mut p = Vec::new();
            p.extend_from_slice(&[2, 0, 0, 0]);
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(ty);
            p.push(0);
            p
        })
    };
    let iinf = mk_box(b"iinf", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&3u16.to_be_bytes());
        p.extend_from_slice(&infe(1, b"av01"));
        p.extend_from_slice(&infe(2, b"tmap"));
        p.extend_from_slice(&infe(3, b"av01"));
        p
    });
    let ispe = |w: u32, h: u32| {
        mk_box(b"ispe", &{
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&w.to_be_bytes());
            p.extend_from_slice(&h.to_be_bytes());
            p
        })
    };
    let pixi_rgb = mk_box(b"pixi", [0, 0, 0, 0, 3, 8, 8, 8]);
    let pixi_gray = mk_box(b"pixi", [0, 0, 0, 0, 1, 12]);
    let av1c_base = bc
        .ipco
        .iter()
        .find(|p| &p.boxtype == b"av1C")
        .map(|p| mk_box(b"av1C", &p.payload))
        .unwrap_or_default();
    let av1c_gm = gc
        .ipco
        .iter()
        .find(|p| &p.boxtype == b"av1C")
        .map(|p| mk_box(b"av1C", &p.payload))
        .unwrap_or_default();
    let mut ipco_payload = ispe(bw, bh);
    ipco_payload.extend_from_slice(&pixi_rgb);
    ipco_payload.extend_from_slice(&av1c_base);
    ipco_payload.extend_from_slice(&ispe(gw, gh));
    ipco_payload.extend_from_slice(&pixi_gray);
    ipco_payload.extend_from_slice(&av1c_gm);
    let ipco = mk_box(b"ipco", &ipco_payload);
    let ipma = mk_box(b"ipma", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&3u32.to_be_bytes());
        // item 1 (base): ispe + pixi + av1C
        p.extend_from_slice(&1u16.to_be_bytes());
        p.push(3);
        p.push(1);
        p.push(2);
        p.push(3);
        // item 2 (tmap): no properties
        p.extend_from_slice(&2u16.to_be_bytes());
        p.push(0);
        // item 3 (gain map): ispe + pixi + av1C
        p.extend_from_slice(&3u16.to_be_bytes());
        p.push(3);
        p.push(4);
        p.push(5);
        p.push(6);
        p
    });
    let iprp = mk_box(b"iprp", &{
        let mut p = ipco;
        p.extend_from_slice(&ipma);
        p
    });
    // dimg: tmap(2) -> [base(1), gainmap(3)]
    let dimg = mk_box(b"dimg", &{
        let mut p = Vec::new();
        p.extend_from_slice(&2u16.to_be_bytes()); // from item 2
        p.extend_from_slice(&2u16.to_be_bytes()); // 2 refs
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
    // mdat layout: base_cs, gm_cs, tmap_body
    // construction_method 0 => extent offsets are absolute file offsets, so we
    // need the mdat payload start, which depends on meta's size. iloc has a
    // fixed size, so build it once with zero offsets to learn meta's length.
    let mk_iloc = |base_off: u32, gm_off: u32, tmap_off: u32| {
        mk_box(b"iloc", &{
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
        mk_box(b"meta", &{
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
    let probe_meta = mk_meta(&mk_iloc(0, 0, 0));
    let mdat_data_start = (ftyp.len() + probe_meta.len() + 8) as u32;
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
    fn parses_iloc_v1_idat_and_exif_offset() {
        // Build a minimal ISOBMFF container with:
        // - iloc version 1 (u16 item_ID, construction_method = 1 -> idat-relative, index_size = 2)
        // - Exif item whose payload starts with 4-byte offset=6 + "Exif\0\0" + TIFF orientation 6
        let mut exif_item_data = Vec::new();
        exif_item_data.extend_from_slice(&6u32.to_be_bytes()); // offset after these 4 bytes
        exif_item_data.extend_from_slice(b"Exif\0\0");
        exif_item_data.extend_from_slice(b"II");
        exif_item_data.extend_from_slice(&42u16.to_le_bytes());
        exif_item_data.extend_from_slice(&8u32.to_le_bytes());
        exif_item_data.extend_from_slice(&1u16.to_le_bytes());
        exif_item_data.extend_from_slice(&0x0112u16.to_le_bytes());
        exif_item_data.extend_from_slice(&3u16.to_le_bytes());
        exif_item_data.extend_from_slice(&1u32.to_le_bytes());
        exif_item_data.extend_from_slice(&6u16.to_le_bytes());
        exif_item_data.extend_from_slice(&0u16.to_le_bytes());
        exif_item_data.extend_from_slice(&0u32.to_le_bytes());

        let infe = mk_box(b"infe", {
            let mut p = vec![2, 0, 0, 0];
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(b"Exif");
            p.push(0);
            p
        });
        let iinf = mk_box(b"iinf", {
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&infe);
            p
        });
        let iloc = mk_box(b"iloc", {
            let mut p = vec![1, 0, 0, 0]; // version 1
            p.push(0x44); // offset_size=4, length_size=4
            p.push(0x02); // base_offset_size=0, index_size=2
            p.extend_from_slice(&1u16.to_be_bytes()); // 1 item
            p.extend_from_slice(&1u16.to_be_bytes()); // u16 item_ID (v1!)
            p.extend_from_slice(&1u16.to_be_bytes()); // construction_method = 1 (idat)
            p.extend_from_slice(&0u16.to_be_bytes()); // data_reference_index
            p.extend_from_slice(&1u16.to_be_bytes()); // 1 extent
            p.extend_from_slice(&0u16.to_be_bytes()); // extent_index (2 bytes)
            p.extend_from_slice(&0u32.to_be_bytes()); // offset 0 within idat
            p.extend_from_slice(&(exif_item_data.len() as u32).to_be_bytes());
            p
        });
        let idat = mk_box(b"idat", &exif_item_data);
        let meta = mk_box(b"meta", {
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iloc);
            p.extend_from_slice(&idat);
            p
        });
        let ftyp = mk_box(b"ftyp", b"avif\0\0\0\0avif");
        let mut file = ftyp;
        file.extend_from_slice(&meta);

        let c = parse(&file).unwrap();
        let tiff = c.exif_tiff.as_deref().expect("Exif TIFF must be extracted");
        assert_eq!(exif::orientation_from_tiff(tiff), Some(6));
    }

    #[test]
    fn prop_of_handles_zero_index_safely() {
        let mut ipma = HashMap::new();
        ipma.insert(1, vec![0u16, 1u16]);
        let c = AvifContainer {
            base_id: 1,
            items: vec![],
            ipma,
            ipco: vec![IsoBox {
                boxtype: *b"ispe",
                payload: vec![0; 12],
                file_offset: 0,
            }],
            iref: vec![],
            iloc: HashMap::new(),
            xmp_by_item: HashMap::new(),
            all_xmp: vec![],
            exif_tiff: None,
        };
        assert!(prop_of(&c, 1, b"ispe").is_some());
    }

    #[test]
    fn parses_iinf_v1_infe_v3_and_merges_multiple_ipma() {
        let infe = mk_box(b"infe", {
            let mut p = vec![3, 0, 0, 0]; // version 3
            p.extend_from_slice(&42u32.to_be_bytes()); // u32 item_ID
            p.extend_from_slice(&0u16.to_be_bytes()); // u16 protection_index
            p.extend_from_slice(b"tmap"); // offset 10..14
            p.push(0);
            p
        });
        let iinf = mk_box(b"iinf", {
            let mut p = vec![1, 0, 0, 0]; // version 1 -> u32 entry_count
            p.extend_from_slice(&1u32.to_be_bytes());
            p.extend_from_slice(&infe);
            p
        });
        let ispe = mk_box(b"ispe", [0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 64]);
        let auxc = mk_box(b"auxC", b"\0\0\0\0urn:iso:std:iso:ts:21496:-1\0subtype");
        let ipco = mk_box(b"ipco", {
            let mut p = ispe;
            p.extend_from_slice(&auxc);
            p
        });
        let ipma1 = mk_box(b"ipma", {
            let mut p = vec![1, 0, 0, 0]; // v1 -> u32 item_ID
            p.extend_from_slice(&1u32.to_be_bytes());
            p.extend_from_slice(&42u32.to_be_bytes());
            p.push(1);
            p.push(1);
            p
        });
        let ipma2 = mk_box(b"ipma", {
            let mut p = vec![1, 0, 0, 0];
            p.extend_from_slice(&1u32.to_be_bytes());
            p.extend_from_slice(&42u32.to_be_bytes());
            p.push(1);
            p.push(2);
            p
        });
        let iprp = mk_box(b"iprp", {
            let mut p = ipco;
            p.extend_from_slice(&ipma1);
            p.extend_from_slice(&ipma2);
            p
        });
        let meta = mk_box(b"meta", {
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iprp);
            p
        });
        let mut file = mk_box(b"ftyp", b"heic\0\0\0\0heic");
        file.extend_from_slice(&meta);

        let c = parse(&file).unwrap();
        assert_eq!(c.items.len(), 1);
        assert_eq!(c.items[0].id, 42);
        assert_eq!(&c.items[0].item_type, b"tmap");
        assert!(prop_of(&c, 42, b"ispe").is_some());
        assert_eq!(
            auxc_urn(&c, 42).as_deref(),
            Some("urn:iso:std:iso:ts:21496:-1")
        );
    }
}
