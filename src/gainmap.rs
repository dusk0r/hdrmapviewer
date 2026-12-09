//! ISO 21496-1 gain-map metadata and math.
//!
//! Decode (per ISO 21496-1 / libultrahdr `applyGain`):
//!   t          = sample^(1 / gamma)                 (sample in [0, 1])
//!   log2_gain  = lerp(gain_map_min, gain_map_max, t) (values are log2)
//!   hdr_linear = (sdr_linear + offset_sdr) * 2^log2_gain - offset_hdr
//!
//! `hdr_capacity_*` are log2 values relative to SDR white (203 cd/m^2).

use std::collections::BTreeMap;

/// Nominal SDR white in nits (same reference as libultrahdr).
pub const SDR_WHITE_NITS: f32 = 203.0;

/// How raw gain-map samples in `[0, 1]` map to a linear/log2 gain factor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum GainCurve {
    /// Standard ISO 21496-1 / Adobe `hdrgm`: exponential in log2.
    #[default]
    Iso21496,
    /// Legacy Apple HDR Gain Map (`urn:com:apple:photo:2020:aux:hdrgainmap`):
    /// `linear_gain = 1.0 + (headroom - 1.0) * bt709_to_linear(sample)`.
    AppleLinear {
        /// Linear HDR headroom ratio (>= 1.0), i.e. `2^stops`.
        headroom: f32,
    },
}

/// Per-channel ISO 21496-1 gain-map parameters (used for 3-channel RGB gain maps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ChannelParams {
    /// log2 of minimum gain for this channel.
    pub gain_map_min: f32,
    /// log2 of maximum gain for this channel.
    pub gain_map_max: f32,
    pub gamma: f32,
    pub offset_sdr: f32,
    pub offset_hdr: f32,
}

impl Default for ChannelParams {
    fn default() -> Self {
        Self {
            gain_map_min: 0.0,
            gain_map_max: 0.0,
            gamma: 1.0,
            offset_sdr: 0.0,
            offset_hdr: 0.0,
        }
    }
}

impl ChannelParams {
    /// log2 gain for a single-channel sample in `[0, 1]`.
    #[inline]
    pub fn log2_gain(&self, sample: f32) -> f32 {
        let s = sample.clamp(0.0, 1.0);
        let t = if self.gamma > 0.0 {
            s.powf(1.0 / self.gamma)
        } else {
            s
        };
        self.gain_map_min + (self.gain_map_max - self.gain_map_min) * t
    }

    /// Apply this channel's gain to a linear-light SDR value.
    #[inline]
    pub fn apply_linear(&self, sdr_linear: f32, log2_gain: f32) -> f32 {
        (sdr_linear + self.offset_sdr) * 2f32.powf(log2_gain) - self.offset_hdr
    }
}

#[derive(Clone, Debug)]
pub struct GainMapMetadata {
    pub version: String,
    /// log2 of minimum gain (channel 0 for multichannel maps).
    pub gain_map_min: f32,
    /// log2 of maximum gain (channel 0 for multichannel maps).
    pub gain_map_max: f32,
    pub gamma: f32,
    pub offset_sdr: f32,
    pub offset_hdr: f32,
    /// log2 headroom relative to SDR white.
    pub hdr_capacity_min: f32,
    pub hdr_capacity_max: f32,
    pub base_rendition_is_hdr: bool,
    pub weight: Option<f32>,
    /// True when the gain map has 3 independent RGB channels (multichannel),
    /// false for a 1-channel monochrome gain map.
    pub multichannel: bool,
    /// Independent per-channel parameters `[R, G, B]` when `multichannel == true`.
    pub channels: Option<[ChannelParams; 3]>,
    /// ISO 21496-1 `use_base_colour_space` flag (true = apply in base color space;
    /// false = apply in alternate/HDR color space).
    pub use_base_colour_space: bool,
    pub curve: GainCurve,
}

impl Default for GainMapMetadata {
    fn default() -> Self {
        Self {
            version: String::new(),
            gain_map_min: 0.0,
            gain_map_max: 0.0,
            gamma: 0.0,
            offset_sdr: 0.0,
            offset_hdr: 0.0,
            hdr_capacity_min: 0.0,
            hdr_capacity_max: 0.0,
            base_rendition_is_hdr: false,
            weight: None,
            multichannel: false,
            channels: None,
            use_base_colour_space: true,
            curve: GainCurve::Iso21496,
        }
    }
}

impl GainMapMetadata {
    /// Build from parsed `hdrgm:*` XMP attributes (keys without prefix).
    pub fn from_hdrgm(map: &BTreeMap<String, String>) -> Option<Self> {
        Self::from_hdrgm_with_channels(map, &BTreeMap::new())
    }

    /// Build from parsed `hdrgm:*` XMP attributes plus optional 3-channel `<rdf:Seq>` arrays.
    pub fn from_hdrgm_with_channels(
        map: &BTreeMap<String, String>,
        ch_map: &BTreeMap<String, [f32; 3]>,
    ) -> Option<Self> {
        if map.is_empty() && ch_map.is_empty() {
            return None;
        }
        let g = |k: &str| map.get(k).and_then(|v| v.parse::<f32>().ok());
        let min0 = g("GainMapMin").unwrap_or(0.0);
        let max0 = g("GainMapMax").unwrap_or(0.0);
        let gam0 = g("Gamma").unwrap_or(1.0);
        let osdr0 = g("OffsetSDR").unwrap_or(0.0);
        let ohdr0 = g("OffsetHDR").unwrap_or(0.0);

        let multichannel = !ch_map.is_empty();
        let channels = if multichannel {
            let arr = |k: &str, def: f32| ch_map.get(k).copied().unwrap_or([def; 3]);
            let mins = arr("GainMapMin", min0);
            let maxs = arr("GainMapMax", max0);
            let gams = arr("Gamma", gam0);
            let osdrs = arr("OffsetSDR", osdr0);
            let ohdrs = arr("OffsetHDR", ohdr0);
            Some(std::array::from_fn(|c| ChannelParams {
                gain_map_min: mins[c],
                gain_map_max: maxs[c],
                gamma: gams[c],
                offset_sdr: osdrs[c],
                offset_hdr: ohdrs[c],
            }))
        } else {
            None
        };

        Some(Self {
            version: map.get("Version").cloned().unwrap_or_default(),
            gain_map_min: min0,
            gain_map_max: max0,
            gamma: gam0,
            offset_sdr: osdr0,
            offset_hdr: ohdr0,
            hdr_capacity_min: g("HDRCapacityMin").unwrap_or(0.0),
            hdr_capacity_max: g("HDRCapacityMax").unwrap_or(0.0),
            base_rendition_is_hdr: map
                .get("BaseRenditionIsHDR")
                .map(|v| v.eq_ignore_ascii_case("true"))
                .unwrap_or(false),
            weight: g("Weight"),
            multichannel,
            channels,
            use_base_colour_space: true,
            curve: GainCurve::Iso21496,
        })
    }

    /// Build metadata for an Apple legacy HDR gain map (`headroom` is linear >= 1.0).
    pub fn from_apple_headroom(headroom: f32, version: String) -> Self {
        let headroom = headroom.max(1.0);
        let stops = headroom.log2();
        Self {
            version,
            gain_map_min: 0.0,
            gain_map_max: stops,
            gamma: 1.0,
            offset_sdr: 0.0,
            offset_hdr: 0.0,
            hdr_capacity_min: 0.0,
            hdr_capacity_max: stops,
            base_rendition_is_hdr: false,
            weight: None,
            multichannel: false,
            channels: None,
            use_base_colour_space: true,
            curve: GainCurve::AppleLinear { headroom },
        }
    }

    /// Per-channel parameters for `c` in `0..3` (falls back to scalar fields for 1-channel maps).
    #[inline]
    pub fn channel(&self, c: usize) -> ChannelParams {
        if let Some(chs) = &self.channels {
            chs[c.min(2)]
        } else {
            ChannelParams {
                gain_map_min: self.gain_map_min,
                gain_map_max: self.gain_map_max,
                gamma: self.gamma,
                offset_sdr: self.offset_sdr,
                offset_hdr: self.offset_hdr,
            }
        }
    }

    /// Global `(min, max)` log2 gain span across all channels.
    pub fn gain_range_all(&self) -> (f32, f32) {
        if let Some(chs) = &self.channels {
            let lo = chs
                .iter()
                .map(|c| c.gain_map_min)
                .fold(f32::INFINITY, f32::min);
            let hi = chs
                .iter()
                .map(|c| c.gain_map_max)
                .fold(f32::NEG_INFINITY, f32::max);
            (lo, hi)
        } else {
            (self.gain_map_min, self.gain_map_max)
        }
    }

    /// log2 of the gain for a gain-map sample in [0, 1] (single-channel / channel 0).
    pub fn log2_gain(&self, sample: f32) -> f32 {
        self.log2_gain_channel(0, sample)
    }

    /// log2 of the gain for channel `c` (`0=R, 1=G, 2=B`) and a sample in `[0, 1]`.
    pub fn log2_gain_channel(&self, c: usize, sample: f32) -> f32 {
        let s = sample.clamp(0.0, 1.0);
        match self.curve {
            GainCurve::Iso21496 => self.channel(c).log2_gain(s),
            GainCurve::AppleLinear { headroom } => {
                let gain_lin = bt709_to_linear(s);
                let factor = 1.0 + (headroom.max(1.0) - 1.0) * gain_lin;
                factor.max(1e-6).log2()
            }
        }
    }

    /// Normalized gain in [0, 1] (for coloring / alpha).
    pub fn normalized_gain(&self, sample: f32) -> f32 {
        self.normalized_gain_from_log2(self.log2_gain(sample))
    }

    /// Normalized gain in [0, 1] from an already computed log2 gain.
    pub fn normalized_gain_from_log2(&self, log2_gain: f32) -> f32 {
        let (lo, hi) = self.gain_range_all();
        let span = (hi - lo).max(1e-6);
        ((log2_gain - lo) / span).clamp(0.0, 1.0)
    }

    /// 256-entry LUT: byte sample -> log2 gain (channel 0 / mono).
    pub fn gain_lut(&self) -> [f32; 256] {
        let mut lut = [0.0f32; 256];
        for (i, v) in lut.iter_mut().enumerate() {
            *v = self.log2_gain(i as f32 / 255.0);
        }
        lut
    }

    /// Three 256-entry LUTs `[R, G, B]`: byte sample -> log2 gain per channel.
    pub fn gain_luts_rgb(&self) -> [[f32; 256]; 3] {
        std::array::from_fn(|c| {
            let mut lut = [0.0f32; 256];
            for (i, v) in lut.iter_mut().enumerate() {
                *v = self.log2_gain_channel(c, i as f32 / 255.0);
            }
            lut
        })
    }
}

/// Rec. 709 inverse OETF: encoded `[0, 1]` -> linear `[0, 1]`
/// (used to linearize Apple legacy HDR gain map samples).
pub fn bt709_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c < 0.081 {
        c / 4.5
    } else {
        ((c + 0.099) / 1.099).powf(1.0 / 0.45)
    }
}

/// sRGB EOTF: gamma-encoded [0,1] -> linear [0,1].
pub fn srgb_to_linear(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// sRGB OETF: linear [0,1] -> gamma-encoded [0,1].
pub fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// 256-entry LUT for srgb_to_linear on 8-bit input.
pub fn srgb_to_linear_lut() -> [f32; 256] {
    let mut lut = [0.0f32; 256];
    for (i, v) in lut.iter_mut().enumerate() {
        *v = srgb_to_linear(i as f32 / 255.0);
    }
    lut
}

/// Apply the gain to a linear-light SDR value (ISO 21496-1).
pub fn apply_gain_linear(sdr_linear: f32, log2_gain: f32, meta: &GainMapMetadata) -> f32 {
    (sdr_linear + meta.offset_sdr) * 2f32.powf(log2_gain) - meta.offset_hdr
}

/// Apply per-channel gains `[R, G, B]` to a linear-light RGB pixel (ISO 21496-1).
#[inline]
pub fn apply_gain_rgb(
    sdr_linear: [f32; 3],
    log2_gains: [f32; 3],
    meta: &GainMapMetadata,
) -> [f32; 3] {
    [
        meta.channel(0).apply_linear(sdr_linear[0], log2_gains[0]),
        meta.channel(1).apply_linear(sdr_linear[1], log2_gains[1]),
        meta.channel(2).apply_linear(sdr_linear[2], log2_gains[2]),
    ]
}

/// Convert a log2 luminance ratio (rel. to SDR white) to approximate nits.
pub fn nits(log2_lum_ratio: f32) -> f32 {
    SDR_WHITE_NITS * 2f32.powf(log2_lum_ratio)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(min: f32, max: f32, gamma: f32) -> GainMapMetadata {
        GainMapMetadata {
            gain_map_min: min,
            gain_map_max: max,
            gamma,
            ..Default::default()
        }
    }

    #[test]
    fn log2_gain_gamma1_is_linear_lerp() {
        let m = meta(0.0, 2.0, 1.0);
        assert!((m.log2_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((m.log2_gain(1.0) - 2.0).abs() < 1e-6);
        assert!((m.log2_gain(0.5) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn log2_gain_applies_gamma() {
        let m = meta(0.0, 4.0, 2.0);
        // ISO 21496-1 decode: t = sample^(1 / gamma) = 0.25^0.5 = 0.5 -> log2 gain = 2.0
        assert!((m.log2_gain(0.25) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn normalized_gain_range() {
        let m = meta(1.0, 3.0, 1.0);
        assert_eq!(m.normalized_gain(0.0), 0.0);
        assert_eq!(m.normalized_gain(1.0), 1.0);
    }

    #[test]
    fn srgb_roundtrip() {
        for v in [0.0f32, 0.01, 0.18, 0.5, 1.0] {
            let rt = linear_to_srgb(srgb_to_linear(v));
            assert!((rt - v).abs() < 1e-4, "roundtrip failed for {v}: {rt}");
        }
    }

    #[test]
    fn apply_gain_without_offsets_is_multiplication() {
        let m = meta(0.0, 2.0, 1.0);
        let out = apply_gain_linear(0.5, 1.0, &m); // 2^1 = 2x
        assert!((out - 1.0).abs() < 1e-6);
    }

    #[test]
    fn apply_gain_with_offsets_follows_iso21496() {
        let mut m = meta(0.0, 2.0, 1.0);
        m.offset_sdr = 1.0 / 64.0;
        m.offset_hdr = 1.0 / 64.0;
        // Zero gain preserves SDR black and SDR white
        assert!((apply_gain_linear(0.0, 0.0, &m) - 0.0).abs() < 1e-6);
        assert!((apply_gain_linear(1.0, 0.0, &m) - 1.0).abs() < 1e-6);
        // Positive gain on black stays positive: (0 + 1/64) * 4 - 1/64 = 3/64
        assert!((apply_gain_linear(0.0, 2.0, &m) - 3.0 / 64.0).abs() < 1e-6);
    }

    #[test]
    fn from_hdrgm_parses() {
        let mut map = BTreeMap::new();
        map.insert("Version".to_string(), "1.0".to_string());
        map.insert("GainMapMax".to_string(), "2.3".to_string());
        map.insert("Gamma".to_string(), "1.0".to_string());
        map.insert("BaseRenditionIsHDR".to_string(), "False".to_string());
        let m = GainMapMetadata::from_hdrgm(&map).unwrap();
        assert_eq!(m.version, "1.0");
        assert!((m.gain_map_max - 2.3).abs() < 1e-6);
        assert!(!m.base_rendition_is_hdr);
        assert!(GainMapMetadata::from_hdrgm(&BTreeMap::new()).is_none());
    }

    #[test]
    fn apple_linear_curve_endpoints_and_midpoint() {
        let m = GainMapMetadata::from_apple_headroom(8.0, "65536".into());
        assert!((m.gain_map_min - 0.0).abs() < 1e-6);
        assert!((m.gain_map_max - 3.0).abs() < 1e-5);
        assert!((m.log2_gain(0.0) - 0.0).abs() < 1e-6);
        assert!((m.log2_gain(1.0) - 3.0).abs() < 1e-5);
        // At sample=0.5, bt709_to_linear(0.5) ≈ 0.2596, factor ≈ 1 + 7*0.2596 ≈ 2.817
        let mid_factor = 2f32.powf(m.log2_gain(0.5));
        assert!((mid_factor - (1.0 + 7.0 * bt709_to_linear(0.5))).abs() < 1e-4);
    }
}
