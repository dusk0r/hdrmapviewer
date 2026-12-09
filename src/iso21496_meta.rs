//! ISO 21496-1 Annex C.2 binary `GainMapMetadata` parser (big-endian).
//! Used by the AVIF `tmap` item body and the JPEG XL `jhgm` box.

use crate::gainmap::{ChannelParams, GainCurve, GainMapMetadata};

fn u16be(p: &[u8], o: usize) -> Result<u16, String> {
    p.get(o..o + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or_else(|| "C.2: truncated (u16)".to_string())
}

fn u32be(p: &[u8], o: usize) -> Result<u32, String> {
    p.get(o..o + 4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
        .ok_or_else(|| "C.2: truncated (u32)".to_string())
}

/// signed rational (i32 numerator, u32 denominator), big-endian
fn signed_rational(p: &[u8], o: usize) -> Result<f64, String> {
    let num = u32be(p, o)? as i32;
    let den = u32be(p, o + 4)?;
    if den == 0 {
        return Err("C.2: zero denominator".to_string());
    }
    Ok(num as f64 / den as f64)
}

/// unsigned rational (u32 numerator, u32 denominator), big-endian
fn unsigned_rational(p: &[u8], o: usize) -> Result<f64, String> {
    let num = u32be(p, o)?;
    let den = u32be(p, o + 4)?;
    if den == 0 {
        return Err("C.2: zero denominator".to_string());
    }
    Ok(num as f64 / den as f64)
}

/// Parse an Annex C.2 `GainMapMetadata` payload. Returns the metadata and the
/// number of bytes consumed (so callers can find an appended codestream).
pub fn parse_annex_c2(payload: &[u8]) -> Result<(GainMapMetadata, usize), String> {
    let minimum_version = u16be(payload, 0)?;
    if minimum_version != 0 {
        return Err(format!(
            "C.2: unsupported minimum_version {minimum_version}"
        ));
    }
    let _writer_version = u16be(payload, 2)?;
    let flags = *payload
        .get(4)
        .ok_or_else(|| "C.2: truncated (flags)".to_string())?;
    let is_multichannel = flags & 0x80 != 0;
    let use_base_colour_space = flags & 0x40 != 0;
    let channel_count = if is_multichannel { 3 } else { 1 };

    // Per ISO 21496-1 Annex C.2, headroom values are already in log2 (stops).
    let base_hdr_headroom = unsigned_rational(payload, 5)?;
    let alternate_hdr_headroom = unsigned_rational(payload, 13)?;

    let mut at = 21usize;
    let ch = |o: usize| -> Result<(f64, f64, f64, f64, f64), String> {
        Ok((
            signed_rational(payload, at + o)?,
            signed_rational(payload, at + o + 8)?,
            unsigned_rational(payload, at + o + 16)?,
            signed_rational(payload, at + o + 24)?,
            signed_rational(payload, at + o + 32)?,
        ))
    };
    let base_rendition_is_hdr = base_hdr_headroom > alternate_hdr_headroom;
    let to_params = |(min, max, gamma, base_off, alt_off): (f64, f64, f64, f64, f64)| {
        let (offset_sdr, offset_hdr) = if base_rendition_is_hdr {
            (alt_off as f32, base_off as f32)
        } else {
            (base_off as f32, alt_off as f32)
        };
        ChannelParams {
            gain_map_min: min as f32,
            gain_map_max: max as f32,
            gamma: gamma as f32,
            offset_sdr,
            offset_hdr,
        }
    };
    let c0 = to_params(ch(0)?);
    let channels = if is_multichannel {
        let c1 = to_params(ch(40)?);
        let c2 = to_params(ch(80)?);
        Some([c0, c1, c2])
    } else {
        None
    };
    at += 40 * channel_count;

    let (hdr_capacity_min, hdr_capacity_max) = if base_rendition_is_hdr {
        (alternate_hdr_headroom as f32, base_hdr_headroom as f32)
    } else {
        (base_hdr_headroom as f32, alternate_hdr_headroom as f32)
    };

    let meta = GainMapMetadata {
        version: format!("ISO 21496-1 C.2 (min version {minimum_version})"),
        gain_map_min: c0.gain_map_min,
        gain_map_max: c0.gain_map_max,
        gamma: c0.gamma,
        offset_sdr: c0.offset_sdr,
        offset_hdr: c0.offset_hdr,
        hdr_capacity_min,
        hdr_capacity_max,
        base_rendition_is_hdr,
        weight: None,
        multichannel: is_multichannel,
        channels,
        use_base_colour_space,
        curve: GainCurve::Iso21496,
    };
    Ok((meta, at))
}

/// Serialize Annex C.2 metadata (monochrome), used by the synthetic test builder.
/// `base_headroom` and `alt_headroom` are log2 stops (e.g. `0.0` for SDR, `2.0` for 4x).
pub fn write_annex_c2_mono(
    min: f64,
    max: f64,
    gamma: f64,
    base_off: f64,
    alt_off: f64,
    base_headroom: f64,
    alt_headroom: f64,
) -> Vec<u8> {
    const SCALE: u32 = 1_000_000;
    let mut out = Vec::new();
    out.extend_from_slice(&0u16.to_be_bytes()); // minimum_version
    out.extend_from_slice(&0u16.to_be_bytes()); // writer_version
    out.push(0u8); // flags: mono, base colour space = no
    let rat_u = |v: f64| {
        let n = (v.max(0.0) * SCALE as f64).round() as u32;
        let mut b = Vec::with_capacity(8);
        b.extend_from_slice(&n.to_be_bytes());
        b.extend_from_slice(&SCALE.to_be_bytes());
        b
    };
    let rat_s = |v: f64| {
        let n = (v * SCALE as f64).round() as i32;
        let mut b = Vec::with_capacity(8);
        b.extend_from_slice(&n.to_be_bytes());
        b.extend_from_slice(&SCALE.to_be_bytes());
        b
    };
    out.extend_from_slice(&rat_u(base_headroom));
    out.extend_from_slice(&rat_u(alt_headroom));
    out.extend_from_slice(&rat_s(min));
    out.extend_from_slice(&rat_s(max));
    out.extend_from_slice(&rat_u(gamma));
    out.extend_from_slice(&rat_s(base_off));
    out.extend_from_slice(&rat_s(alt_off));
    out
}

/// Serialize Annex C.2 metadata (3-channel RGB, 141 bytes).
/// `base_headroom` and `alt_headroom` are log2 stops (e.g. `0.0` for SDR, `2.3` for ~5x).
#[allow(clippy::too_many_arguments)]
pub fn write_annex_c2_rgb(
    min: [f64; 3],
    max: [f64; 3],
    gamma: [f64; 3],
    base_off: [f64; 3],
    alt_off: [f64; 3],
    base_headroom: f64,
    alt_headroom: f64,
    use_base_colour_space: bool,
) -> Vec<u8> {
    const SCALE: u32 = 1_000_000;
    let mut out = Vec::with_capacity(141);
    out.extend_from_slice(&0u16.to_be_bytes()); // minimum_version
    out.extend_from_slice(&0u16.to_be_bytes()); // writer_version
    let flags = 0x80u8 | if use_base_colour_space { 0x40 } else { 0x00 };
    out.push(flags);
    let rat_u = |v: f64| {
        let n = (v.max(0.0) * SCALE as f64).round() as u32;
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&n.to_be_bytes());
        b[4..].copy_from_slice(&SCALE.to_be_bytes());
        b
    };
    let rat_s = |v: f64| {
        let n = (v * SCALE as f64).round() as i32;
        let mut b = [0u8; 8];
        b[..4].copy_from_slice(&n.to_be_bytes());
        b[4..].copy_from_slice(&SCALE.to_be_bytes());
        b
    };
    out.extend_from_slice(&rat_u(base_headroom));
    out.extend_from_slice(&rat_u(alt_headroom));
    for c in 0..3 {
        out.extend_from_slice(&rat_s(min[c]));
        out.extend_from_slice(&rat_s(max[c]));
        out.extend_from_slice(&rat_u(gamma[c]));
        out.extend_from_slice(&rat_s(base_off[c]));
        out.extend_from_slice(&rat_s(alt_off[c]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_mono() {
        let bytes = write_annex_c2_mono(0.0, 2.3, 1.0, 0.015625, 0.015625, 0.0, 2.3);
        let (m, consumed) = parse_annex_c2(&bytes).unwrap();
        assert_eq!(consumed, bytes.len());
        assert!((m.gain_map_min - 0.0).abs() < 1e-5);
        assert!((m.gain_map_max - 2.3).abs() < 1e-5);
        assert!((m.gamma - 1.0).abs() < 1e-5);
        assert!((m.offset_sdr - 0.015625).abs() < 1e-5);
        assert!((m.hdr_capacity_min - 0.0).abs() < 1e-5);
        assert!((m.hdr_capacity_max - 2.3).abs() < 1e-5);
        assert!(!m.base_rendition_is_hdr);
    }

    #[test]
    fn parses_real_sample_61_bytes() {
        // Exact 61-byte ISO 21496-1 Annex C.2 payload from samples/ultrahdr/20260812_202128.jpg
        let payload: [u8; 61] = [
            0x00, 0x00, 0x00, 0x00, 0x40, // versions + flags (mono, use_base_colour_space)
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, // base_hdr_headroom = 0.0
            0x00, 0x93, 0x33, 0x33, 0x00, 0x40, 0x00, 0x00, // alt_hdr_headroom = 2.3
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, // gain_map_min = 0.0
            0x00, 0x93, 0x33, 0x33, 0x00, 0x40, 0x00, 0x00, // gain_map_max = 2.3
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, // gamma = 1.0
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, // base_offset = 0.0
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x01, // alt_offset = 0.0
        ];
        let (m, consumed) = parse_annex_c2(&payload).unwrap();
        assert_eq!(consumed, 61);
        assert!((m.hdr_capacity_min - 0.0).abs() < 1e-6);
        assert!((m.hdr_capacity_max - 2.3).abs() < 1e-4);
        assert!((m.gain_map_min - 0.0).abs() < 1e-6);
        assert!((m.gain_map_max - 2.3).abs() < 1e-4);
        assert!((m.gamma - 1.0).abs() < 1e-6);
        assert!(!m.base_rendition_is_hdr);
    }

    #[test]
    fn rejects_unsupported_minimum_version() {
        let mut bytes = write_annex_c2_mono(0.0, 2.0, 1.0, 0.0, 0.0, 0.0, 2.0);
        bytes[1] = 1; // minimum_version = 1
        assert!(parse_annex_c2(&bytes).is_err());
    }

    #[test]
    fn consumed_allows_appended_codestream() {
        let mut bytes = write_annex_c2_mono(0.0, 1.0, 1.0, 0.0, 0.0, 0.0, 1.0);
        bytes.extend_from_slice(&[0xFF, 0x0A, 1, 2, 3]);
        let (m, consumed) = parse_annex_c2(&bytes).unwrap();
        assert_eq!(&bytes[consumed..], &[0xFF, 0x0A, 1, 2, 3]);
        assert!((m.gain_map_max - 1.0).abs() < 1e-6);
    }

    #[test]
    fn roundtrip_rgb_multichannel() {
        let bytes = write_annex_c2_rgb(
            [-0.5, -0.2, -0.1],
            [2.4, 2.3, 2.2],
            [1.0, 1.0, 1.0],
            [0.015625; 3],
            [0.015625; 3],
            0.0,
            2.3,
            false,
        );
        assert_eq!(bytes.len(), 141);
        let (m, consumed) = parse_annex_c2(&bytes).unwrap();
        assert_eq!(consumed, 141);
        assert!(m.multichannel);
        assert!(!m.use_base_colour_space);
        assert!((m.gain_map_min - (-0.5)).abs() < 1e-5);
        assert!((m.gain_map_max - 2.4).abs() < 1e-5);
        let chs = m.channels.expect("3 channels expected");
        assert!((chs[1].gain_map_min - (-0.2)).abs() < 1e-5);
        assert!((chs[2].gain_map_max - 2.2).abs() < 1e-5);
        assert!((m.hdr_capacity_max - 2.3).abs() < 1e-5);
    }
}
