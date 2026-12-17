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

    /// ISO 21496-1 display-adaptation weight factor (Android Ultra HDR spec).
    ///
    /// `display_boost_log2` is log2 of the ratio between the target display's
    /// HDR white and SDR white (e.g. 0.0 = SDR display, `hdr_capacity_max` =
    /// full content boost). Returns the weight in `[0, 1]` that scales
    /// `log_boost` before applying `exp2`.
    pub fn weight_factor(&self, display_boost_log2: f32) -> f32 {
        let cap_min = self.hdr_capacity_min;
        let cap_max = self.hdr_capacity_max;
        let clamped = if cap_max <= cap_min + 1e-6 {
            if display_boost_log2 >= cap_max {
                1.0
            } else {
                0.0
            }
        } else {
            ((display_boost_log2 - cap_min) / (cap_max - cap_min)).clamp(0.0, 1.0)
        };
        if self.base_rendition_is_hdr {
            1.0 - clamped
        } else {
            clamped
        }
    }

    /// Default display boost (log2) for full-content HDR rendering:
    /// `hdr_capacity_max`, falling back to `gain_map_max` when unset.
    pub fn default_display_boost(&self) -> f32 {
        if self.hdr_capacity_max > 0.0 {
            self.hdr_capacity_max
        } else {
            self.gain_map_max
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

/// Result of evaluating a pixel's SDR base color + gain map into linear HDR light.
#[derive(Clone, Copy, Debug)]
pub struct HdrPixel {
    /// Linear sRGB `[R, G, B]` (non-negative, for display / tonemapping).
    pub hdr_srgb: [f32; 3],
    /// Linear RGB in the image's effective HDR primaries (`hdr_primaries`),
    /// used for wide-gamut excess and CIE 1931 xy chromaticity.
    pub hdr_primaries_rgb: [f32; 3],
    /// Linear HDR luminance (`>= 1e-9`).
    pub hdr_lin_lum: f32,
    /// Effective scalar log2 gain (for 3-channel: luma-weighted average).
    pub eff_log2_gain: f32,
    /// Raw 8-bit gain-map sample (`0..=255`), if a gain map is present.
    pub gain_sample: Option<u8>,
    /// Raw 8-bit `[R, G, B]` gain-map samples for 3-channel maps.
    pub gain_sample_rgb: Option<[u8; 3]>,
    /// Per-channel `[R, G, B]` log2 gains for 3-channel maps.
    pub log2_gain_rgb: Option<[f32; 3]>,
}

/// Core per-pixel HDR evaluation shared by both the LUT-accelerated batch
/// [`HdrEvaluator`] and the zero-setup [`eval_single_pixel`] hover helper.
///
/// `weight_factor` is the ISO 21496-1 display-adaptation weight in `[0, 1]`
/// (1.0 = full content boost). When `meta.base_rendition_is_hdr` is true the
/// base image is already the HDR rendition and no gain boost is applied.
#[inline]
#[allow(clippy::too_many_arguments)]
fn eval_hdr_core(
    sdr_lin: [f32; 3],
    base_primaries: crate::colorspace::ColorPrimaries,
    gain_cs: crate::colorspace::GainColorSpace,
    meta: &GainMapMetadata,
    gain_sample: Option<u8>,
    gain_sample_rgb: Option<[u8; 3]>,
    log2_gain_mono: f32,
    log2_gain_rgb: Option<[f32; 3]>,
    weight_factor: f32,
) -> HdrPixel {
    use crate::colorspace::{mat3_mul, GainColorSpace, P3_LUMA, P3_TO_SRGB, SRGB_TO_P3};
    let base_luma = base_primaries.luma_weights();

    // When the base rendition is already HDR, the base image is the HDR result
    // (gain map encodes the inverse HDR→SDR direction, not applied here).
    if meta.base_rendition_is_hdr {
        let hdr_lum =
            (base_luma[0] * sdr_lin[0] + base_luma[1] * sdr_lin[1] + base_luma[2] * sdr_lin[2])
                .max(1e-9);
        let hdr_srgb = base_primaries.to_srgb_linear(sdr_lin).map(|v| v.max(0.0));
        let eff_lg = match log2_gain_rgb {
            Some(lg) => base_luma[0] * lg[0] + base_luma[1] * lg[1] + base_luma[2] * lg[2],
            None => log2_gain_mono,
        };
        return HdrPixel {
            hdr_srgb,
            hdr_primaries_rgb: sdr_lin.map(|v| v.max(0.0)),
            hdr_lin_lum: hdr_lum,
            eff_log2_gain: eff_lg,
            gain_sample,
            gain_sample_rgb,
            log2_gain_rgb,
        };
    }

    // Apply display-adaptation weight to the log2 gains.
    let w = weight_factor.clamp(0.0, 1.0);
    let lg_rgb = log2_gain_rgb.map(|lg| [lg[0] * w, lg[1] * w, lg[2] * w]);
    let lg_mono = log2_gain_mono * w;

    if let Some(lg) = lg_rgb {
        let eff_lg = base_luma[0] * lg[0] + base_luma[1] * lg[1] + base_luma[2] * lg[2];
        match gain_cs {
            GainColorSpace::AlternateDisplayP3 => {
                let base_p3 = mat3_mul(&SRGB_TO_P3, sdr_lin).map(|v| v.max(0.0));
                let hdr_p3 = apply_gain_rgb(base_p3, lg, meta).map(|v| v.max(0.0));
                let hdr_lum =
                    (P3_LUMA[0] * hdr_p3[0] + P3_LUMA[1] * hdr_p3[1] + P3_LUMA[2] * hdr_p3[2])
                        .max(1e-9);
                let hdr_srgb = mat3_mul(&P3_TO_SRGB, hdr_p3).map(|v| v.max(0.0));
                HdrPixel {
                    hdr_srgb,
                    hdr_primaries_rgb: hdr_p3,
                    hdr_lin_lum: hdr_lum,
                    eff_log2_gain: eff_lg,
                    gain_sample,
                    gain_sample_rgb,
                    log2_gain_rgb: Some(lg),
                }
            }
            GainColorSpace::Base => {
                let hdr_rgb = apply_gain_rgb(sdr_lin, lg, meta).map(|v| v.max(0.0));
                let hdr_lum = (base_luma[0] * hdr_rgb[0]
                    + base_luma[1] * hdr_rgb[1]
                    + base_luma[2] * hdr_rgb[2])
                    .max(1e-9);
                let hdr_srgb = base_primaries.to_srgb_linear(hdr_rgb).map(|v| v.max(0.0));
                HdrPixel {
                    hdr_srgb,
                    hdr_primaries_rgb: hdr_rgb,
                    hdr_lin_lum: hdr_lum,
                    eff_log2_gain: eff_lg,
                    gain_sample,
                    gain_sample_rgb,
                    log2_gain_rgb: Some(lg),
                }
            }
        }
    } else {
        let sdr_lin_lum =
            base_luma[0] * sdr_lin[0] + base_luma[1] * sdr_lin[1] + base_luma[2] * sdr_lin[2];
        let hdr_lum = apply_gain_linear(sdr_lin_lum, lg_mono, meta).max(1e-9);
        let hdr_rgb = sdr_lin.map(|c| apply_gain_linear(c, lg_mono, meta).max(0.0));
        let hdr_srgb = base_primaries.to_srgb_linear(hdr_rgb).map(|v| v.max(0.0));
        HdrPixel {
            hdr_srgb,
            hdr_primaries_rgb: hdr_rgb,
            hdr_lin_lum: hdr_lum,
            eff_log2_gain: lg_mono,
            gain_sample,
            gain_sample_rgb: None,
            log2_gain_rgb: None,
        }
    }
}

/// Precomputed LUT evaluator for full-image passes (`analyze` and `render`).
pub struct HdrEvaluator<'a> {
    meta: GainMapMetadata,
    gm: Option<&'a crate::model::GainMap>,
    base_primaries: crate::colorspace::ColorPrimaries,
    gain_cs: crate::colorspace::GainColorSpace,
    lin_lut: [f32; 256],
    gain_lut: [f32; 256],
    gain_luts_rgb: [[f32; 256]; 3],
    /// ISO 21496-1 display-adaptation weight (1.0 = full content boost).
    weight_factor: f32,
}

impl<'a> HdrEvaluator<'a> {
    pub fn new(img: &'a crate::model::LoadedImage) -> Self {
        // Default display boost = full content boost (hdr_capacity_max, or
        // gain_map_max when capacities are unset) so weight_factor = 1.0.
        let display_boost = img
            .metadata
            .as_ref()
            .map(GainMapMetadata::default_display_boost)
            .unwrap_or(0.0);
        Self::with_display_boost(img, display_boost)
    }

    /// Create an evaluator with a specific display boost (log2 of display HDR/SDR
    /// white ratio). `hdr_capacity_max` (the default) renders at full content boost.
    pub fn with_display_boost(img: &'a crate::model::LoadedImage, display_boost_log2: f32) -> Self {
        let meta = img.metadata.clone().unwrap_or_default();
        let base_primaries = img.base_primaries();
        let gain_lut = meta.gain_lut();
        let gain_luts_rgb = meta.gain_luts_rgb();
        let weight_factor = meta.weight_factor(display_boost_log2);
        Self {
            meta,
            gm: img.gain_map.as_ref(),
            base_primaries,
            gain_cs: img.gain_color_space(),
            lin_lut: base_primaries.transfer().to_linear_lut(),
            gain_lut,
            gain_luts_rgb,
            weight_factor,
        }
    }

    pub fn meta(&self) -> &GainMapMetadata {
        &self.meta
    }

    pub fn lin_lut(&self) -> &[f32; 256] {
        &self.lin_lut
    }

    /// The display-adaptation weight factor in use.
    pub fn weight_factor(&self) -> f32 {
        self.weight_factor
    }

    /// Evaluate pixel index `i` with 8-bit base color `[r, g, b]` using LUTs.
    #[inline]
    pub fn eval_pixel(&self, i: usize, rgb: [u8; 3]) -> HdrPixel {
        let sdr_lin = [
            self.lin_lut[rgb[0] as usize],
            self.lin_lut[rgb[1] as usize],
            self.lin_lut[rgb[2] as usize],
        ];
        match self.gm {
            Some(gm) => {
                let s = ((gm.samples[i].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                if let Some(rgb_gm) = &gm.rgb_samples {
                    let sr = ((rgb_gm[i][0].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                    let sg = ((rgb_gm[i][1].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                    let sb = ((rgb_gm[i][2].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                    let lg = [
                        self.gain_luts_rgb[0][sr],
                        self.gain_luts_rgb[1][sg],
                        self.gain_luts_rgb[2][sb],
                    ];
                    eval_hdr_core(
                        sdr_lin,
                        self.base_primaries,
                        self.gain_cs,
                        &self.meta,
                        Some(s as u8),
                        Some([sr as u8, sg as u8, sb as u8]),
                        0.0,
                        Some(lg),
                        self.weight_factor,
                    )
                } else {
                    eval_hdr_core(
                        sdr_lin,
                        self.base_primaries,
                        self.gain_cs,
                        &self.meta,
                        Some(s as u8),
                        None,
                        self.gain_lut[s],
                        None,
                        self.weight_factor,
                    )
                }
            }
            None => eval_hdr_core(
                sdr_lin,
                self.base_primaries,
                self.gain_cs,
                &self.meta,
                None,
                None,
                0.0,
                None,
                self.weight_factor,
            ),
        }
    }
}

/// Evaluate a single pixel directly without building 256-entry LUTs (for hover readout).
pub fn eval_single_pixel(img: &crate::model::LoadedImage, i: usize, rgb: [u8; 3]) -> HdrPixel {
    let default_meta = GainMapMetadata::default();
    let meta = img.metadata.as_ref().unwrap_or(&default_meta);
    let base_primaries = img.base_primaries();
    let tf = base_primaries.transfer();
    let sdr_lin = [
        tf.to_linear(rgb[0] as f32 / 255.0),
        tf.to_linear(rgb[1] as f32 / 255.0),
        tf.to_linear(rgb[2] as f32 / 255.0),
    ];
    let gain_cs = img.gain_color_space();
    match (&img.gain_map, &img.metadata) {
        (Some(g), Some(m)) => {
            let s8 = (g.samples[i].clamp(0.0, 1.0) * 255.0).round() as u8;
            if let Some(rgb_gm) = &g.rgb_samples {
                let s_rgb = [
                    (rgb_gm[i][0].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (rgb_gm[i][1].clamp(0.0, 1.0) * 255.0).round() as u8,
                    (rgb_gm[i][2].clamp(0.0, 1.0) * 255.0).round() as u8,
                ];
                let lg = [
                    m.log2_gain_channel(0, s_rgb[0] as f32 / 255.0),
                    m.log2_gain_channel(1, s_rgb[1] as f32 / 255.0),
                    m.log2_gain_channel(2, s_rgb[2] as f32 / 255.0),
                ];
                eval_hdr_core(
                    sdr_lin,
                    base_primaries,
                    gain_cs,
                    m,
                    Some(s8),
                    Some(s_rgb),
                    0.0,
                    Some(lg),
                    m.weight_factor(m.default_display_boost()),
                )
            } else {
                let lg = m.log2_gain(s8 as f32 / 255.0);
                eval_hdr_core(
                    sdr_lin,
                    base_primaries,
                    gain_cs,
                    m,
                    Some(s8),
                    None,
                    lg,
                    None,
                    m.weight_factor(m.default_display_boost()),
                )
            }
        }
        (Some(g), None) => {
            let s8 = (g.samples[i].clamp(0.0, 1.0) * 255.0).round() as u8;
            eval_hdr_core(
                sdr_lin,
                base_primaries,
                gain_cs,
                meta,
                Some(s8),
                None,
                0.0,
                None,
                1.0,
            )
        }
        (None, _) => eval_hdr_core(
            sdr_lin,
            base_primaries,
            gain_cs,
            meta,
            None,
            None,
            0.0,
            None,
            1.0,
        ),
    }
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

    #[test]
    fn weight_factor_full_boost_is_one() {
        let mut m = meta(0.0, 2.3, 1.0);
        m.hdr_capacity_min = 0.0;
        m.hdr_capacity_max = 2.3;
        assert!((m.weight_factor(2.3) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn weight_factor_sdr_display_is_zero() {
        let mut m = meta(0.0, 2.3, 1.0);
        m.hdr_capacity_min = 0.0;
        m.hdr_capacity_max = 2.3;
        assert!((m.weight_factor(0.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn weight_factor_midpoint() {
        let mut m = meta(0.0, 2.0, 1.0);
        m.hdr_capacity_min = 0.0;
        m.hdr_capacity_max = 2.0;
        // display_boost = 1.0 (halfway) -> weight = 0.5
        assert!((m.weight_factor(1.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn weight_factor_clamped() {
        let mut m = meta(0.0, 2.0, 1.0);
        m.hdr_capacity_min = 0.0;
        m.hdr_capacity_max = 2.0;
        assert!((m.weight_factor(5.0) - 1.0).abs() < 1e-6);
        assert!((m.weight_factor(-1.0) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn weight_factor_inverted_when_base_is_hdr() {
        let mut m = meta(0.0, 2.0, 1.0);
        m.hdr_capacity_min = 0.0;
        m.hdr_capacity_max = 2.0;
        m.base_rendition_is_hdr = true;
        // When base is HDR: weight = 1 - clamp(unclamped)
        assert!((m.weight_factor(2.0) - 0.0).abs() < 1e-6);
        assert!((m.weight_factor(0.0) - 1.0).abs() < 1e-6);
        assert!((m.weight_factor(1.0) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn base_rendition_is_hdr_skips_gain_boost() {
        // When base_rendition_is_hdr, the base image is already HDR —
        // eval_hdr_core should return the base values without applying gain.
        let mut m = meta(0.0, 4.0, 1.0);
        m.base_rendition_is_hdr = true;
        let base_lin = [0.5f32, 0.3, 0.1];
        let hp = eval_hdr_core(
            base_lin,
            crate::colorspace::ColorPrimaries::Srgb,
            crate::colorspace::GainColorSpace::Base,
            &m,
            Some(255),
            None,
            4.0, // log2_gain_mono = 4.0 (would be 16x boost if applied)
            None,
            1.0,
        );
        // HDR should equal base (no boost applied)
        assert!((hp.hdr_primaries_rgb[0] - 0.5).abs() < 1e-6);
        assert!((hp.hdr_primaries_rgb[1] - 0.3).abs() < 1e-6);
        assert!((hp.hdr_primaries_rgb[2] - 0.1).abs() < 1e-6);
    }

    #[test]
    fn weight_factor_handles_zero_span_capacity() {
        let mut m = meta(0.0, 2.0, 1.0);
        m.hdr_capacity_min = 0.0;
        m.hdr_capacity_max = 0.0;
        assert!((m.weight_factor(m.default_display_boost()) - 1.0).abs() < 1e-6);
        assert!((m.weight_factor(0.0) - 1.0).abs() < 1e-6);

        m.hdr_capacity_min = 1.0;
        m.hdr_capacity_max = 1.0;
        assert!((m.weight_factor(1.0) - 1.0).abs() < 1e-6);
        assert!((m.weight_factor(0.5) - 0.0).abs() < 1e-6);
    }

    #[test]
    fn base_rendition_is_hdr_rgb_preserves_luma_eff_log2_gain() {
        let mut m = meta(-2.0, 0.0, 1.0);
        m.base_rendition_is_hdr = true;
        let lg = [-1.0f32, -2.0, -0.5];
        let hp = eval_hdr_core(
            [0.5, 0.3, 0.1],
            crate::colorspace::ColorPrimaries::Srgb,
            crate::colorspace::GainColorSpace::Base,
            &m,
            Some(128),
            Some([128, 64, 192]),
            0.0,
            Some(lg),
            1.0,
        );
        let luma = crate::colorspace::ColorPrimaries::Srgb.luma_weights();
        let expected = luma[0] * lg[0] + luma[1] * lg[1] + luma[2] * lg[2];
        assert!((hp.eff_log2_gain - expected).abs() < 1e-6);
    }
}
