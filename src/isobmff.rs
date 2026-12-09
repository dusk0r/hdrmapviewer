//! Minimal ISOBMFF (ISO Base Media File Format) box parser — enough for AVIF:
//! `ftyp`, `meta` (and its children `hdlr`/`pitm`/`iinf`/`iprp`/`iref`/`iloc`),
//! `mdat`.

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

/// Build a box (helper for the synthetic test container builder).
pub fn make_box(boxtype: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 8);
    out.extend_from_slice(&((payload.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(boxtype);
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
