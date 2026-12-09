//! Minimal EXIF reader: extracts Orientation (0x0112, IFD0) and Apple
//! MakerNote HDR headroom tags (ExifIFD -> MakerNote -> tags 33 & 48).

use crate::jpeg_segments::{Segment, APP1};

pub const EXIF_MAGIC: &[u8; 6] = b"Exif\0\0";
const TAG_ORIENTATION: u16 = 0x0112;
const TAG_EXIF_IFD: u16 = 0x8769;
const TAG_MAKER_NOTE: u16 = 0x927C;
const TAG_COLOR_SPACE: u16 = 0xA001;
const APPLE_MAKER_TAG_33: u16 = 0x0021;
const APPLE_MAKER_TAG_48: u16 = 0x0030;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_RATIONAL: u16 = 5;
const TYPE_SRATIONAL: u16 = 10;
const TYPE_FLOAT: u16 = 11;
const TYPE_IFD: u16 = 13;

/// Returns the EXIF orientation (1..=8) if present.
pub fn orientation(segments: &[Segment]) -> Option<u16> {
    for s in segments {
        if s.marker == APP1 && s.payload.starts_with(EXIF_MAGIC) {
            return orientation_from_tiff(&s.payload[EXIF_MAGIC.len()..]);
        }
    }
    None
}

/// Parse the orientation from a raw EXIF TIFF structure (used by AVIF Exif items).
pub fn orientation_from_tiff(t: &[u8]) -> Option<u16> {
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
        return None;
    }
    let ifd = r32(4)? as usize;
    let count = r16(ifd)? as usize;
    for i in 0..count {
        let e = ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        if r16(e)? == TAG_ORIENTATION && r16(e + 2)? == TYPE_SHORT {
            // SHORT with count 1 is stored inline in the value field
            return r16(e + 8);
        }
    }
    None
}

/// Extract EXIF ColorSpace (ExifIFD tag 0xA001) from JPEG APP1 segments.
pub fn color_space_from_segments(segments: &[Segment]) -> Option<&'static str> {
    for s in segments {
        if s.marker == APP1 && s.payload.starts_with(EXIF_MAGIC) {
            return color_space_from_tiff(&s.payload[EXIF_MAGIC.len()..]);
        }
    }
    None
}

/// Extract EXIF ColorSpace (ExifIFD tag 0xA001) from raw EXIF TIFF bytes.
pub fn color_space_from_tiff(t: &[u8]) -> Option<&'static str> {
    if t.len() < 8 {
        return None;
    }
    let le = match &t[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let r16 = |o: usize| -> Option<u16> {
        let b = t.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let r32 = |o: usize| -> Option<u32> {
        let b = t.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    if r16(2)? != 42 {
        return None;
    }
    let ifd0 = r32(4)? as usize;
    let count0 = r16(ifd0)? as usize;
    let mut exif_ifd = None;
    for i in 0..count0 {
        let e = ifd0.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        let tag = r16(e)?;
        let ty = r16(e + 2)?;
        if tag == TAG_EXIF_IFD && (ty == TYPE_LONG || ty == TYPE_IFD) {
            exif_ifd = Some(r32(e + 8)? as usize);
            break;
        }
    }
    let exif_ifd = exif_ifd?;
    let count_e = r16(exif_ifd)? as usize;
    for i in 0..count_e {
        let e = exif_ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        if r16(e)? == TAG_COLOR_SPACE && r16(e + 2)? == TYPE_SHORT {
            return match r16(e + 8)? {
                1 => Some("sRGB (EXIF)"),
                0xFFFF => Some("Unkalibriert (EXIF)"),
                _ => None,
            };
        }
    }
    None
}

/// Compute HDR headroom in log2 stops from Apple MakerNote tags 33 and 48
/// per Apple's "Applying Apple HDR effect to your photos" specification.
pub fn apple_headroom_stops(maker33: f32, maker48: f32) -> f32 {
    let stops = if maker33 < 1.0 {
        if maker48 <= 0.01 {
            -20.0 * maker48 + 1.8
        } else {
            -0.101 * maker48 + 1.601
        }
    } else if maker48 <= 0.01 {
        -70.0 * maker48 + 3.0
    } else {
        -0.303 * maker48 + 2.303
    };
    stops.max(0.0)
}

/// Extract Apple MakerNote HDR headroom in log2 stops from a raw EXIF TIFF block
/// (`ExifIFD` -> `MakerNote` -> Apple iOS IFD tags 33 and 48).
pub fn apple_headroom_stops_from_tiff(t: &[u8]) -> Option<f32> {
    let (maker33, maker48) = apple_maker_tags_from_tiff(t)?;
    Some(apple_headroom_stops(maker33, maker48))
}

/// Extract raw Apple MakerNote `(maker33, maker48)` float values from EXIF TIFF.
pub fn apple_maker_tags_from_tiff(t: &[u8]) -> Option<(f32, f32)> {
    if t.len() < 8 {
        return None;
    }
    let le = match &t[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let r16 = |buf: &[u8], o: usize, is_le: bool| -> Option<u16> {
        let b = buf.get(o..o + 2)?;
        Some(if is_le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let r32 = |buf: &[u8], o: usize, is_le: bool| -> Option<u32> {
        let b = buf.get(o..o + 4)?;
        Some(if is_le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    if r16(t, 2, le)? != 42 {
        return None;
    }

    // Find ExifIFD pointer in IFD0
    let ifd0 = r32(t, 4, le)? as usize;
    let count0 = r16(t, ifd0, le)? as usize;
    let mut exif_ifd: Option<usize> = None;
    for i in 0..count0 {
        let e = ifd0.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        let tag = r16(t, e, le)?;
        let ty = r16(t, e + 2, le)?;
        if tag == TAG_EXIF_IFD && (ty == TYPE_LONG || ty == TYPE_IFD) {
            exif_ifd = Some(r32(t, e + 8, le)? as usize);
            break;
        }
    }
    let exif_ifd = exif_ifd?;

    // Find MakerNote in ExifIFD
    let count_e = r16(t, exif_ifd, le)? as usize;
    let mut mn_slice: Option<&[u8]> = None;
    for i in 0..count_e {
        let e = exif_ifd.checked_add(2)?.checked_add(i.checked_mul(12)?)?;
        if r16(t, e, le)? == TAG_MAKER_NOTE {
            let len = r32(t, e + 4, le)? as usize;
            let off = r32(t, e + 8, le)? as usize;
            let end = off.checked_add(len)?;
            mn_slice = t.get(off..end);
            break;
        }
    }
    let mn = mn_slice?;

    // Apple MakerNote header: "Apple iOS\0" (10 bytes) + version (2 bytes)
    // + byte order "MM"/"II" (2 bytes), followed by a standard TIFF IFD at offset 14
    // whose offsets are relative to the start of the MakerNote buffer.
    if mn.len() < 16 || !mn.starts_with(b"Apple iOS\0") {
        return None;
    }
    let mn_le = match &mn[12..14] {
        b"II" => true,
        b"MM" => false,
        _ => le,
    };
    let mn_count = r16(mn, 14, mn_le)? as usize;
    let mut tag33: Option<f32> = None;
    let mut tag48: Option<f32> = None;

    for i in 0..mn_count {
        let e = 16usize.checked_add(i.checked_mul(12)?)?;
        let tag = r16(mn, e, mn_le)?;
        if tag != APPLE_MAKER_TAG_33 && tag != APPLE_MAKER_TAG_48 {
            continue;
        }
        let ty = r16(mn, e + 2, mn_le)?;
        let val = match ty {
            TYPE_SRATIONAL => {
                let off = r32(mn, e + 8, mn_le)? as usize;
                let num = r32(mn, off, mn_le)? as i32;
                let den = r32(mn, off + 4, mn_le)? as i32;
                if den == 0 {
                    None
                } else {
                    Some(num as f32 / den as f32)
                }
            }
            TYPE_RATIONAL => {
                let off = r32(mn, e + 8, mn_le)? as usize;
                let num = r32(mn, off, mn_le)?;
                let den = r32(mn, off + 4, mn_le)?;
                if den == 0 {
                    None
                } else {
                    Some(num as f32 / den as f32)
                }
            }
            TYPE_FLOAT => Some(f32::from_bits(r32(mn, e + 8, mn_le)?)),
            _ => None,
        };
        if tag == APPLE_MAKER_TAG_33 {
            tag33 = val;
        } else {
            tag48 = val;
        }
    }

    Some((tag33?, tag48?))
}

pub fn orientation_description(o: u16) -> &'static str {
    match o {
        1 => "1 – normal",
        2 => "2 – horizontal gespiegelt",
        3 => "3 – 180° gedreht",
        4 => "4 – vertikal gespiegelt",
        5 => "5 – transponiert",
        6 => "6 – 90° rechts gedreht",
        7 => "7 – quer transponiert",
        8 => "8 – 90° links gedreht",
        _ => "unbekannt",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exif_payload(orient: u16) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(EXIF_MAGIC);
        p.extend_from_slice(b"II");
        p.extend_from_slice(&42u16.to_le_bytes());
        p.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
        p.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
        p.extend_from_slice(&TAG_ORIENTATION.to_le_bytes());
        p.extend_from_slice(&TYPE_SHORT.to_le_bytes());
        p.extend_from_slice(&1u32.to_le_bytes());
        p.extend_from_slice(&orient.to_le_bytes());
        p.extend_from_slice(&0u16.to_le_bytes());
        p.extend_from_slice(&0u32.to_le_bytes()); // next IFD
        p
    }

    #[test]
    fn reads_orientation() {
        let segs = vec![Segment {
            marker: APP1,
            payload: exif_payload(6),
            file_offset: 2,
        }];
        assert_eq!(orientation(&segs), Some(6));
    }

    #[test]
    fn ignores_non_exif_app1() {
        let segs = vec![Segment {
            marker: APP1,
            payload: b"http://ns.adobe.com/xap/1.0/\0<x/>".to_vec(),
            file_offset: 2,
        }];
        assert_eq!(orientation(&segs), None);
    }

    #[test]
    fn apple_headroom_formula_matches_spec() {
        // Values from samples/heic/hdr-sample.heic: maker33=1.0255, maker48=0.001686
        let stops = apple_headroom_stops(117926.0 / 114993.0, 769.0 / 456192.0);
        assert!((stops - 2.882).abs() < 0.005, "stops = {stops}");
        // Branch maker33 < 1.0, maker48 <= 0.01
        assert!((apple_headroom_stops(0.5, 0.0) - 1.8).abs() < 1e-5);
        // Branch maker33 < 1.0, maker48 > 0.01
        assert!((apple_headroom_stops(0.5, 1.0) - 1.5).abs() < 1e-5);
        // Branch maker33 >= 1.0, maker48 > 0.01
        assert!((apple_headroom_stops(1.5, 1.0) - 2.0).abs() < 1e-5);
    }
}
