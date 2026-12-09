//! Analysis of a loaded image: SDR and HDR luminance histograms and the
//! maximum brightness occurring in the image (format-independent).

use crate::colorspace::{
    mat3_mul, rgb_to_cie_xy, wide_gamut_excess, ColorPrimaries, GainColorSpace, P3_LUMA, SRGB_LUMA,
    SRGB_TO_P3,
};
use crate::gainmap::{
    apply_gain_linear, apply_gain_rgb, nits, srgb_to_linear, srgb_to_linear_lut, GainMapMetadata,
};
use crate::model::LoadedImage;

pub use crate::gainmap::SDR_WHITE_NITS;

pub const HIST_BINS: usize = 256;
/// Resolution (`CIE_GRID_SIZE x CIE_GRID_SIZE`) of the 2D CIE 1931 xy density grid.
pub const CIE_GRID_SIZE: usize = 64;
/// Upper bounds of the CIE 1931 xy grid axes (`x in [0, CIE_X_MAX]`, `y in [0, CIE_Y_MAX]`).
pub const CIE_X_MAX: f32 = 0.8;
pub const CIE_Y_MAX: f32 = 0.9;
/// Matches the render threshold for pixels strictly above SDR white.
const HDR_EPS_LOG2: f32 = 1e-4;

pub struct Analysis {
    /// Histogram of the 8-bit sRGB luminance of the base image.
    pub sdr_hist: [u32; HIST_BINS],
    /// Histogram of log2 HDR luminance (relative to SDR white) after applying
    /// the gain map. Axis range: [`hdr_axis_min`, `hdr_axis_max`] – always from
    /// (near) black up to the brightest HDR color in the image.
    pub hdr_hist: [u32; HIST_BINS],
    /// Histogram of the 8-bit gain-map samples (0..=255), all zeros if no gain map.
    pub gain_hist: [u32; HIST_BINS],
    pub hdr_axis_min: f32,
    pub hdr_axis_max: f32,
    /// Minimum log2 gain occurring in the image.
    pub min_log2_gain: f32,
    /// Maximum log2 gain occurring in the image.
    pub max_log2_gain: f32,
    /// Min/max raw 8-bit sample values seen in the gain map (0..=255).
    pub gain_sample_min: u8,
    pub gain_sample_max: u8,
    /// Maximum log2 HDR luminance ratio occurring in the image.
    pub max_hdr_log2_lum: f32,
    /// Number of pixels whose HDR luminance strictly exceeds SDR white
    /// (log2 > 0) after applying the gain map.
    pub hdr_pixel_count: usize,
    /// Number of pixels whose HDR color lies outside the sRGB gamut triangle
    /// (e.g. Display P3 or BT.2020 wide gamut).
    pub wide_gamut_pixel_count: usize,
    /// Number of pixels that are simultaneously HDR (> SDR white) and wide gamut.
    pub hdr_and_wide_gamut_count: usize,
    /// Effective RGB primaries of the HDR rendition.
    pub gamut_primaries: ColorPrimaries,
    /// 2D density grid (`CIE_GRID_SIZE * CIE_GRID_SIZE`) of HDR pixel
    /// chromaticities in CIE 1931 `(x, y)` over `[0, CIE_X_MAX] x [0, CIE_Y_MAX]`.
    pub cie_grid: Vec<u32>,
    /// 99th and 99.9th percentile log2 HDR luminance ratio.
    pub p99_hdr_log2_lum: f32,
    pub p999_hdr_log2_lum: f32,
    /// Sum of log2 gain over all pixels (divide by pixel_count for the mean).
    pub mean_log2_gain_sum: f64,
    pub pixel_count: usize,
}

impl Analysis {
    pub fn mean_log2_gain(&self) -> f64 {
        self.mean_log2_gain_sum / self.pixel_count.max(1) as f64
    }
    /// Maximum brightness occurring in the image, in approx. cd/m^2.
    pub fn max_nits(&self) -> f32 {
        nits(self.max_hdr_log2_lum)
    }
    /// 99th percentile brightness in approx. cd/m^2.
    pub fn p99_nits(&self) -> f32 {
        nits(self.p99_hdr_log2_lum)
    }
    /// 99.9th percentile brightness in approx. cd/m^2.
    pub fn p999_nits(&self) -> f32 {
        nits(self.p999_hdr_log2_lum)
    }
    /// Percentage of pixels strictly brighter than SDR white (0..=100).
    pub fn hdr_pixel_percent(&self) -> f64 {
        if self.pixel_count == 0 {
            0.0
        } else {
            self.hdr_pixel_count as f64 / self.pixel_count as f64 * 100.0
        }
    }
    /// Percentage of pixels outside the sRGB gamut triangle (0..=100).
    pub fn wide_gamut_pixel_percent(&self) -> f64 {
        if self.pixel_count == 0 {
            0.0
        } else {
            self.wide_gamut_pixel_count as f64 / self.pixel_count as f64 * 100.0
        }
    }
}

pub fn analyze(img: &LoadedImage) -> Analysis {
    let (w, h) = img.base.dimensions();
    let n = (w * h) as usize;
    let meta = img.metadata.clone().unwrap_or_default();
    let gain_lut = meta.gain_lut();
    let gain_luts_rgb = meta.gain_luts_rgb();
    let gain_cs = img.gain_color_space();
    let hdr_primaries = img.hdr_primaries();
    let has_offsets = meta.offset_sdr.abs() > 1e-6 || meta.offset_hdr.abs() > 1e-6;
    let lin_lut = srgb_to_linear_lut();

    // Axis starts at (near) black: log2 linear luminance of the darkest
    // non-zero sRGB value (pure black is clamped into bin 0).
    let lo = lin_lut[1].log2().min(0.0);

    let mut a = Analysis {
        sdr_hist: [0; HIST_BINS],
        hdr_hist: [0; HIST_BINS],
        gain_hist: [0; HIST_BINS],
        hdr_axis_min: lo,
        hdr_axis_max: 0.0,
        min_log2_gain: if n == 0 { 0.0 } else { f32::MAX },
        max_log2_gain: if n == 0 { 0.0 } else { f32::MIN },
        gain_sample_min: if img.gain_map.is_some() && n > 0 {
            255
        } else {
            0
        },
        gain_sample_max: 0,
        max_hdr_log2_lum: if n == 0 { 0.0 } else { f32::MIN },
        p99_hdr_log2_lum: 0.0,
        p999_hdr_log2_lum: 0.0,
        hdr_pixel_count: 0,
        wide_gamut_pixel_count: 0,
        hdr_and_wide_gamut_count: 0,
        gamut_primaries: hdr_primaries,
        cie_grid: vec![0u32; CIE_GRID_SIZE * CIE_GRID_SIZE],
        mean_log2_gain_sum: 0.0,
        pixel_count: n,
    };
    if n == 0 {
        return a;
    }

    let gm = img.gain_map.as_ref();
    let px = img.base.as_raw();
    let mut log2_lums: Vec<f32> = Vec::with_capacity(n);
    for i in 0..n {
        let r = px[i * 3];
        let g = px[i * 3 + 1];
        let b = px[i * 3 + 2];
        // sRGB luminance (gamma domain, 8 bit) for the SDR histogram
        let luma8 = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32).round() as usize;
        a.sdr_hist[luma8.min(255)] += 1;

        let sdr_lin = [
            lin_lut[r as usize],
            lin_lut[g as usize],
            lin_lut[b as usize],
        ];
        let (log2_gain, hdr_lin_lum, hdr_rgb_gamut) = match gm {
            Some(gm_ref) => {
                let s = ((gm_ref.samples[i].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                a.gain_hist[s] += 1;
                let s8 = s as u8;
                a.gain_sample_min = a.gain_sample_min.min(s8);
                a.gain_sample_max = a.gain_sample_max.max(s8);

                if let Some(rgb_gm) = &gm_ref.rgb_samples {
                    let sr = ((rgb_gm[i][0].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                    let sg = ((rgb_gm[i][1].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                    let sb = ((rgb_gm[i][2].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
                    let lg = [
                        gain_luts_rgb[0][sr],
                        gain_luts_rgb[1][sg],
                        gain_luts_rgb[2][sb],
                    ];
                    let (hdr_rgb, hdr_lum) = match gain_cs {
                        GainColorSpace::AlternateDisplayP3 => {
                            let base_p3 = mat3_mul(&SRGB_TO_P3, sdr_lin).map(|v| v.max(0.0));
                            let hdr_p3 = apply_gain_rgb(base_p3, lg, &meta).map(|v| v.max(0.0));
                            let lum = (P3_LUMA[0] * hdr_p3[0]
                                + P3_LUMA[1] * hdr_p3[1]
                                + P3_LUMA[2] * hdr_p3[2])
                                .max(1e-9);
                            (hdr_p3, lum)
                        }
                        GainColorSpace::Base => {
                            let hdr_rgb = apply_gain_rgb(sdr_lin, lg, &meta).map(|v| v.max(0.0));
                            let lum = (SRGB_LUMA[0] * hdr_rgb[0]
                                + SRGB_LUMA[1] * hdr_rgb[1]
                                + SRGB_LUMA[2] * hdr_rgb[2])
                                .max(1e-9);
                            (hdr_rgb, lum)
                        }
                    };
                    let eff_lg = SRGB_LUMA[0] * lg[0] + SRGB_LUMA[1] * lg[1] + SRGB_LUMA[2] * lg[2];
                    (eff_lg, hdr_lum, hdr_rgb)
                } else {
                    let lg = gain_lut[s];
                    let sdr_lin_lum = SRGB_LUMA[0] * sdr_lin[0]
                        + SRGB_LUMA[1] * sdr_lin[1]
                        + SRGB_LUMA[2] * sdr_lin[2];
                    let hdr_lum = apply_gain_linear(sdr_lin_lum, lg, &meta).max(1e-9);
                    let hdr_rgb = if has_offsets {
                        sdr_lin.map(|c| apply_gain_linear(c, lg, &meta).max(0.0))
                    } else {
                        sdr_lin
                    };
                    (lg, hdr_lum, hdr_rgb)
                }
            }
            None => {
                let sdr_lin_lum = SRGB_LUMA[0] * sdr_lin[0]
                    + SRGB_LUMA[1] * sdr_lin[1]
                    + SRGB_LUMA[2] * sdr_lin[2];
                let hdr_lum = apply_gain_linear(sdr_lin_lum, 0.0, &meta).max(1e-9);
                (0.0, hdr_lum, sdr_lin)
            }
        };
        a.min_log2_gain = a.min_log2_gain.min(log2_gain);
        a.max_log2_gain = a.max_log2_gain.max(log2_gain);
        a.mean_log2_gain_sum += log2_gain as f64;

        let log2_lum = hdr_lin_lum.log2();
        let is_hdr = log2_lum > HDR_EPS_LOG2;
        if is_hdr {
            a.hdr_pixel_count += 1;
        }
        let is_wg = wide_gamut_excess(hdr_rgb_gamut, hdr_primaries) > 0.0;
        if is_wg {
            a.wide_gamut_pixel_count += 1;
            if is_hdr {
                a.hdr_and_wide_gamut_count += 1;
            }
        }
        if let Some([cx, cy]) = rgb_to_cie_xy(hdr_rgb_gamut, hdr_primaries) {
            let gx = ((cx / CIE_X_MAX) * (CIE_GRID_SIZE - 1) as f32).round() as isize;
            let gy = ((cy / CIE_Y_MAX) * (CIE_GRID_SIZE - 1) as f32).round() as isize;
            if (0..CIE_GRID_SIZE as isize).contains(&gx)
                && (0..CIE_GRID_SIZE as isize).contains(&gy)
            {
                a.cie_grid[gy as usize * CIE_GRID_SIZE + gx as usize] += 1;
            }
        }
        a.max_hdr_log2_lum = a.max_hdr_log2_lum.max(log2_lum);
        log2_lums.push(log2_lum);
    }
    // Axis ends at the brightest HDR color actually present in the image
    // (at least 0.0 = SDR white so the SDR strip spans the full axis for pure SDR).
    let hi = a.max_hdr_log2_lum.max(0.0);
    a.hdr_axis_max = hi;
    let span = (hi - lo).max(1e-6);
    for &log2_lum in &log2_lums {
        let bin = (((log2_lum - lo) / span) * (HIST_BINS - 1) as f32)
            .clamp(0.0, (HIST_BINS - 1) as f32)
            .round() as usize;
        a.hdr_hist[bin] += 1;
    }

    // Exact P99 and P99.9 percentiles in O(n) average time via quickselect.
    let idx999 = ((n - 1) as f64 * 0.999).round() as usize;
    let (_, p999, _) = log2_lums.select_nth_unstable_by(idx999, f32::total_cmp);
    a.p999_hdr_log2_lum = *p999;
    let idx99 = ((n - 1) as f64 * 0.99).round() as usize;
    let (_, p99, _) = log2_lums[..=idx999].select_nth_unstable_by(idx99, f32::total_cmp);
    a.p99_hdr_log2_lum = *p99;

    a
}

/// Helper for metadata-only capacity display.
pub fn capacity_nits(meta: &GainMapMetadata) -> (f32, f32) {
    (nits(meta.hdr_capacity_min), nits(meta.hdr_capacity_max))
}

/// Per-pixel values for the mouse-hover readout.
pub struct PixelInfo {
    pub x: u32,
    pub y: u32,
    pub sdr_rgb: [u8; 3],
    /// 8-bit sRGB luminance of the base pixel.
    pub sdr_luma8: u32,
    /// Raw 8-bit gain-map sample at this pixel (0..=255), if a gain map exists.
    pub gain_sample: Option<u8>,
    /// Raw 8-bit `[R, G, B]` gain-map samples for 3-channel gain maps.
    pub gain_sample_rgb: Option<[u8; 3]>,
    /// Effective log2 gain applied by the gain map at this pixel.
    pub log2_gain: f32,
    /// Per-channel `[R, G, B]` log2 gains for 3-channel gain maps.
    pub log2_gain_rgb: Option<[f32; 3]>,
    /// Resulting HDR luminance as log2 ratio to SDR white, and in cd/m^2.
    pub hdr_log2_lum: f32,
    pub hdr_nits: f32,
    /// True if HDR luminance strictly exceeds SDR white.
    pub is_over_sdr: bool,
    /// Luminance-invariant wide-gamut excess (`0.0` = inside sRGB, `(0.0, 1.0]`
    /// = fractional distance from sRGB edge to P3/BT.2020 edge).
    pub wide_gamut_excess: f32,
    /// True if this pixel lies outside the sRGB gamut triangle.
    pub is_wide_gamut: bool,
    /// Effective HDR primaries of the image.
    pub gamut_primaries: ColorPrimaries,
    /// CIE 1931 `(x, y)` chromaticity of the base SDR pixel.
    pub base_cie_xy: Option<[f32; 2]>,
    /// CIE 1931 `(x, y)` chromaticity of the HDR pixel after applying the gain map.
    pub hdr_cie_xy: Option<[f32; 2]>,
    /// SDR luminance as log2 ratio to SDR white and in cd/m^2 (for comparison).
    pub sdr_log2_lum: f32,
    pub sdr_nits: f32,
}

/// Compute the gain-map change for a single pixel of `img` (direct O(1) math,
/// without rebuilding 256-entry LUTs per hover frame).
pub fn pixel_info(img: &LoadedImage, x: u32, y: u32) -> Option<PixelInfo> {
    let (w, h) = img.base.dimensions();
    if x >= w || y >= h {
        return None;
    }
    let i = (y as usize) * (w as usize) + x as usize;
    let px = img.base.as_raw();
    let rgb = [px[i * 3], px[i * 3 + 1], px[i * 3 + 2]];
    let meta = img.metadata.as_ref();
    let default_meta = GainMapMetadata::default();
    let eff_meta = meta.unwrap_or(&default_meta);
    let sdr_lin = [
        srgb_to_linear(rgb[0] as f32 / 255.0),
        srgb_to_linear(rgb[1] as f32 / 255.0),
        srgb_to_linear(rgb[2] as f32 / 255.0),
    ];
    let sdr_lin_lum =
        SRGB_LUMA[0] * sdr_lin[0] + SRGB_LUMA[1] * sdr_lin[1] + SRGB_LUMA[2] * sdr_lin[2];
    let sdr_luma8 =
        (0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32).round() as u32;

    let base_primaries = img.base_primaries();
    let hdr_primaries = img.hdr_primaries();
    let (gain_sample, gain_sample_rgb, log2_gain, log2_gain_rgb, hdr_lin_lum, hdr_rgb_gamut) =
        match (&img.gain_map, meta) {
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
                    let (hdr_rgb, hdr_lum) = match img.gain_color_space() {
                        GainColorSpace::AlternateDisplayP3 => {
                            let base_p3 = mat3_mul(&SRGB_TO_P3, sdr_lin).map(|v| v.max(0.0));
                            let hdr_p3 = apply_gain_rgb(base_p3, lg, m).map(|v| v.max(0.0));
                            let lum = (P3_LUMA[0] * hdr_p3[0]
                                + P3_LUMA[1] * hdr_p3[1]
                                + P3_LUMA[2] * hdr_p3[2])
                                .max(1e-9);
                            (hdr_p3, lum)
                        }
                        GainColorSpace::Base => {
                            let hdr_rgb = apply_gain_rgb(sdr_lin, lg, m).map(|v| v.max(0.0));
                            let lum = (SRGB_LUMA[0] * hdr_rgb[0]
                                + SRGB_LUMA[1] * hdr_rgb[1]
                                + SRGB_LUMA[2] * hdr_rgb[2])
                                .max(1e-9);
                            (hdr_rgb, lum)
                        }
                    };
                    let eff_lg = SRGB_LUMA[0] * lg[0] + SRGB_LUMA[1] * lg[1] + SRGB_LUMA[2] * lg[2];
                    (Some(s8), Some(s_rgb), eff_lg, Some(lg), hdr_lum, hdr_rgb)
                } else {
                    let lg = m.log2_gain(s8 as f32 / 255.0);
                    let hdr_lum = apply_gain_linear(sdr_lin_lum, lg, m).max(1e-9);
                    let hdr_rgb = sdr_lin.map(|c| apply_gain_linear(c, lg, m).max(0.0));
                    (Some(s8), None, lg, None, hdr_lum, hdr_rgb)
                }
            }
            (Some(g), None) => {
                let s8 = (g.samples[i].clamp(0.0, 1.0) * 255.0).round() as u8;
                let hdr_lum = apply_gain_linear(sdr_lin_lum, 0.0, eff_meta).max(1e-9);
                (Some(s8), None, 0.0, None, hdr_lum, sdr_lin)
            }
            (None, _) => {
                let hdr_lum = apply_gain_linear(sdr_lin_lum, 0.0, eff_meta).max(1e-9);
                (None, None, 0.0, None, hdr_lum, sdr_lin)
            }
        };
    let hdr_log2_lum = hdr_lin_lum.log2();
    let sdr_log2_lum = sdr_lin_lum.max(1e-9).log2();
    let excess = wide_gamut_excess(hdr_rgb_gamut, hdr_primaries);
    Some(PixelInfo {
        x,
        y,
        sdr_rgb: rgb,
        sdr_luma8,
        gain_sample,
        gain_sample_rgb,
        log2_gain,
        log2_gain_rgb,
        hdr_log2_lum,
        hdr_nits: nits(hdr_log2_lum),
        is_over_sdr: hdr_log2_lum > HDR_EPS_LOG2,
        wide_gamut_excess: excess,
        is_wide_gamut: excess > 0.0,
        gamut_primaries: hdr_primaries,
        base_cie_xy: rgb_to_cie_xy(sdr_lin, base_primaries),
        hdr_cie_xy: rgb_to_cie_xy(hdr_rgb_gamut, hdr_primaries),
        sdr_log2_lum,
        sdr_nits: nits(sdr_log2_lum),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage};

    fn flat_image(w: u32, h: u32, c: [u8; 3]) -> LoadedImage {
        LoadedImage {
            path: "test".into(),
            format: "JPEG".into(),
            file_bytes: 0,
            color_space: None,
            alt_color_space: None,
            base: RgbImage::from_pixel(w, h, Rgb(c)),
            gain_map: None,
            gain_map_bytes: None,
            metadata: None,
            raw_meta: vec![],
            iso21496_raw: None,
        }
    }

    #[test]
    fn sdr_histogram_of_flat_image() {
        let img = flat_image(4, 4, [255, 255, 255]);
        let a = analyze(&img);
        assert_eq!(a.sdr_hist[255], 16);
        assert_eq!(a.pixel_count, 16);
        assert_eq!(a.hdr_pixel_count, 0);
        // white SDR pixel: linear luminance 1.0 -> log2 = 0
        assert!((a.max_hdr_log2_lum - 0.0).abs() < 1e-6);
        assert!((a.hdr_axis_max - 0.0).abs() < 1e-6);
        assert!((a.max_nits() - SDR_WHITE_NITS).abs() < 0.5);
    }

    #[test]
    fn analyzes_hdr_pixels_percentiles_and_gain_hist() {
        use crate::model::GainMap;
        let mut img = flat_image(10, 10, [255, 255, 255]);
        // Half SDR (sample 0 -> gain 0), half HDR (sample 1 -> gain +2.0 EV)
        let mut samples = vec![0.0f32; 100];
        for s in samples.iter_mut().skip(50) {
            *s = 1.0;
        }
        img.gain_map = Some(GainMap {
            width: 10,
            height: 10,
            native_width: 5,
            native_height: 5,
            samples,
            rgb_samples: None,
        });
        img.metadata = Some(GainMapMetadata {
            gain_map_min: 0.0,
            gain_map_max: 2.0,
            gamma: 1.0,
            hdr_capacity_max: 2.0,
            ..Default::default()
        });
        let a = analyze(&img);
        assert_eq!(a.hdr_pixel_count, 50);
        assert!((a.hdr_pixel_percent() - 50.0).abs() < 1e-6);
        assert_eq!(a.gain_hist[0], 50);
        assert_eq!(a.gain_hist[255], 50);
        assert_eq!(a.gain_sample_min, 0);
        assert_eq!(a.gain_sample_max, 255);
        assert!((a.min_log2_gain - 0.0).abs() < 1e-6);
        assert!((a.max_log2_gain - 2.0).abs() < 1e-6);
        assert!((a.p99_hdr_log2_lum - 2.0).abs() < 1e-5);
        assert!((a.p999_hdr_log2_lum - 2.0).abs() < 1e-5);

        let pi_sdr = pixel_info(&img, 0, 0).unwrap();
        assert_eq!(pi_sdr.gain_sample, Some(0));
        assert!(!pi_sdr.is_over_sdr);
        let pi_hdr = pixel_info(&img, 9, 9).unwrap();
        assert_eq!(pi_hdr.gain_sample, Some(255));
        assert!(pi_hdr.is_over_sdr);
        assert!((pi_hdr.log2_gain - 2.0).abs() < 1e-5);
    }

    #[test]
    fn empty_image_does_not_produce_f32_min() {
        let img = flat_image(0, 0, [0, 0, 0]);
        let a = analyze(&img);
        assert_eq!(a.pixel_count, 0);
        assert_eq!(a.max_log2_gain, 0.0);
        assert_eq!(a.max_hdr_log2_lum, 0.0);
        assert_eq!(a.hdr_pixel_percent(), 0.0);
        assert_eq!(a.wide_gamut_pixel_percent(), 0.0);
    }

    #[test]
    fn analyzes_wide_gamut_pixels_and_cie_grid() {
        let mut img = flat_image(2, 1, [255, 0, 0]);
        img.color_space = Some("Display P3 (ICC)".into());
        img.base.put_pixel(1, 0, Rgb([180, 180, 180]));
        let a = analyze(&img);
        assert_eq!(a.gamut_primaries, ColorPrimaries::DisplayP3);
        assert_eq!(a.wide_gamut_pixel_count, 1);
        assert!((a.wide_gamut_pixel_percent() - 50.0).abs() < 1e-6);
        assert_eq!(a.cie_grid.iter().copied().sum::<u32>(), 2);
        let pi_p3 = pixel_info(&img, 0, 0).unwrap();
        assert!(pi_p3.is_wide_gamut);
        assert!((pi_p3.wide_gamut_excess - 1.0).abs() < 1e-3);
        let pi_gray = pixel_info(&img, 1, 0).unwrap();
        assert!(!pi_gray.is_wide_gamut);
    }
}
