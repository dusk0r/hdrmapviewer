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

/// Adobe RGB (1998, D65) linear luminance weights (row Y of Adobe RGB -> XYZ).
pub const ADOBE_RGB_LUMA: [f32; 3] = [0.297_376_9, 0.627_349_1, 0.075_274_1];

/// ProPhoto RGB (ROMM RGB, Bradford-adapted D50 -> D65) linear luminance weights.
pub const PROPHOTO_LUMA: [f32; 3] = [0.268_338, 0.715_126_8, 0.016_535_2];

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

/// Adobe RGB (1998, D65) linear -> sRGB linear 3x3 matrix.
pub const ADOBE_RGB_TO_SRGB: [[f32; 3]; 3] = [
    [1.398_283_2, -0.398_283_2, 0.0],
    [0.0, 1.0, 0.0],
    [0.0, -0.042_938_3, 1.042_938_3],
];

/// ProPhoto RGB (ROMM RGB, Bradford-adapted D50 -> D65) linear -> sRGB linear 3x3 matrix.
pub const PROPHOTO_TO_SRGB: [[f32; 3]; 3] = [
    [2.034_076, -0.727_334_2, -0.306_742],
    [-0.228_813_1, 1.231_730_2, -0.002_916_7],
    [-0.008_569_7, -0.153_286_7, 1.161_856_3],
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

/// Adobe RGB (1998, D65) linear -> CIE 1931 XYZ 3x3 matrix.
pub const ADOBE_RGB_TO_XYZ: [[f32; 3]; 3] = [
    [0.576_730_9, 0.185_554, 0.188_185_2],
    [0.297_376_9, 0.627_349_1, 0.075_274_1],
    [0.027_034_3, 0.070_687_2, 0.991_108_5],
];

/// ProPhoto RGB (ROMM RGB, Bradford-adapted D50 -> D65) linear -> CIE 1931 XYZ (D65).
pub const PROPHOTO_TO_XYZ: [[f32; 3]; 3] = [
    [0.755_603_3, 0.112_784_9, 0.082_081_8],
    [0.268_338, 0.715_126_8, 0.016_535_2],
    [0.003_910_1, -0.012_918_7, 1.097_838_7],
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
pub const ADOBE_RGB_PRIMARIES_XY: [[f32; 2]; 3] = [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06]];
pub const PROPHOTO_PRIMARIES_XY: [[f32; 2]; 3] =
    [[0.7347, 0.2653], [0.1596, 0.8404], [0.0366, 0.0001]];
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

/// Electro-optical transfer function (EOTF) used to linearize an SDR base image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TransferFunction {
    /// Piecewise sRGB / Display P3 transfer curve.
    Srgb,
    /// Adobe RGB (1998) pure gamma 563/256 (~2.1992).
    AdobeRgb22,
    /// ProPhoto RGB (ROMM RGB, ISO 22028-2) gamma 1.8 with linear toe.
    ProPhoto18,
}

impl TransferFunction {
    /// Gamma-encoded `[0, 1]` -> linear light `[0, 1]`.
    #[inline]
    pub fn to_linear(self, c: f32) -> f32 {
        let c = c.clamp(0.0, 1.0);
        match self {
            TransferFunction::Srgb => crate::gainmap::srgb_to_linear(c),
            TransferFunction::AdobeRgb22 => c.powf(563.0 / 256.0),
            TransferFunction::ProPhoto18 => {
                if c < 16.0 / 512.0 {
                    c / 16.0
                } else {
                    c.powf(1.8)
                }
            }
        }
    }

    /// Linear light `[0, 1]` -> gamma-encoded `[0, 1]`.
    #[inline]
    pub fn from_linear(self, l: f32) -> f32 {
        let l = l.clamp(0.0, 1.0);
        match self {
            TransferFunction::Srgb => crate::gainmap::linear_to_srgb(l),
            TransferFunction::AdobeRgb22 => l.powf(256.0 / 563.0),
            TransferFunction::ProPhoto18 => {
                if l < 1.0 / 512.0 {
                    16.0 * l
                } else {
                    l.powf(1.0 / 1.8)
                }
            }
        }
    }

    /// 256-entry LUT mapping 8-bit encoded samples (`0..=255`) to linear light.
    pub fn to_linear_lut(self) -> [f32; 256] {
        let mut lut = [0.0f32; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            *v = self.to_linear(i as f32 / 255.0);
        }
        lut
    }
}

/// RGB primaries of an image or HDR target space.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorPrimaries {
    Srgb,
    DisplayP3,
    Bt2020,
    AdobeRgb,
    ProPhotoRgb,
}

impl ColorPrimaries {
    /// Short technical label for badges and legends.
    pub fn short_label(self) -> &'static str {
        match self {
            ColorPrimaries::Srgb => "sRGB",
            ColorPrimaries::DisplayP3 => "P3",
            ColorPrimaries::Bt2020 => "BT.2020",
            ColorPrimaries::AdobeRgb => "Adobe RGB",
            ColorPrimaries::ProPhotoRgb => "ProPhoto",
        }
    }

    /// Canonical human-readable color space name for UI summaries.
    pub fn display_name(self) -> &'static str {
        match self {
            ColorPrimaries::Srgb => "sRGB",
            ColorPrimaries::DisplayP3 => "Display P3",
            ColorPrimaries::Bt2020 => "BT.2020",
            ColorPrimaries::AdobeRgb => "Adobe RGB",
            ColorPrimaries::ProPhotoRgb => "ProPhoto RGB",
        }
    }

    /// Infer primaries from a color space description string.
    pub fn from_description(desc: Option<&str>) -> Self {
        match desc {
            Some(s) if is_prophoto_rgb(s) => ColorPrimaries::ProPhotoRgb,
            Some(s) if is_adobe_rgb(s) => ColorPrimaries::AdobeRgb,
            Some(s) if is_bt2020(s) => ColorPrimaries::Bt2020,
            Some(s) if is_display_p3(s) => ColorPrimaries::DisplayP3,
            _ => ColorPrimaries::Srgb,
        }
    }

    /// Default SDR transfer curve associated with these primaries.
    #[inline]
    pub fn transfer(self) -> TransferFunction {
        match self {
            ColorPrimaries::AdobeRgb => TransferFunction::AdobeRgb22,
            ColorPrimaries::ProPhotoRgb => TransferFunction::ProPhoto18,
            ColorPrimaries::Srgb | ColorPrimaries::DisplayP3 | ColorPrimaries::Bt2020 => {
                TransferFunction::Srgb
            }
        }
    }

    /// Linear luminance weights for these primaries.
    #[inline]
    pub fn luma_weights(self) -> [f32; 3] {
        match self {
            ColorPrimaries::Srgb => SRGB_LUMA,
            ColorPrimaries::DisplayP3 => P3_LUMA,
            ColorPrimaries::Bt2020 => BT2020_LUMA,
            ColorPrimaries::AdobeRgb => ADOBE_RGB_LUMA,
            ColorPrimaries::ProPhotoRgb => PROPHOTO_LUMA,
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
            ColorPrimaries::AdobeRgb => mat3_mul(&ADOBE_RGB_TO_SRGB, rgb),
            ColorPrimaries::ProPhotoRgb => mat3_mul(&PROPHOTO_TO_SRGB, rgb),
        }
    }

    /// Convert linear RGB in these primaries to CIE 1931 XYZ (D65-adapted).
    #[inline]
    pub fn to_xyz(self, rgb: [f32; 3]) -> [f32; 3] {
        match self {
            ColorPrimaries::Srgb => mat3_mul(&SRGB_TO_XYZ, rgb),
            ColorPrimaries::DisplayP3 => mat3_mul(&P3_TO_XYZ, rgb),
            ColorPrimaries::Bt2020 => mat3_mul(&BT2020_TO_XYZ, rgb),
            ColorPrimaries::AdobeRgb => mat3_mul(&ADOBE_RGB_TO_XYZ, rgb),
            ColorPrimaries::ProPhotoRgb => mat3_mul(&PROPHOTO_TO_XYZ, rgb),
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

/// True if a color space label identifies Adobe RGB (1998) / opRGB / ClayRGB.
pub fn is_adobe_rgb(desc: &str) -> bool {
    let up = desc.to_ascii_uppercase();
    up.contains("ADOBE RGB")
        || up.contains("ADOBERGB")
        || up.contains("OPRGB")
        || up.contains("CLAYRGB")
}

/// True if a color space label identifies ProPhoto RGB / ROMM RGB.
pub fn is_prophoto_rgb(desc: &str) -> bool {
    let up = desc.to_ascii_uppercase();
    up.contains("PROPHOTO") || up.contains("ROMM")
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

    #[test]
    fn adobe_rgb_and_prophoto_matrices_preserve_d65_white_and_gamut() {
        for prim in [ColorPrimaries::AdobeRgb, ColorPrimaries::ProPhotoRgb] {
            // Neutral white [1, 1, 1] maps to sRGB [1, 1, 1] and D65 xy.
            let srgb_w = prim.to_srgb_linear([1.0, 1.0, 1.0]);
            for c in srgb_w {
                assert!((c - 1.0).abs() < 1e-4, "{prim:?} white -> sRGB {srgb_w:?}");
            }
            let xy_w = rgb_to_cie_xy([1.0, 1.0, 1.0], prim).unwrap();
            assert!((xy_w[0] - D65_WHITE_XY[0]).abs() < 0.001);
            assert!((xy_w[1] - D65_WHITE_XY[1]).abs() < 0.001);
            // Neutral gray is strictly inside sRGB (0 wide-gamut excess).
            assert_eq!(wide_gamut_excess([0.5, 0.5, 0.5], prim), 0.0);
            // Pure green lies far outside sRGB -> excess = 1.0.
            let g_ex = wide_gamut_excess([0.0, 1.0, 0.0], prim);
            assert!((g_ex - 1.0).abs() < 1e-4, "{prim:?} green excess: {g_ex}");
        }
        // Adobe RGB shares sRGB red & blue primaries -> 0 excess there.
        assert_eq!(
            wide_gamut_excess([1.0, 0.0, 0.0], ColorPrimaries::AdobeRgb),
            0.0
        );
        assert_eq!(
            wide_gamut_excess([0.0, 0.0, 1.0], ColorPrimaries::AdobeRgb),
            0.0
        );
        // ProPhoto RGB red exceeds sRGB -> excess = 1.0.
        let pp_r = wide_gamut_excess([1.0, 0.0, 0.0], ColorPrimaries::ProPhotoRgb);
        assert!((pp_r - 1.0).abs() < 1e-4, "ProPhoto red excess: {pp_r}");
    }

    #[test]
    fn transfer_functions_roundtrip_and_description_detection() {
        for tf in [
            TransferFunction::Srgb,
            TransferFunction::AdobeRgb22,
            TransferFunction::ProPhoto18,
        ] {
            for &v in &[0.0f32, 0.01, 0.03125, 0.18, 0.5, 1.0] {
                let lin = tf.to_linear(v);
                let back = tf.from_linear(lin);
                assert!(
                    (back - v).abs() < 1e-5,
                    "{tf:?} roundtrip {v} -> {lin} -> {back}"
                );
            }
        }
        assert_eq!(
            ColorPrimaries::from_description(Some("Adobe RGB (1998) (ICC)")),
            ColorPrimaries::AdobeRgb
        );
        assert_eq!(
            ColorPrimaries::from_description(Some("ProPhoto RGB (ICC)")),
            ColorPrimaries::ProPhotoRgb
        );
        assert_eq!(
            ColorPrimaries::from_description(Some("ROMM RGB ISO22028-2")),
            ColorPrimaries::ProPhotoRgb
        );
    }
}
