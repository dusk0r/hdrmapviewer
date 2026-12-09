//! Minimal JPEG marker/segment parser (pure Rust, no dependencies).
//!
//! Iterates over all marker segments up to the first SOS (start of scan).
//! Payloads of interest for Ultra HDR live before the entropy-coded data:
//! APP1 (XMP), APP2 (MPF, ISO 21496-1 metadata).

#[derive(Clone, Debug)]
pub struct Segment {
    pub marker: u8,
    /// Payload bytes (segment length field excluded).
    pub payload: Vec<u8>,
    /// Absolute offset of `payload[0]` within the file.
    pub file_offset: usize,
}

pub const APP1: u8 = 0xE1;
pub const APP2: u8 = 0xE2;
pub const SOS: u8 = 0xDA;
pub const EOI: u8 = 0xD9;

/// Parse all marker segments of a JPEG file up to (excluding) SOS.
pub fn parse_segments(data: &[u8]) -> Result<Vec<Segment>, String> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err("kein JPEG: SOI-Marker (FF D8) fehlt".to_string());
    }
    let mut out = Vec::new();
    let mut pos = 2usize;
    while pos < data.len() {
        // resync to next 0xFF (skip garbage / fill bytes)
        if data[pos] != 0xFF {
            pos += 1;
            continue;
        }
        let mut m = pos + 1;
        while m < data.len() && data[m] == 0xFF {
            m += 1; // fill bytes
        }
        if m >= data.len() {
            break;
        }
        let marker = data[m];
        pos = m + 1;
        match marker {
            0xD8 | 0x01 | 0xD0..=0xD7 => continue, // standalone markers
            EOI | SOS => break,                    // image data follows
            _ => {
                if pos + 2 > data.len() {
                    break;
                }
                let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
                if len < 2 || pos + len > data.len() {
                    return Err(format!(
                        "ungültige Segmentlänge {len} bei Marker 0x{marker:02X}"
                    ));
                }
                let payload = data[pos + 2..pos + len].to_vec();
                out.push(Segment {
                    marker,
                    payload,
                    file_offset: pos + 2,
                });
                pos += len;
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_app_segments() {
        // SOI, APP1 "XMP", APP2 "MPF", SOS
        let mut data = vec![0xFF, 0xD8];
        data.extend_from_slice(&[0xFF, 0xE1, 0x00, 0x06]); // len=6 -> 4 payload bytes
        data.extend_from_slice(b"XMP!");
        data.extend_from_slice(&[0xFF, 0xE2, 0x00, 0x05]); // len=5 -> 3 payload bytes
        data.extend_from_slice(b"MPF");
        data.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);
        let segs = parse_segments(&data).unwrap();
        assert_eq!(segs.len(), 2);
        assert_eq!(segs[0].marker, APP1);
        assert_eq!(segs[0].payload, b"XMP!");
        assert_eq!(segs[0].file_offset, 6);
        assert_eq!(segs[1].marker, APP2);
        assert_eq!(segs[1].payload, b"MPF");
    }

    #[test]
    fn rejects_non_jpeg() {
        assert!(parse_segments(b"not a jpeg at all").is_err());
    }
}
