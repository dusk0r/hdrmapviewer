//! MPF (Multi-Picture Format, JEITA CP-3451) parsing for the APP2 `MPF\0`
//! segment. The MPF index describes the embedded secondary images; for Ultra
//! HDR JPEGs the second entry points at the gain-map JPEG.
//!
//! Entry offsets are relative to the start of the TIFF header (i.e. the byte
//! right after `MPF\0`).

#[derive(Clone, Debug)]
pub struct MpfEntry {
    pub attributes: u32,
    pub size: u32,
    /// Offset relative to the TIFF header start; 0 for the primary image.
    pub offset: u32,
}

pub const MPF_MAGIC: &[u8; 4] = b"MPF\0";
const TAG_MP_ENTRY: u16 = 0xB002;
const TYPE_UNDEFINED: u16 = 7;

/// Parse the MPF index from an APP2 payload. Returns None if not MPF.
pub fn parse_mpf(payload: &[u8]) -> Option<Vec<MpfEntry>> {
    if payload.len() < 8 || &payload[0..4] != MPF_MAGIC {
        return None;
    }
    let t = &payload[4..]; // TIFF header
    if t.len() < 8 {
        return None;
    }
    let le = match &t[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let r16 = |o: usize| -> Option<u16> {
        if o + 2 > t.len() {
            None
        } else if le {
            Some(u16::from_le_bytes([t[o], t[o + 1]]))
        } else {
            Some(u16::from_be_bytes([t[o], t[o + 1]]))
        }
    };
    let r32 = |o: usize| -> Option<u32> {
        if o + 4 > t.len() {
            None
        } else if le {
            Some(u32::from_le_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]))
        } else {
            Some(u32::from_be_bytes([t[o], t[o + 1], t[o + 2], t[o + 3]]))
        }
    };
    if r16(2)? != 42 {
        return None; // not a TIFF header
    }
    let ifd = r32(4)? as usize;
    let count = r16(ifd)? as usize;
    let mut entries = Vec::new();
    for i in 0..count {
        let e = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        let tag = r16(e)?;
        let typ = r16(e + 2)?;
        let cnt = r32(e + 4)? as usize;
        if tag == TAG_MP_ENTRY && typ == TYPE_UNDEFINED {
            // value is inline if <= 4 bytes, otherwise an offset (rel. to TIFF header)
            let base = if cnt <= 4 {
                e + 8
            } else {
                r32(e + 8)? as usize
            };
            let n = cnt / 16;
            for j in 0..n {
                let o = base.checked_add(j.checked_mul(16)?)?;
                entries.push(MpfEntry {
                    attributes: r32(o)?,
                    size: r32(o + 4)?,
                    offset: r32(o + 8)?,
                });
            }
        }
    }
    Some(entries)
}

/// Locate the first secondary JPEG (non-zero offset, starting with SOI `FF D8`)
/// referenced by an APP2 `MPF\0` segment in `segments`.
/// Returns `(secondary_jpeg_slice, mpf_entry_count)`.
pub fn locate_secondary_jpeg<'a>(
    data: &'a [u8],
    segments: &[crate::jpeg_segments::Segment],
) -> (Option<&'a [u8]>, usize) {
    let mut mpf_count = 0usize;
    for s in segments {
        if s.marker == crate::jpeg_segments::APP2 && s.payload.starts_with(MPF_MAGIC) {
            if let Some(entries) = parse_mpf(&s.payload) {
                mpf_count = entries.len();
                for e in &entries {
                    if e.offset != 0 && e.size >= 4 {
                        let abs = s.file_offset + 4 + e.offset as usize;
                        let end = abs + e.size as usize;
                        if end <= data.len() && &data[abs..abs + 2] == b"\xFF\xD8" {
                            return (Some(&data[abs..end]), mpf_count);
                        }
                    }
                }
            }
        }
    }
    (None, mpf_count)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_mpf(entries: &[(u32, u32, u32)]) -> Vec<u8> {
        // minimal little-endian MPF: TIFF header + IFD with one 0xB002 entry
        let mut p = Vec::new();
        p.extend_from_slice(MPF_MAGIC);
        p.extend_from_slice(b"II");
        p.extend_from_slice(&42u16.to_le_bytes());
        p.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at offset 8
        let data_off = 8 + 2 + 12 + 4; // after IFD
        p.extend_from_slice(&(1u16).to_le_bytes()); // 1 IFD entry
        p.extend_from_slice(&TAG_MP_ENTRY.to_le_bytes());
        p.extend_from_slice(&TYPE_UNDEFINED.to_le_bytes());
        p.extend_from_slice(&((entries.len() * 16) as u32).to_le_bytes());
        p.extend_from_slice(&(data_off as u32).to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
        for (attr, size, off) in entries {
            p.extend_from_slice(&attr.to_le_bytes());
            p.extend_from_slice(&size.to_le_bytes());
            p.extend_from_slice(&off.to_le_bytes());
            p.extend_from_slice(&0u16.to_le_bytes());
            p.extend_from_slice(&0u16.to_le_bytes());
        }
        p
    }

    #[test]
    fn parses_entries() {
        let p = build_mpf(&[(0, 1000, 0), (0, 28271, 2000)]);
        let e = parse_mpf(&p).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].offset, 0);
        assert_eq!(e[1].size, 28271);
        assert_eq!(e[1].offset, 2000);
    }

    #[test]
    fn rejects_non_mpf() {
        assert!(parse_mpf(b"something else").is_none());
    }
}
