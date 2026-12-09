//! Color space description helpers for ICC profiles, CICP (`nclx`), and EXIF.
//! Pure Rust, no external dependencies.

use crate::jpeg_segments::{Segment, APP2};

pub const ICC_MAGIC: &[u8] = b"ICC_PROFILE\0";

/// sRGB / Rec. 709 linear luminance weights.
pub const SRGB_LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// Display P3 (D65) linear luminance weights (row Y of Display P3 -> XYZ).
pub const P3_LUMA: [f32; 3] = [0.228_974_56, 0.691_738_5, 0.079_286_91];

/// BT.2020 (D65) linear luminance weights (row Y of BT.2020 -> XYZ).
pub const BT2020_LUMA: [f32; 3] = [0.262_700_2, 0.677_998_07, 0.059_301_72];

/// Display P3 (D65) linear -> sRGB linear 3x3 matrix.
pub const P3_TO_SRGB: [[f32; 3]; 3] = [
    [1.224_940_2, -0.224_940_18, 0.0],
    [-0.042_056_95, 1.042_056_9, 0.0],
    [-0.019_637_55, -0.078_636_05, 1.098_273_6],
];

/// sRGB linear -> Display P3 (D65) linear 3x3 matrix (inverse of `P3_TO_SRGB`).
pub const SRGB_TO_P3: [[f32; 3]; 3] = [
    [0.822_462, 0.177_538, 0.0],
    [0.033_194_2, 0.966_805_8, 0.0],
    [0.017_082_6, 0.072_397_4, 0.910_52],
];

/// BT.2020 (D65) linear -> sRGB linear 3x3 matrix.
pub const BT2020_TO_SRGB: [[f32; 3]; 3] = [
    [1.660_491, -0.587_641_1, -0.072_849_86],
    [-0.124_550_48, 1.132_899_9, -0.008_349_42],
    [-0.018_150_76, -0.100_578_9, 1.118_729_7],
];

/// sRGB (D65) linear -> CIE 1931 XYZ 3x3 matrix.
pub const SRGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.412_456_4, 0.357_576_1, 0.180_437_5],
    [0.212_672_9, 0.715_152_2, 0.072_175],
    [0.019_333_9, 0.119_192, 0.950_304_1],
];

/// Display P3 (D65) linear -> CIE 1931 XYZ 3x3 matrix.
pub const P3_TO_XYZ: [[f32; 3]; 3] = [
    [0.486_570_95, 0.265_667_7, 0.198_217_29],
    [0.228_974_56, 0.691_738_5, 0.079_286_91],
    [0.0, 0.045_113_38, 1.043_944_4],
];

/// BT.2020 (D65) linear -> CIE 1931 XYZ 3x3 matrix.
pub const BT2020_TO_XYZ: [[f32; 3]; 3] = [
    [0.636_958, 0.144_616_9, 0.168_880_98],
    [0.262_700_2, 0.677_998_07, 0.059_301_72],
    [0.0, 0.028_072_7, 1.060_985_1],
];

/// CIE 1931 XYZ (D65) -> sRGB linear 3x3 matrix.
pub const XYZ_TO_SRGB: [[f32; 3]; 3] = [
    [3.240_454_2, -1.537_138_5, -0.498_531_4],
    [-0.969_266, 1.876_010_8, 0.041_556],
    [0.055_643_4, -0.204_025_9, 1.057_225_2],
];

/// CIE 1931 xy primary vertices `[R, G, B]` for standard color spaces.
pub const SRGB_PRIMARIES_XY: [[f32; 2]; 3] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06]];
pub const P3_PRIMARIES_XY: [[f32; 2]; 3] = [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06]];
pub const BT2020_PRIMARIES_XY: [[f32; 2]; 3] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046]];
/// CIE D65 white point in xy coordinates.
pub const D65_WHITE_XY: [f32; 2] = [0.3127, 0.3290];

/// Multiply a 3x3 color matrix by a linear RGB vector.
#[inline]
pub fn mat3_mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

/// Working color space in which a gain map is evaluated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GainColorSpace {
    /// Gain map is applied directly in the decoded base RGB space (default / sRGB).
    Base,
    /// Base image is sRGB, gain map is applied in linear Display P3
    /// (`use_base_colour_space == false` with Display P3 alternate space).
    AlternateDisplayP3,
}

/// RGB primaries of an image or HDR target space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPrimaries {
    Srgb,
    DisplayP3,
    Bt2020,
}

impl ColorPrimaries {
    /// Short German/technical label for badges and legends.
    pub fn short_label(self) -> &'static str {
        match self {
            ColorPrimaries::Srgb => "sRGB",
            ColorPrimaries::DisplayP3 => "P3",
            ColorPrimaries::Bt2020 => "BT.2020",
        }
    }

    /// Infer primaries from a color space description string.
    pub fn from_description(desc: Option<&str>) -> Self {
        match desc {
            Some(s) if is_bt2020(s) => ColorPrimaries::Bt2020,
            Some(s) if is_display_p3(s) => ColorPrimaries::DisplayP3,
            _ => ColorPrimaries::Srgb,
        }
    }

    /// Linear luminance weights for these primaries.
    #[inline]
    pub fn luma_weights(self) -> [f32; 3] {
        match self {
            ColorPrimaries::Srgb => SRGB_LUMA,
            ColorPrimaries::DisplayP3 => P3_LUMA,
            ColorPrimaries::Bt2020 => BT2020_LUMA,
        }
    }

    /// Convert linear RGB in these primaries to linear sRGB (may contain
    /// negative components for out-of-sRGB wide-gamut colors).
    #[inline]
    pub fn to_srgb_linear(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            ColorPrimaries::Srgb => rgb,
            ColorPrimaries::DisplayP3 => mat3_mul(&P3_TO_SRGB, rgb),
            ColorPrimaries::Bt2020 => mat3_mul(&BT2020_TO_SRGB, rgb),
        }
    }

    /// Convert linear RGB in these primaries to CIE 1931 XYZ.
    #[inline]
    pub fn to_xyz(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            ColorPrimaries::Srgb => mat3_mul(&SRGB_TO_XYZ, rgb),
            ColorPrimaries::DisplayP3 => mat3_mul(&P3_TO_XYZ, rgb),
            ColorPrimaries::Bt2020 => mat3_mul(&BT2020_TO_XYZ, rgb),
        }
    }
}

/// True if a color space label identifies Display P3 / DCI-P3.
pub fn is_display_p3(desc: &str) -> bool {
    let up = desc.to_ascii_uppercase();
    up.contains("P3")
}

/// True if a color space label identifies BT.2020 / Rec. 2020.
pub fn is_bt2020(desc: &str) -> bool {
    let up = desc.to_ascii_uppercase();
    up.contains("2020")
}

/// True if a color space label identifies sRGB / BT.709.
pub fn is_srgb(desc: &str) -> bool {
    let low = desc.to_ascii_lowercase();
    low.contains("srgb") || low.contains("bt.709")
}

/// Luminance-invariant measure of how far a linear RGB color in `primaries`
/// lies outside the sRGB gamut triangle:
/// - `0.0`: inside sRGB (or below the dark-noise / sRGB-edge threshold)
/// - `(0.0, 1.0]`: fractional distance along the constant-hue ray from the
///   sRGB gamut boundary (`0.0`) to the `primaries` boundary (`1.0`).
///
/// Pure Display P3 red `[1, 0, 0]` and pure Display P3 green `[0, 1, 0]` both
/// evaluate to `1.0`, independent of HDR brightness scaling.
pub fn wide_gamut_excess(rgb_lin: [f32; 3], primaries: ColorPrimaries) -> f32 {
    if primaries == ColorPrimaries::Srgb {
        return 0.0;
    }
    let max_c = rgb_lin[0].max(rgb_lin[1]).max(rgb_lin[2]);
    let w = primaries.luma_weights();
    let y = w[0] * rgb_lin[0] + w[1] * rgb_lin[1] + w[2] * rgb_lin[2];
    if max_c < 0.005 || y < 0.001 {
        return 0.0;
    }
    let srgb = primaries.to_srgb_linear(rgb_lin);
    let min_srgb = srgb[0].min(srgb[1]).min(srgb[2]);
    if min_srgb >= 0.0 {
        return 0.0;
    }
    // Along the ray `W + s * (P - W)` with `W = [Y, Y, Y]`:
    // s_srgb < 1 hits the sRGB boundary (`min(sRGB) = 0`),
    // s_src >= 1 hits the source gamut boundary (`min(rgb_lin) = 0`).
    let s_srgb = y / (y - min_srgb);
    let margin = 1.0 - s_srgb;
    // Reject tiny rounding/chroma-subsampling noise right on the sRGB edge.
    const EDGE_MARGIN_EPS: f32 = 0.015;
    if margin <= EDGE_MARGIN_EPS {
        return 0.0;
    }
    let min_src = rgb_lin[0].min(rgb_lin[1]).min(rgb_lin[2]).max(0.0);
    let s_src = if y > min_src + 1e-6 {
        y / (y - min_src)
    } else {
        1.0
    };
    let denom = (s_src - s_srgb).max(1e-6);
    ((1.0 - s_srgb) / denom).clamp(0.0, 1.0)
}

/// Project a linear RGB color in `primaries` to CIE 1931 `(x, y)` chromaticity.
/// Returns `None` for (near-)black pixels where chromaticity is undefined.
#[inline]
pub fn rgb_to_cie_xy(rgb_lin: [f32; 3], primaries: ColorPrimaries) -> Option<[f32; 2]> {
    let xyz = primaries.to_xyz(rgb_lin);
    let sum = xyz[0] + xyz[1] + xyz[2];
    if sum < 1e-4 {
        return None;
    }
    Some([xyz[0] / sum, xyz[1] / sum])
}

/// Approximate vivid sRGB `[r, g, b]` color for a CIE 1931 `(x, y)` point
/// (used for coloring the CIE chromaticity heatmap).
pub fn cie_xy_to_srgb_approx(x: f32, y: f32) -> [u8; 3] {
    if y <= 1e-4 {
        return [0, 0, 0];
    }
    let xyz = [x / y, 1.0, (1.0 - x - y).max(0.0) / y];
    let lin = mat3_mul(&XYZ_TO_SRGB, xyz).map(|c| c.max(0.0));
    let max_c = lin[0].max(lin[1]).max(lin[2]).max(1e-6);
    [
        (crate::gainmap::linear_to_srgb((lin[0] / max_c).clamp(0.0, 1.0)) * 255.0).round() as u8,
        (crate::gainmap::linear_to_srgb((lin[1] / max_c).clamp(0.0, 1.0)) * 255.0).round() as u8,
        (crate::gainmap::linear_to_srgb((lin[2] / max_c).clamp(0.0, 1.0)) * 255.0).round() as u8,
    ]
}

/// Determine whether the gain map should be evaluated directly in the base
/// color space or after transforming sRGB -> Display P3.
pub fn resolve_gain_color_space(
    use_base_colour_space: bool,
    base_cs: Option<&str>,
    alt_cs: Option<&str>,
) -> GainColorSpace {
    if !use_base_colour_space && alt_cs.is_some_and(is_display_p3) && base_cs.is_none_or(is_srgb) {
        GainColorSpace::AlternateDisplayP3
    } else {
        GainColorSpace::Base
    }
}

/// Extract the human-readable profile description (`desc` tag, ICC v2 `desc`
/// or ICC v4 `mluc`) from raw ICC profile bytes.
pub fn icc_description(icc: &[u8]) -> Option<String> {
    if icc.len() < 132 {
        return None;
    }
    let tag_count = u32::from_be_bytes([icc[128], icc[129], icc[130], icc[131]]) as usize;
    let table_end = 132usize.checked_add(tag_count.checked_mul(12)?)?;
    if table_end > icc.len() {
        return None;
    }
    for i in 0..tag_count {
        let e = 132 + i * 12;
        if &icc[e..e + 4] != b"desc" {
            continue;
        }
        let off = u32::from_be_bytes([icc[e + 4], icc[e + 5], icc[e + 6], icc[e + 7]]) as usize;
        let size = u32::from_be_bytes([icc[e + 8], icc[e + 9], icc[e + 10], icc[e + 11]]) as usize;
        let tag = icc.get(off..off.checked_add(size)?)?;
        if tag.len() < 12 {
            return None;
        }
        if &tag[0..4] == b"desc" {
            // ICC v2 textDescriptionType: u32 ascii_len at offset 8
            let len = u32::from_be_bytes([tag[8], tag[9], tag[10], tag[11]]) as usize;
            let raw = tag.get(12..12usize.checked_add(len)?)?;
            let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
            let s = String::from_utf8_lossy(&raw[..end]).trim().to_string();
            if !s.is_empty() {
                return Some(s);
            }
        } else if &tag[0..4] == b"mluc" && tag.len() >= 28 {
            // ICC v4 multiLocalizedUnicodeType: count at 8, record_size at 12,
            // records start at 16 (lang(2), country(2), len(4), offset(4)).
            let rec_count = u32::from_be_bytes([tag[8], tag[9], tag[10], tag[11]]) as usize;
            if rec_count == 0 {
                return None;
            }
            let str_len = u32::from_be_bytes([tag[20], tag[21], tag[22], tag[23]]) as usize;
            let str_off = u32::from_be_bytes([tag[24], tag[25], tag[26], tag[27]]) as usize;
            let raw = tag.get(str_off..str_off.checked_add(str_len)?)?;
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|c| u16::from_be_bytes(*c))
                .collect();
            let s = String::from_utf16_lossy(&units)
                .trim_matches('\0')
                .trim()
                .to_string();
            if !s.is_empty() {
                return Some(s);
            }
        }
    }
    None
}

/// Format an ICC profile description for display.
pub fn format_icc(icc: &[u8]) -> String {
    match icc_description(icc) {
        Some(name) => format!("{name} (ICC)"),
        None => "ICC-Profil".to_string(),
    }
}

/// Assemble a JPEG ICC profile from APP2 `ICC_PROFILE\0` chunks and format it.
pub fn from_jpeg_segments(segments: &[Segment]) -> Option<String> {
    let mut chunks: Vec<(u8, &[u8])> = Vec::new();
    for s in segments {
        if s.marker == APP2
            && s.payload.len() > ICC_MAGIC.len() + 2
            && s.payload.starts_with(ICC_MAGIC)
        {
            let seq = s.payload[ICC_MAGIC.len()];
            let data = &s.payload[ICC_MAGIC.len() + 2..];
            chunks.push((seq, data));
        }
    }
    if chunks.is_empty() {
        return None;
    }
    chunks.sort_by_key(|(seq, _)| *seq);
    let mut icc = Vec::new();
    for (_, part) in chunks {
        icc.extend_from_slice(part);
    }
    Some(format_icc(&icc))
}

/// Describe a CICP / ISOBMFF `nclx` primaries + transfer pair (ITU-T H.273).
pub fn cicp_description(primaries: u16, transfer: u16) -> String {
    let p = match primaries {
        1 => {
            if transfer == 13 {
                return "sRGB".to_string();
            }
            "BT.709 / sRGB"
        }
        4 => "BT.470M",
        5 => "BT.601 (625)",
        6 => "BT.601 (525)",
        9 => "BT.2020",
        11 => "DCI-P3",
        12 => "Display P3",
        _ => return format!("CICP ({primaries}/{transfer})"),
    };
    let t = match transfer {
        1 => Some("BT.709"),
        8 => Some("Linear"),
        13 => Some("sRGB"),
        16 => Some("PQ"),
        18 => Some("HLG"),
        _ => None,
    };
    match (primaries, t) {
        (1, Some("BT.709")) => "BT.709".to_string(),
        (_, Some(tr)) if tr != "sRGB" => format!("{p} ({tr})"),
        _ => p.to_string(),
    }
}

/// Parse an ISOBMFF `colr` box payload (`nclx`, `prof`, or `rICC`).
pub fn from_isobmff_colr(payload: &[u8]) -> Option<String> {
    let ty = payload.get(0..4)?;
    match ty {
        b"nclx" => {
            if payload.len() < 10 {
                return None;
            }
            let primaries = u16::from_be_bytes([payload[4], payload[5]]);
            let transfer = u16::from_be_bytes([payload[6], payload[7]]);
            Some(format!("{} (nclx)", cicp_description(primaries, transfer)))
        }
        b"prof" | b"rICC" => Some(format_icc(&payload[4..])),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_icc_v4_mluc_description() {
        // Minimal ICC profile with one `desc` tag encoded as `mluc` ("Display P3").
        let mut icc = vec![0u8; 128];
        icc.extend_from_slice(&1u32.to_be_bytes()); // tag_count = 1
        let tag_off = 132u32 + 12;
        let text_utf16: Vec<u8> = "Display P3"
            .encode_utf16()
            .flat_map(|u| u.to_be_bytes())
            .collect();
        let mut tag = Vec::new();
        tag.extend_from_slice(b"mluc");
        tag.extend_from_slice(&0u32.to_be_bytes());
        tag.extend_from_slice(&1u32.to_be_bytes()); // 1 record
        tag.extend_from_slice(&12u32.to_be_bytes()); // record_size
        tag.extend_from_slice(b"enUS");
        tag.extend_from_slice(&(text_utf16.len() as u32).to_be_bytes());
        tag.extend_from_slice(&28u32.to_be_bytes()); // string offset inside tag
        tag.extend_from_slice(&text_utf16);

        icc.extend_from_slice(b"desc");
        icc.extend_from_slice(&tag_off.to_be_bytes());
        icc.extend_from_slice(&(tag.len() as u32).to_be_bytes());
        icc.extend_from_slice(&tag);

        assert_eq!(icc_description(&icc).as_deref(), Some("Display P3"));
        assert_eq!(format_icc(&icc), "Display P3 (ICC)");
    }

    #[test]
    fn formats_cicp_and_nclx() {
        assert_eq!(cicp_description(1, 13), "sRGB");
        assert_eq!(cicp_description(12, 13), "Display P3");
        assert_eq!(cicp_description(9, 16), "BT.2020 (PQ)");
        let nclx = [b'n', b'c', b'l', b'x', 0, 12, 0, 13, 0, 6, 0x80];
        assert_eq!(
            from_isobmff_colr(&nclx).as_deref(),
            Some("Display P3 (nclx)")
        );
    }

    #[test]
    fn wide_gamut_excess_is_fair_and_brightness_invariant() {
        // sRGB primaries never exceed sRGB.
        assert_eq!(
            wide_gamut_excess([1.0, 0.0, 0.0], ColorPrimaries::Srgb),
            0.0
        );
        // White and gray inside Display P3 are within sRGB.
        assert_eq!(
            wide_gamut_excess([0.5, 0.5, 0.5], ColorPrimaries::DisplayP3),
            0.0
        );
        // Dark noise below threshold is ignored.
        assert_eq!(
            wide_gamut_excess([0.002, 0.0, 0.0], ColorPrimaries::DisplayP3),
            0.0
        );
        // Pure Display P3 red and green both reach 1.0 regardless of HDR brightness.
        let r_sdr = wide_gamut_excess([1.0, 0.0, 0.0], ColorPrimaries::DisplayP3);
        let r_hdr = wide_gamut_excess([4.0, 0.0, 0.0], ColorPrimaries::DisplayP3);
        let g_sdr = wide_gamut_excess([0.0, 1.0, 0.0], ColorPrimaries::DisplayP3);
        let b_sdr = wide_gamut_excess([0.0, 0.0, 1.0], ColorPrimaries::DisplayP3);
        assert!((r_sdr - 1.0).abs() < 1e-4, "P3 red: {r_sdr}");
        assert!(
            (r_hdr - r_sdr).abs() < 1e-5,
            "HDR invariance: {r_hdr} vs {r_sdr}"
        );
        assert!((g_sdr - 1.0).abs() < 1e-4, "P3 green: {g_sdr}");
        // P3 blue shares sRGB's blue primary -> 0.0 excess.
        assert_eq!(b_sdr, 0.0);
    }

    #[test]
    fn rgb_to_cie_xy_matches_standard_primaries_and_white() {
        let w = rgb_to_cie_xy([1.0, 1.0, 1.0], ColorPrimaries::DisplayP3).unwrap();
        assert!((w[0] - D65_WHITE_XY[0]).abs() < 0.001);
        assert!((w[1] - D65_WHITE_XY[1]).abs() < 0.001);
        let p3_r = rgb_to_cie_xy([1.0, 0.0, 0.0], ColorPrimaries::DisplayP3).unwrap();
        assert!((p3_r[0] - P3_PRIMARIES_XY[0][0]).abs() < 0.001);
        assert!((p3_r[1] - P3_PRIMARIES_XY[0][1]).abs() < 0.001);
        let p3_g = rgb_to_cie_xy([0.0, 1.0, 0.0], ColorPrimaries::DisplayP3).unwrap();
        assert!((p3_g[0] - P3_PRIMARIES_XY[1][0]).abs() < 0.001);
        assert!((p3_g[1] - P3_PRIMARIES_XY[1][1]).abs() < 0.001);
        assert!(rgb_to_cie_xy([0.0, 0.0, 0.0], ColorPrimaries::Srgb).is_none());
    }
}
