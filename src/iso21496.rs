//! Detection of the ISO 21496-1 APP2 metadata segment
//! (`urn:iso:std:iso:ts:21496:-1`). The binary payload is kept raw and shown
//! as a hex preview in the UI; the authoritative values are parsed from XMP.

use crate::jpeg_segments::{Segment, APP2};

pub const URN: &[u8] = b"urn:iso:std:iso:ts:21496:-1";

/// Returns the raw metadata bytes (after URN + NUL) if the segment exists.
pub fn find(segments: &[Segment]) -> Option<Vec<u8>> {
    for s in segments {
        if s.marker == APP2
            && s.payload.len() > URN.len() + 1
            && &s.payload[..URN.len()] == URN
            && s.payload[URN.len()] == 0
        {
            return Some(s.payload[URN.len() + 1..].to_vec());
        }
    }
    None
}

pub fn is_iso21496_urn(payload: &[u8]) -> bool {
    payload.len() > URN.len() && &payload[..URN.len()] == URN
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jpeg_segments::Segment;

    #[test]
    fn finds_segment() {
        let mut payload = URN.to_vec();
        payload.push(0);
        payload.extend_from_slice(&[1, 2, 3, 4]);
        let segs = vec![Segment {
            marker: APP2,
            payload,
            file_offset: 100,
        }];
        assert_eq!(find(&segs), Some(vec![1, 2, 3, 4]));
    }
}
