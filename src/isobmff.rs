//! ISOBMFF (ISO Base Media File Format) box parser, item-meta container model,
//! `ftyp` brand sniffing, and shared ISO 21496-1 `tmap` / `auxC` gain-map
//! discovery used by both the AVIF and HEIF backends.

use crate::colorspace;
use crate::gainmap::GainMapMetadata;
use crate::iso21496;
use crate::iso21496_meta;
use crate::xmp;
use std::collections::HashMap;

#[derive(Clone, Debug)]
pub struct IsoBox {
    pub boxtype: [u8; 4],
    /// payload bytes (after the box header)
    pub payload: Vec<u8>,
    /// absolute file offset of `payload[0]`
    pub file_offset: usize,
}

impl IsoBox {
    pub fn child_boxes(&self) -> Result<Vec<IsoBox>, String> {
        parse_boxes(&self.payload, 0, self.payload.len(), self.file_offset)
    }
    /// children of a *full* box (4 bytes version/flags after the header)
    pub fn full_box_children(&self) -> Result<Vec<IsoBox>, String> {
        if self.payload.len() < 4 {
            return Ok(Vec::new());
        }
        parse_boxes(&self.payload, 4, self.payload.len(), self.file_offset + 4)
    }
    pub fn u8(&self, o: usize) -> Option<u8> {
        self.payload.get(o).copied()
    }
    pub fn u16be(&self, o: usize) -> Option<u16> {
        self.payload
            .get(o..o + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]))
    }
    pub fn u32be(&self, o: usize) -> Option<u32> {
        self.payload
            .get(o..o + 4)
            .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// Parse a sequence of boxes in `data[start..end]`. `base` is the absolute file
/// offset of `data[start]` (for offset bookkeeping).
pub fn parse_boxes(
    data: &[u8],
    start: usize,
    end: usize,
    base: usize,
) -> Result<Vec<IsoBox>, String> {
    let mut out = Vec::new();
    let mut pos = start;
    while pos + 8 <= end {
        let size32 =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let boxtype = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (header, size) = if size32 == 1 {
            if pos + 16 > end {
                break;
            }
            let large = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]) as usize;
            (16, large)
        } else if size32 == 0 {
            (8, end - pos)
        } else {
            (8, size32)
        };
        if size < header || pos + size > end {
            return Err(format!(
                "ISOBMFF: ungültige Box-Grösse {size} für '{}' bei {pos}",
                String::from_utf8_lossy(&boxtype)
            ));
        }
        out.push(IsoBox {
            boxtype,
            payload: data[pos + header..pos + size].to_vec(),
            file_offset: base + (pos + header - start),
        });
        pos += size;
    }
    Ok(out)
}

/// Build an ISOBMFF box (`size(4) + boxtype(4) + payload`).
pub fn make_box(boxtype: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(boxtype);
    out.extend_from_slice(payload);
    out
}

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

/// An item declared in the ISOBMFF `iinf`/`infe` box.
pub struct Item {
    pub id: u32,
    pub item_type: [u8; 4],
}

/// Parsed ISOBMFF `meta` container shared by AVIF and HEIF/HEIC.
pub struct IsoContainer {
    pub base_id: u32,
    pub items: Vec<Item>,
    /// item_id -> property indices (1-based into `ipco`), in association order
    ipma: HashMap<u32, Vec<u16>>,
    pub ipco: Vec<IsoBox>,
    /// (from_id, ref_type, to_ids)
    pub iref: Vec<(u32, [u8; 4], Vec<u32>)>,
    /// item_id -> absolute file extents `(offset, length)`
    pub iloc: HashMap<u32, Vec<(usize, usize)>>,
    /// target item_id -> XMP payload attached via `cdsc`
    pub xmp_by_item: HashMap<u32, String>,
    /// all XMP payloads found in the container (in item order)
    pub all_xmp: Vec<String>,
    pub exif_tiff: Option<Vec<u8>>,
}

/// Result of searching an [`IsoContainer`] for an ISO 21496-1 `tmap` or `auxC` gain map.
pub struct IsoGainMapMatch {
    pub gm_item: Option<u32>,
    pub tmap_item: Option<u32>,
    pub metadata: Option<GainMapMetadata>,
    pub meta_source: Option<&'static str>,
    pub alt_color_space: Option<String>,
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

/// Parse the top-level ISOBMFF `meta` box of an AVIF or HEIF/HEIC file.
pub fn parse_container(data: &[u8]) -> Result<IsoContainer, String> {
    let top = parse_boxes(data, 0, data.len(), 0)?;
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
                // Per ISO/IEC 14496-12 §8.11.6.2: iinf v0 has u16 entry_count
                // (header 4 + 2 = 6), v1+ has u32 entry_count (header 4 + 4 = 8).
                let entry_start = if v == 0 { 6usize } else { 8usize };
                if let Ok(entries) = parse_boxes(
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
    Ok(IsoContainer {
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

impl IsoContainer {
    pub fn item_extent(&self, data: &[u8], id: u32) -> Option<Vec<u8>> {
        read_item_bytes_from_map(&self.iloc, data, id)
    }

    pub fn prop_of(&self, item: u32, boxtype: &[u8; 4]) -> Option<&IsoBox> {
        for &idx in self.ipma.get(&item)? {
            let Some(zero_based) = idx.checked_sub(1) else {
                continue;
            };
            if let Some(p) = self.ipco.get(zero_based as usize) {
                if &p.boxtype == boxtype {
                    return Some(p);
                }
            }
        }
        None
    }

    /// All item IDs referenced by `from_id` via `ref_type` (across all `iref` boxes).
    pub fn refs_from(&self, from_id: u32, ref_type: &[u8; 4]) -> Vec<u32> {
        self.iref
            .iter()
            .filter(|(f, t, _)| *f == from_id && t == ref_type)
            .flat_map(|(_, _, tos)| tos.iter().copied())
            .collect()
    }

    /// All item IDs that reference `to_id` via `ref_type` (e.g. `auxl` or `cdsc`).
    pub fn refs_to(&self, to_id: u32, ref_type: &[u8; 4]) -> Vec<u32> {
        self.iref
            .iter()
            .filter(|(_, t, tos)| t == ref_type && tos.contains(&to_id))
            .map(|(f, _, _)| *f)
            .collect()
    }

    /// Parse the null-terminated `aux_type` URN of an item's `auxC` property
    /// (ISO/IEC 23008-12 §6.5.8), ignoring any trailing `aux_subtype` bytes.
    pub fn auxc_urn(&self, item: u32) -> Option<String> {
        let auxc = self.prop_of(item, b"auxC")?;
        let body = auxc.payload.get(4..)?;
        let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
        Some(String::from_utf8_lossy(&body[..end]).into_owned())
    }

    /// Find an auxiliary image item matching `urn`, preferring items linked via
    /// `auxl` to `base_id`.
    pub fn find_aux_item(&self, urn: &str) -> Option<u32> {
        for id in self.refs_to(self.base_id, b"auxl") {
            if self.auxc_urn(id).as_deref() == Some(urn) {
                return Some(id);
            }
        }
        for it in &self.items {
            if self.auxc_urn(it.id).as_deref() == Some(urn) {
                return Some(it.id);
            }
        }
        None
    }

    /// Collect candidate XMP documents for a gain-map item in priority order:
    /// gain-map's own `cdsc` XMP, base item's `cdsc` XMP, then any other XMP item.
    pub fn candidate_xmps<'a>(&'a self, gm_id: u32) -> Vec<&'a str> {
        let mut out: Vec<&'a str> = Vec::new();
        let mut push_unique = |s: &'a str| {
            if !out.contains(&s) {
                out.push(s);
            }
        };
        if let Some(x) = self.xmp_by_item.get(&gm_id) {
            push_unique(x);
        }
        if let Some(x) = self.xmp_by_item.get(&self.base_id) {
            push_unique(x);
        }
        for x in &self.all_xmp {
            push_unique(x);
        }
        out
    }

    /// Detect an ISO 21496-1 gain map in this container:
    /// 1. `tmap` derived item (`dimg` refs to base + gain map of `allowed_types`,
    ///    body = 1 version byte + Annex C.2 metadata).
    /// 2. `auxC` auxiliary item (`urn:iso:std:iso:ts:21496:-1`) + XMP `hdrgm:*`.
    pub fn find_iso_gain_map(&self, data: &[u8], allowed_types: &[&[u8; 4]]) -> IsoGainMapMatch {
        let mut metadata: Option<GainMapMetadata> = None;
        let mut gm_item: Option<u32> = None;
        let mut tmap_item: Option<u32> = None;
        let mut meta_source: Option<&'static str> = None;

        // (1) ISO 21496-1 `tmap` derived item
        for it in &self.items {
            if &it.item_type == b"tmap" {
                tmap_item = Some(it.id);
                if let Some(body) = self.item_extent(data, it.id) {
                    if let Some((0, rest)) = body.split_first() {
                        if let Ok((m, _)) = iso21496_meta::parse_annex_c2(rest) {
                            metadata = Some(m);
                            meta_source = Some("ISO 21496-1 tmap (Annex C.2)");
                        }
                    }
                    for t in self.refs_from(it.id, b"dimg") {
                        if t != self.base_id
                            && self
                                .items
                                .iter()
                                .any(|i| i.id == t && allowed_types.contains(&&i.item_type))
                        {
                            gm_item = Some(t);
                        }
                    }
                }
            }
        }

        // (2) ISO 21496-1 `auxC` auxiliary item (`urn:iso:std:iso:ts:21496:-1`)
        if gm_item.is_none() {
            let iso_urn = String::from_utf8_lossy(iso21496::URN);
            if let Some(id) = self.find_aux_item(&iso_urn) {
                gm_item = Some(id);
                if metadata.is_none() {
                    for xml in self.candidate_xmps(id) {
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

        let alt_color_space = tmap_item
            .and_then(|id| self.prop_of(id, b"colr"))
            .and_then(|p| colorspace::from_isobmff_colr(&p.payload));

        IsoGainMapMatch {
            gm_item,
            tmap_item,
            metadata,
            meta_source,
            alt_color_space,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exif;

    #[test]
    fn parses_simple_boxes() {
        let mut data = make_box(b"free", b"abcd");
        data.extend_from_slice(&make_box(b"mdat", &[1, 2, 3]));
        let boxes = parse_boxes(&data, 0, data.len(), 0).unwrap();
        assert_eq!(boxes.len(), 2);
        assert_eq!(&boxes[0].boxtype, b"free");
        assert_eq!(boxes[0].payload, b"abcd");
        assert_eq!(boxes[0].file_offset, 8);
        assert_eq!(&boxes[1].boxtype, b"mdat");
        assert_eq!(boxes[1].payload, &[1, 2, 3]);
        assert_eq!(boxes[1].file_offset, 8 + 12);
    }

    #[test]
    fn rejects_bad_size() {
        let data = [0, 0, 0, 4, b'f', b'r', b'e', b'e'];
        assert!(parse_boxes(&data, 0, data.len(), 0).is_err());
    }

    #[test]
    fn heif_brand_detection_handles_heix_and_mif1_compat() {
        let mk_ftyp = |major: &[u8; 4], compats: &[&[u8; 4]]| {
            let mut p = Vec::new();
            p.extend_from_slice(major);
            p.extend_from_slice(&0u32.to_be_bytes());
            for c in compats {
                p.extend_from_slice(*c);
            }
            make_box(b"ftyp", &p)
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
    fn parses_iloc_v1_idat_and_exif_offset() {
        let mut exif_item_data = Vec::new();
        exif_item_data.extend_from_slice(&6u32.to_be_bytes());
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

        let infe = make_box(b"infe", &{
            let mut p = vec![2, 0, 0, 0];
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(b"Exif");
            p.push(0);
            p
        });
        let iinf = make_box(b"iinf", &{
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&infe);
            p
        });
        let iloc = make_box(b"iloc", &{
            let mut p = vec![1, 0, 0, 0];
            p.push(0x44);
            p.push(0x02);
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&(exif_item_data.len() as u32).to_be_bytes());
            p
        });
        let idat = make_box(b"idat", &exif_item_data);
        let meta = make_box(b"meta", &{
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iloc);
            p.extend_from_slice(&idat);
            p
        });
        let mut file = make_box(b"ftyp", b"avif\0\0\0\0avif");
        file.extend_from_slice(&meta);

        let c = parse_container(&file).unwrap();
        let tiff = c.exif_tiff.as_deref().expect("Exif TIFF must be extracted");
        assert_eq!(exif::orientation_from_tiff(tiff), Some(6));
    }

    #[test]
    fn prop_of_handles_zero_index_safely() {
        let mut ipma = HashMap::new();
        ipma.insert(1, vec![0u16, 1u16]);
        let c = IsoContainer {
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
        assert!(c.prop_of(1, b"ispe").is_some());
    }

    #[test]
    fn parses_iinf_v1_infe_v3_and_merges_multiple_ipma() {
        let infe = make_box(b"infe", &{
            let mut p = vec![3, 0, 0, 0];
            p.extend_from_slice(&42u32.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(b"tmap");
            p.push(0);
            p
        });
        let iinf = make_box(b"iinf", &{
            let mut p = vec![1, 0, 0, 0];
            p.extend_from_slice(&1u32.to_be_bytes());
            p.extend_from_slice(&infe);
            p
        });
        let ispe = make_box(b"ispe", &[0, 0, 0, 0, 0, 0, 0, 64, 0, 0, 0, 64]);
        let auxc = make_box(b"auxC", b"\0\0\0\0urn:iso:std:iso:ts:21496:-1\0subtype");
        let ipco = make_box(b"ipco", &{
            let mut p = ispe;
            p.extend_from_slice(&auxc);
            p
        });
        let ipma1 = make_box(b"ipma", &{
            let mut p = vec![1, 0, 0, 0];
            p.extend_from_slice(&1u32.to_be_bytes());
            p.extend_from_slice(&42u32.to_be_bytes());
            p.push(1);
            p.push(1);
            p
        });
        let ipma2 = make_box(b"ipma", &{
            let mut p = vec![1, 0, 0, 0];
            p.extend_from_slice(&1u32.to_be_bytes());
            p.extend_from_slice(&42u32.to_be_bytes());
            p.push(1);
            p.push(2);
            p
        });
        let iprp = make_box(b"iprp", &{
            let mut p = ipco;
            p.extend_from_slice(&ipma1);
            p.extend_from_slice(&ipma2);
            p
        });
        let meta = make_box(b"meta", &{
            let mut p = vec![0, 0, 0, 0];
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iprp);
            p
        });
        let mut file = make_box(b"ftyp", b"heic\0\0\0\0heic");
        file.extend_from_slice(&meta);

        let c = parse_container(&file).unwrap();
        assert_eq!(c.items.len(), 1);
        assert_eq!(c.items[0].id, 42);
        assert_eq!(&c.items[0].item_type, b"tmap");
        assert!(c.prop_of(42, b"ispe").is_some());
        assert_eq!(
            c.auxc_urn(42).as_deref(),
            Some("urn:iso:std:iso:ts:21496:-1")
        );
    }
}
