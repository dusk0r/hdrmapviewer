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
    // Forward compatibility: writer_version > 0 may append fields; we parse v0.
    let _writer_version = u16be(payload, 2)?;
    let flags = *payload
        .get(4)
        .ok_or_else(|| "C.2: truncated (flags)".to_string())?;
    let is_multichannel = flags & 0x80 != 0;
    let use_base_colour_space = flags & 0x40 != 0;
    // Bit 2 (0x04): backwardDirection — base rendition is HDR, gain map goes HDR→SDR.
    let backward_direction = flags & 0x04 != 0;
    // Bit 3 (0x08): useCommonDenominator — single shared denominator after flags.
    let use_common_denominator = flags & 0x08 != 0;
    let channel_count = if is_multichannel { 3 } else { 1 };

    let mut at = 5usize;
    let base_hdr_headroom: f64;
    let alternate_hdr_headroom: f64;
    let mut ch_data: Vec<(f64, f64, f64, f64, f64)>;
    if use_common_denominator {
        // Common denominator layout: one u32 denominator, then numerators only.
        let common_den = u32be(payload, at)? as f64;
        if common_den == 0.0 {
            return Err("C.2: zero common denominator".to_string());
        }
        at += 4;
        let base_hh_num = u32be(payload, at)? as f64;
        at += 4;
        let alt_hh_num = u32be(payload, at)? as f64;
        at += 4;
        base_hdr_headroom = base_hh_num / common_den;
        alternate_hdr_headroom = alt_hh_num / common_den;
        ch_data = Vec::with_capacity(channel_count);
        for _ in 0..channel_count {
            let min = u32be(payload, at)? as i32 as f64 / common_den;
            at += 4;
            let max = u32be(payload, at)? as i32 as f64 / common_den;
            at += 4;
            let gamma = u32be(payload, at)? as f64 / common_den;
            at += 4;
            let base_off = u32be(payload, at)? as i32 as f64 / common_den;
            at += 4;
            let alt_off = u32be(payload, at)? as i32 as f64 / common_den;
            at += 4;
            ch_data.push((min, max, gamma, base_off, alt_off));
        }
    } else {
        // Standard layout: independent rational (numerator + denominator) per field.
        // Per ISO 21496-1 Annex C.2, headroom values are already in log2 (stops).
        base_hdr_headroom = unsigned_rational(payload, at)?;
        at += 8;
        alternate_hdr_headroom = unsigned_rational(payload, at)?;
        at += 8;
        ch_data = Vec::with_capacity(channel_count);
        for _ in 0..channel_count {
            let min = signed_rational(payload, at)?;
            at += 8;
            let max = signed_rational(payload, at)?;
            at += 8;
            let gamma = unsigned_rational(payload, at)?;
            at += 8;
            let base_off = signed_rational(payload, at)?;
            at += 8;
            let alt_off = signed_rational(payload, at)?;
            at += 8;
            ch_data.push((min, max, gamma, base_off, alt_off));
        }
    }

    // BaseRenditionIsHDR comes from the backwardDirection flag (bit 2) or
    // the ISO 21496-1 headroom order (base_hdr_headroom > alternate_hdr_headroom).
    let base_rendition_is_hdr = backward_direction || base_hdr_headroom > alternate_hdr_headroom;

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
    let c0 = to_params(ch_data[0]);
    let channels = if is_multichannel {
        Some([c0, to_params(ch_data[1]), to_params(ch_data[2])])
    } else {
        None
    };

    let hdr_capacity_min = base_hdr_headroom.min(alternate_hdr_headroom) as f32;
    let hdr_capacity_max = base_hdr_headroom.max(alternate_hdr_headroom) as f32;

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
    fn accepts_future_writer_version() {
        let mut bytes = write_annex_c2_mono(0.0, 2.0, 1.0, 0.0, 0.0, 0.0, 2.0);
        bytes[3] = 2; // writer_version = 2 (backwards-compatible extension)
        let (m, _) = parse_annex_c2(&bytes).unwrap();
        assert!((m.gain_map_max - 2.0).abs() < 1e-5);
    }

    #[test]
    fn parses_backward_direction_flag() {
        // flags bit 2 (0x04) = backwardDirection => base_rendition_is_hdr = true
        // Use distinct base/alt offsets and realistic HDR base headroom (2.3 -> 0.0).
        let mut bytes = write_annex_c2_mono(-2.3, 0.0, 1.0, 0.02, 0.01, 2.3, 0.0);
        bytes[4] |= 0x04; // set backwardDirection
        let (m, _) = parse_annex_c2(&bytes).unwrap();
        assert!(m.base_rendition_is_hdr);
        // offsets are swapped: offset_sdr comes from alt_off, offset_hdr from base_off
        assert!((m.offset_sdr - 0.01).abs() < 1e-5);
        assert!((m.offset_hdr - 0.02).abs() < 1e-5);
        // hdr_capacity stays ordered: min <= max
        assert!((m.hdr_capacity_min - 0.0).abs() < 1e-6);
        assert!((m.hdr_capacity_max - 2.3).abs() < 1e-4);
    }

    #[test]
    fn detects_base_rendition_is_hdr_when_both_headrooms_positive() {
        // Standard ISO 21496-1 HDR base with alternate_hdr_headroom > 0.0
        let bytes = write_annex_c2_mono(-2.5, 0.0, 1.0, 0.02, 0.01, 3.0, 0.5);
        let (m, _) = parse_annex_c2(&bytes).unwrap();
        assert!(m.base_rendition_is_hdr);
        assert!((m.hdr_capacity_min - 0.5).abs() < 1e-4);
        assert!((m.hdr_capacity_max - 3.0).abs() < 1e-4);
    }

    #[test]
    fn parses_common_denominator_layout() {
        // Build a common-denominator payload manually (flags bit 3 = 0x08)
        const SCALE: u32 = 1_000_000;
        let mut out = Vec::new();
        out.extend_from_slice(&0u16.to_be_bytes()); // minimum_version
        out.extend_from_slice(&0u16.to_be_bytes()); // writer_version
        out.push(0x08); // flags: mono, useCommonDenominator
        out.extend_from_slice(&SCALE.to_be_bytes()); // common denominator
                                                     // base_hdr_headroom = 0.0
        out.extend_from_slice(&0u32.to_be_bytes());
        // alternate_hdr_headroom = 2.3
        out.extend_from_slice(&((2.3 * SCALE as f64).round() as u32).to_be_bytes());
        // channel 0: min=0.0, max=2.3, gamma=1.0, base_off=1/64, alt_off=1/64
        out.extend_from_slice(&0i32.to_be_bytes()); // min
        out.extend_from_slice(&((2.3 * SCALE as f64).round() as i32).to_be_bytes()); // max
        out.extend_from_slice(&SCALE.to_be_bytes()); // gamma = 1.0
        out.extend_from_slice(&((1.0 / 64.0 * SCALE as f64).round() as i32).to_be_bytes()); // base_off
        out.extend_from_slice(&((1.0 / 64.0 * SCALE as f64).round() as i32).to_be_bytes()); // alt_off
        let (m, consumed) = parse_annex_c2(&out).unwrap();
        assert_eq!(consumed, out.len());
        assert!((m.gain_map_max - 2.3).abs() < 1e-4);
        assert!((m.gamma - 1.0).abs() < 1e-5);
        assert!((m.offset_sdr - 1.0 / 64.0).abs() < 1e-5);
        assert!((m.hdr_capacity_max - 2.3).abs() < 1e-4);
        assert!(!m.base_rendition_is_hdr);
        assert!(!m.multichannel);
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
