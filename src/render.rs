//! Rendering of the different view modes into an RGBA image (pure Rust,
//! image crate only; the GUI converts it to an egui texture).

use crate::colorspace::{
    mat3_mul, wide_gamut_excess, GainColorSpace, P3_LUMA, P3_TO_SRGB, SRGB_LUMA, SRGB_TO_P3,
};
use crate::gainmap::{
    apply_gain_linear, apply_gain_rgb, linear_to_srgb, srgb_to_linear, srgb_to_linear_lut,
    GainMapMetadata,
};
use crate::model::LoadedImage;
use image::{Rgba, RgbaImage};

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum ViewMode {
    Sdr,
    HdrPreview,
    GainMapGray,
    OverlayPink,
    OverlayColorScale,
    OverlayColorScaleAll,
    OverlayHdrHighlight,
    OverlayWideGamutHighlight,
    OverlayHdrAndGamut,
}

impl ViewMode {
    pub const ALL: [ViewMode; 9] = [
        ViewMode::Sdr,
        ViewMode::HdrPreview,
        ViewMode::GainMapGray,
        ViewMode::OverlayPink,
        ViewMode::OverlayColorScale,
        ViewMode::OverlayColorScaleAll,
        ViewMode::OverlayHdrHighlight,
        ViewMode::OverlayWideGamutHighlight,
        ViewMode::OverlayHdrAndGamut,
    ];
    pub fn label(self) -> &'static str {
        self.label_i18n(crate::i18n::Lang::De)
    }

    pub fn label_i18n(self, lang: crate::i18n::Lang) -> &'static str {
        let s = crate::i18n::strings(lang);
        match self {
            ViewMode::Sdr => s.mode_sdr,
            ViewMode::HdrPreview => s.mode_hdr_preview,
            ViewMode::GainMapGray => s.mode_gain_map,
            ViewMode::OverlayPink => s.mode_overlay_pink,
            ViewMode::OverlayColorScale => s.mode_overlay_colorscale,
            ViewMode::OverlayColorScaleAll => s.mode_overlay_colorscale_all,
            ViewMode::OverlayHdrHighlight => s.mode_overlay_hdr_highlight,
            ViewMode::OverlayWideGamutHighlight => s.mode_overlay_wg_highlight,
            ViewMode::OverlayHdrAndGamut => s.mode_overlay_hdr_and_gamut,
        }
    }
}

/// Simple blue -> cyan -> yellow -> red color scale for t in [0, 1].
pub fn colormap(t: f32) -> [u8; 3] {
    let stops: [(f32, [u8; 3]); 4] = [
        (0.0, [30, 60, 255]),
        (0.33, [0, 220, 230]),
        (0.66, [255, 230, 0]),
        (1.0, [255, 30, 30]),
    ];
    let t = t.clamp(0.0, 1.0);
    let mut idx = 0;
    while idx < stops.len() - 2 && t > stops[idx + 1].0 {
        idx += 1;
    }
    let (t0, c0) = stops[idx];
    let (t1, c1) = stops[idx + 1];
    let f = if t1 > t0 {
        ((t - t0) / (t1 - t0)).clamp(0.0, 1.0)
    } else {
        0.0
    };
    [
        (c0[0] as f32 + (c1[0] as f32 - c0[0] as f32) * f) as u8,
        (c0[1] as f32 + (c1[1] as f32 - c0[1] as f32) * f) as u8,
        (c0[2] as f32 + (c1[2] as f32 - c0[2] as f32) * f) as u8,
    ]
}

const DIM: f32 = 0.35;
const PINK: [u8; 3] = [255, 20, 147];
/// Class colors for `ViewMode::OverlayHdrAndGamut` (shared with the viewport legend).
pub const CLASS_HDR_ONLY_COLOR: [u8; 3] = [255, 165, 30];
pub const CLASS_GAMUT_ONLY_COLOR: [u8; 3] = [0, 215, 225];
pub const CLASS_HDR_AND_GAMUT_COLOR: [u8; 3] = [255, 50, 190];
/// Brightness cap (in sRGB) for the dimmed monochrome SDR backdrop in `OverlayHdrHighlight`.
const SDR_MONO_DIM: f32 = 0.45;
/// Starting sRGB brightness for HDR pixels just above SDR white in `OverlayHdrHighlight`,
/// leaving a clear visual separation above `SDR_MONO_DIM`.
const HDR_HIGHLIGHT_FLOOR_SRGB: f32 = 0.56;
/// Small tolerance above log2(1.0) = 0 to avoid marking pure SDR white due to
/// f32 rounding when non-zero offsets cancel out (~0.014 cd/m^2 at 203 cd/m^2).
const HDR_EPS_LOG2: f32 = 1e-4;

/// Render `img` in the given `mode`. `hdr_axis_max` is the upper bound of the
/// HDR log2-luminance axis (used as exposure for the HDR preview).
pub fn render(img: &LoadedImage, mode: ViewMode, hdr_axis_max: f32) -> RgbaImage {
    render_with_progress(img, mode, hdr_axis_max, &|_| {})
}

/// Like [`render`], but reports progress in `[0, 1]` while iterating the pixels.
pub fn render_with_progress(
    img: &LoadedImage,
    mode: ViewMode,
    hdr_axis_max: f32,
    progress: &dyn Fn(f32),
) -> RgbaImage {
    let (w, h) = img.base.dimensions();
    let n = (w * h) as usize;
    let mut out = RgbaImage::new(w, h);
    let meta: GainMapMetadata = img.metadata.clone().unwrap_or_default();
    let gain_lut = meta.gain_lut();
    let gain_luts_rgb = meta.gain_luts_rgb();
    let gain_cs = img.gain_color_space();
    let hdr_primaries = img.hdr_primaries();
    let (gmin_all, gmax_all) = meta.gain_range_all();
    let lin_lut = srgb_to_linear_lut();
    let gm = img.gain_map.as_ref();
    let px = img.base.as_raw();

    // Compute `(hdr_srgb_linear, hdr_luminance_linear, eff_log2_gain, hdr_in_primaries)` for pixel `i`.
    let eval_hdr = |i: usize, r: u8, g: u8, b: u8| -> ([f32; 3], f32, f32, [f32; 3]) {
        let sdr_lin = [
            lin_lut[r as usize],
            lin_lut[g as usize],
            lin_lut[b as usize],
        ];
        if let Some(rgb_gm) = gm.and_then(|m| m.rgb_samples.as_ref()) {
            let sr = ((rgb_gm[i][0].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
            let sg = ((rgb_gm[i][1].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
            let sb = ((rgb_gm[i][2].clamp(0.0, 1.0) * 255.0).round() as usize).min(255);
            let lg = [
                gain_luts_rgb[0][sr],
                gain_luts_rgb[1][sg],
                gain_luts_rgb[2][sb],
            ];
            let eff_lg = SRGB_LUMA[0] * lg[0] + SRGB_LUMA[1] * lg[1] + SRGB_LUMA[2] * lg[2];
            match gain_cs {
                GainColorSpace::AlternateDisplayP3 => {
                    let base_p3 = mat3_mul(&SRGB_TO_P3, sdr_lin).map(|v| v.max(0.0));
                    let hdr_p3 = apply_gain_rgb(base_p3, lg, &meta).map(|v| v.max(0.0));
                    let hdr_lum =
                        (P3_LUMA[0] * hdr_p3[0] + P3_LUMA[1] * hdr_p3[1] + P3_LUMA[2] * hdr_p3[2])
                            .max(1e-9);
                    let hdr_srgb = mat3_mul(&P3_TO_SRGB, hdr_p3).map(|v| v.max(0.0));
                    (hdr_srgb, hdr_lum, eff_lg, hdr_p3)
                }
                GainColorSpace::Base => {
                    let hdr_rgb = apply_gain_rgb(sdr_lin, lg, &meta).map(|v| v.max(0.0));
                    let hdr_lum = (SRGB_LUMA[0] * hdr_rgb[0]
                        + SRGB_LUMA[1] * hdr_rgb[1]
                        + SRGB_LUMA[2] * hdr_rgb[2])
                        .max(1e-9);
                    (hdr_rgb, hdr_lum, eff_lg, hdr_rgb)
                }
            }
        } else {
            let lg = match gm {
                Some(m) => {
                    let idx = (m.samples[i].clamp(0.0, 1.0) * 255.0).round() as usize;
                    gain_lut[idx.min(255)]
                }
                None => 0.0,
            };
            let sdr_lin_lum =
                SRGB_LUMA[0] * sdr_lin[0] + SRGB_LUMA[1] * sdr_lin[1] + SRGB_LUMA[2] * sdr_lin[2];
            let hdr_lum = apply_gain_linear(sdr_lin_lum, lg, &meta).max(1e-9);
            let hdr_rgb = sdr_lin.map(|c| apply_gain_linear(c, lg, &meta).max(0.0));
            (hdr_rgb, hdr_lum, lg, hdr_rgb)
        }
    };

    let report_every = (n / 64).max(1);
    for i in 0..n {
        if i % report_every == 0 {
            progress(i as f32 / n as f32);
        }
        let r = px[i * 3];
        let g = px[i * 3 + 1];
        let b = px[i * 3 + 2];
        let p = match mode {
            ViewMode::Sdr => [r, g, b, 255],
            ViewMode::GainMapGray => match gm {
                Some(m) => {
                    if let Some(rgb_gm) = &m.rgb_samples {
                        [
                            (rgb_gm[i][0].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (rgb_gm[i][1].clamp(0.0, 1.0) * 255.0).round() as u8,
                            (rgb_gm[i][2].clamp(0.0, 1.0) * 255.0).round() as u8,
                            255,
                        ]
                    } else {
                        let v = (m.samples[i].clamp(0.0, 1.0) * 255.0) as u8;
                        [v, v, v, 255]
                    }
                }
                None => [40, 40, 40, 255],
            },
            ViewMode::HdrPreview => {
                let (hdr_rgb, _, _, _) = eval_hdr(i, r, g, b);
                let exposure = 2f32.powf(-hdr_axis_max.max(0.01));
                let mut rgb = [0u8; 3];
                for c in 0..3 {
                    // simple exponential tonemap into [0, 1]
                    let tm = 1.0 - (-hdr_rgb[c] * exposure).exp();
                    rgb[c] = (linear_to_srgb(tm.clamp(0.0, 1.0)) * 255.0) as u8;
                }
                [rgb[0], rgb[1], rgb[2], 255]
            }
            ViewMode::OverlayPink | ViewMode::OverlayColorScale => {
                // Mark only pixels whose HDR luminance exceeds SDR white
                // (log2 ratio > 0); intensity scales with the overshoot.
                // Base image is dimmed *grayscale* so the overlay color pops.
                let (_, hdr_lin_lum, _, _) = eval_hdr(i, r, g, b);
                let l2 = hdr_lin_lum.log2();
                let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) * DIM;
                let base = [lum as u8, lum as u8, lum as u8];
                let (or, og, ob, alpha) = if l2 <= HDR_EPS_LOG2 {
                    (0, 0, 0, 0.0)
                } else {
                    let t = (l2 / hdr_axis_max.max(0.01)).clamp(0.0, 1.0);
                    if mode == ViewMode::OverlayPink {
                        (PINK[0], PINK[1], PINK[2], 0.15 + 0.70 * t)
                    } else {
                        // Color already encodes the overshoot (blue -> cyan -> yellow -> red),
                        // so keep a visible minimum alpha for low-overshoot HDR pixels.
                        let c = colormap(t);
                        (c[0], c[1], c[2], 0.45 + 0.40 * t)
                    }
                };
                let a = alpha.clamp(0.0, 1.0);
                [
                    (base[0] as f32 * (1.0 - a) + or as f32 * a) as u8,
                    (base[1] as f32 * (1.0 - a) + og as f32 * a) as u8,
                    (base[2] as f32 * (1.0 - a) + ob as f32 * a) as u8,
                    255,
                ]
            }
            ViewMode::OverlayColorScaleAll => {
                // Color scale over ALL pixels: apply the gain physically in linear
                // light (brighter/darker per ISO 21496-1) and blend with the color
                // scale encoding the signed gain over [gmin_all, gmax_all].
                let (_, hdr_lin_lum, lg, _) = eval_hdr(i, r, g, b);
                let t = if gmax_all > gmin_all {
                    ((lg - gmin_all) / (gmax_all - gmin_all)).clamp(0.0, 1.0)
                } else {
                    0.5
                };
                let c = colormap(t);
                let a = 0.45f32;
                let gray = linear_to_srgb(hdr_lin_lum.clamp(0.0, 1.0)) * 255.0;
                [
                    (gray * (1.0 - a) + c[0] as f32 * a).round() as u8,
                    (gray * (1.0 - a) + c[1] as f32 * a).round() as u8,
                    (gray * (1.0 - a) + c[2] as f32 * a).round() as u8,
                    255,
                ]
            }
            ViewMode::OverlayHdrHighlight => {
                // Render SDR pixels (<= SDR white) as a calm dimmed monochrome backdrop
                // and pop only HDR pixels (> SDR white) in full natural color, mapped
                // perceptually across the upper display brightness range.
                let (hdr_rgb, hdr_lin_lum, _, _) = eval_hdr(i, r, g, b);
                let sdr_lin_lum = SRGB_LUMA[0] * lin_lut[r as usize]
                    + SRGB_LUMA[1] * lin_lut[g as usize]
                    + SRGB_LUMA[2] * lin_lut[b as usize];
                let l2 = hdr_lin_lum.log2();
                if l2 <= HDR_EPS_LOG2 {
                    let gray =
                        (linear_to_srgb(sdr_lin_lum.clamp(0.0, 1.0)) * 255.0 * SDR_MONO_DIM) as u8;
                    [gray, gray, gray, 255]
                } else {
                    let t = (l2 / hdr_axis_max.max(0.01)).clamp(0.0, 1.0);
                    let target_srgb =
                        HDR_HIGHLIGHT_FLOOR_SRGB + (1.0 - HDR_HIGHLIGHT_FLOOR_SRGB) * t;
                    let target_lum = srgb_to_linear(target_srgb);
                    let hdr_rgb_lum = (SRGB_LUMA[0] * hdr_rgb[0]
                        + SRGB_LUMA[1] * hdr_rgb[1]
                        + SRGB_LUMA[2] * hdr_rgb[2])
                        .max(1e-9);
                    let scale = target_lum / hdr_rgb_lum;
                    let mut scaled = hdr_rgb.map(|c| c * scale);
                    // Preserve hue and luminance by desaturating softly toward target_lum
                    // whenever a channel exceeds display white (1.0).
                    let max_ch = scaled[0].max(scaled[1]).max(scaled[2]);
                    if max_ch > 1.0 {
                        let k = (1.0 - target_lum) / (max_ch - target_lum);
                        for c in &mut scaled {
                            *c = target_lum + (*c - target_lum) * k;
                        }
                    }
                    [
                        (linear_to_srgb(scaled[0].clamp(0.0, 1.0)) * 255.0).round() as u8,
                        (linear_to_srgb(scaled[1].clamp(0.0, 1.0)) * 255.0).round() as u8,
                        (linear_to_srgb(scaled[2].clamp(0.0, 1.0)) * 255.0).round() as u8,
                        255,
                    ]
                }
            }
            ViewMode::OverlayWideGamutHighlight => {
                // Render in-sRGB pixels as a calm dimmed monochrome backdrop and
                // highlight only wide-gamut pixels (outside sRGB) in their vivid
                // hue, scaled by how far they extend toward the P3/BT.2020 boundary.
                let (_, _, _, hdr_prim) = eval_hdr(i, r, g, b);
                let excess = wide_gamut_excess(hdr_prim, hdr_primaries);
                if excess <= 0.0 {
                    let sdr_lin_lum = SRGB_LUMA[0] * lin_lut[r as usize]
                        + SRGB_LUMA[1] * lin_lut[g as usize]
                        + SRGB_LUMA[2] * lin_lut[b as usize];
                    let gray =
                        (linear_to_srgb(sdr_lin_lum.clamp(0.0, 1.0)) * 255.0 * SDR_MONO_DIM) as u8;
                    [gray, gray, gray, 255]
                } else {
                    let srgb_pos = hdr_primaries.to_srgb_linear(hdr_prim).map(|c| c.max(0.0));
                    let max_ch = srgb_pos[0].max(srgb_pos[1]).max(srgb_pos[2]).max(1e-9);
                    let target_peak_srgb =
                        HDR_HIGHLIGHT_FLOOR_SRGB + (1.0 - HDR_HIGHLIGHT_FLOOR_SRGB) * excess;
                    let target_peak_lin = srgb_to_linear(target_peak_srgb);
                    let scale = target_peak_lin / max_ch;
                    let scaled = srgb_pos.map(|c| (c * scale).clamp(0.0, 1.0));
                    [
                        (linear_to_srgb(scaled[0]) * 255.0).round() as u8,
                        (linear_to_srgb(scaled[1]) * 255.0).round() as u8,
                        (linear_to_srgb(scaled[2]) * 255.0).round() as u8,
                        255,
                    ]
                }
            }
            ViewMode::OverlayHdrAndGamut => {
                // 3-class overlay on dimmed grayscale:
                // - HDR only (> SDR white, in sRGB): orange
                // - Wide gamut only (> sRGB, <= SDR white): cyan
                // - Both HDR and wide gamut: magenta
                let (_, hdr_lin_lum, _, hdr_prim) = eval_hdr(i, r, g, b);
                let l2 = hdr_lin_lum.log2();
                let is_hdr = l2 > HDR_EPS_LOG2;
                let excess = wide_gamut_excess(hdr_prim, hdr_primaries);
                let is_wg = excess > 0.0;
                let lum = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) * DIM;
                let base = [lum as u8, lum as u8, lum as u8];
                let (col, alpha) = match (is_hdr, is_wg) {
                    (false, false) => ([0, 0, 0], 0.0),
                    (true, false) => {
                        let t = (l2 / hdr_axis_max.max(0.01)).clamp(0.0, 1.0);
                        (CLASS_HDR_ONLY_COLOR, 0.45 + 0.45 * t)
                    }
                    (false, true) => (CLASS_GAMUT_ONLY_COLOR, 0.45 + 0.45 * excess),
                    (true, true) => {
                        let t = (l2 / hdr_axis_max.max(0.01)).clamp(0.0, 1.0).max(excess);
                        (CLASS_HDR_AND_GAMUT_COLOR, 0.55 + 0.40 * t)
                    }
                };
                let a = alpha.clamp(0.0, 1.0);
                [
                    (base[0] as f32 * (1.0 - a) + col[0] as f32 * a) as u8,
                    (base[1] as f32 * (1.0 - a) + col[1] as f32 * a) as u8,
                    (base[2] as f32 * (1.0 - a) + col[2] as f32 * a) as u8,
                    255,
                ]
            }
        };
        out.put_pixel((i % w as usize) as u32, (i / w as usize) as u32, Rgba(p));
    }
    progress(1.0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gainmap::GainMapMetadata;
    use crate::model::{GainMap, LoadedImage};
    use image::{Rgb, RgbImage};

    #[test]
    fn colormap_endpoints() {
        assert_eq!(colormap(0.0), [30, 60, 255]);
        assert_eq!(colormap(1.0), [255, 30, 30]);
        let mid = colormap(0.5);
        assert!(mid[1] > 150); // greenish/cyan in the middle
    }

    /// 2x1 image: left dark + gain map sample 0, right bright + sample 1.
    fn over_sdr_image() -> LoadedImage {
        let mut base = RgbImage::new(2, 1);
        base.put_pixel(0, 0, Rgb([10, 10, 10]));
        base.put_pixel(1, 0, Rgb([220, 220, 220]));
        let meta = GainMapMetadata {
            gain_map_min: 0.0,
            gain_map_max: 2.0,
            gamma: 1.0,
            ..Default::default()
        };
        let gm = GainMap {
            width: 2,
            height: 1,
            native_width: 2,
            native_height: 1,
            samples: vec![0.0, 1.0],
            rgb_samples: None,
        };
        LoadedImage {
            path: "t".into(),
            format: "JPEG".into(),
            file_bytes: 0,
            color_space: None,
            alt_color_space: None,
            base,
            gain_map: Some(gm),
            gain_map_bytes: None,
            metadata: Some(meta),
            raw_meta: vec![],
            iso21496_raw: None,
        }
    }

    #[test]
    fn overlay_pink_marks_only_over_sdr_pixels() {
        let img = over_sdr_image();
        let out = render(&img, ViewMode::OverlayPink, 2.0);
        // left: dark, no gain -> HDR below SDR white -> NOT marked, pure dimmed base
        let dim_l = (10.0 * DIM) as u8;
        assert_eq!(out.get_pixel(0, 0).0, [dim_l, dim_l, dim_l, 255]);
        // right: 220 sRGB (~0.716 linear) * 2^2 = ~2.86 -> log2 ~1.52 > 0 -> marked pink
        let dim_r = (220.0 * DIM) as u8;
        let p = out.get_pixel(1, 0).0;
        assert!(
            p[0] > dim_r,
            "over-SDR pixel should be pink-marked: {p:?} (dim={dim_r})"
        );
    }

    #[test]
    fn overlay_colorscale_marks_only_over_sdr_pixels() {
        let img = over_sdr_image();
        let out = render(&img, ViewMode::OverlayColorScale, 2.0);
        let dim_l = (10.0 * DIM) as u8;
        assert_eq!(out.get_pixel(0, 0).0, [dim_l, dim_l, dim_l, 255]);
        let dim_r = (220.0 * DIM) as u8;
        assert_ne!(out.get_pixel(1, 0).0, [dim_r, dim_r, dim_r, 255]);
    }

    #[test]
    fn overlay_base_is_grayscale_for_colored_pixels() {
        let mut img = over_sdr_image();
        img.base.put_pixel(0, 0, Rgb([200, 30, 90])); // strongly colored, no gain
                                                      // Pink / ColorScale: unmarked pixel => pure dimmed grayscale
        for mode in [ViewMode::OverlayPink, ViewMode::OverlayColorScale] {
            let out = render(&img, mode, 2.0);
            let p = out.get_pixel(0, 0).0;
            assert_eq!(p[0], p[1], "{mode:?}: base not grayscale: {p:?}");
            assert_eq!(p[1], p[2], "{mode:?}: base not grayscale: {p:?}");
        }
        // ColorScaleAll: colormap tint (alpha 0.45) over a uniform gray base
        let out = render(&img, ViewMode::OverlayColorScaleAll, 2.0);
        let p = out.get_pixel(0, 0).0;
        let c = colormap(0.0); // gain_map_min = 0 -> t = 0
        let gray: Vec<f32> = (0..3)
            .map(|i| (p[i] as f32 - c[i] as f32 * 0.45) / 0.55)
            .collect();
        assert!(
            (gray[0] - gray[1]).abs() < 1.0 && (gray[1] - gray[2]).abs() < 1.0,
            "ColorScaleAll: base under tint not grayscale: {p:?} {gray:?}"
        );
    }

    #[test]
    fn overlay_without_gain_map_marks_nothing() {
        let mut img = over_sdr_image();
        img.gain_map = None;
        let out = render(&img, ViewMode::OverlayPink, 2.0);
        let dim_l = (10.0 * DIM) as u8;
        let dim_r = (220.0 * DIM) as u8;
        assert_eq!(out.get_pixel(0, 0).0, [dim_l, dim_l, dim_l, 255]);
        assert_eq!(out.get_pixel(1, 0).0, [dim_r, dim_r, dim_r, 255]);
    }

    #[test]
    fn overlay_sdr_white_with_offsets_and_zero_gain_stays_unmarked() {
        let mut img = over_sdr_image();
        img.base.put_pixel(0, 0, Rgb([255, 255, 255]));
        img.base.put_pixel(1, 0, Rgb([128, 128, 128])); // ~0.216 linear * 2^2 = ~0.86 <= 1.0
        let m = img.metadata.as_mut().unwrap();
        m.offset_sdr = 0.01562;
        m.offset_hdr = 0.01562;
        let dim_w = (255.0 * DIM) as u8;
        let dim_m = (128.0 * DIM) as u8;
        for mode in [ViewMode::OverlayPink, ViewMode::OverlayColorScale] {
            let out = render(&img, mode, 2.3);
            assert_eq!(out.get_pixel(0, 0).0, [dim_w, dim_w, dim_w, 255]);
            assert_eq!(out.get_pixel(1, 0).0, [dim_m, dim_m, dim_m, 255]);
        }
    }

    #[test]
    fn overlay_colorscale_low_overshoot_is_visible_blue() {
        let mut img = over_sdr_image();
        // Pure white SDR pixel with small positive gain (~0.1 log2 out of 2.3)
        img.base.put_pixel(1, 0, Rgb([255, 255, 255]));
        img.gain_map.as_mut().unwrap().samples[1] = 0.05; // log2_gain = 0.1
        let out = render(&img, ViewMode::OverlayColorScale, 2.3);
        let p = out.get_pixel(1, 0).0;
        let dim_w = (255.0 * DIM) as u8;
        // Blue channel must stand out clearly above the dimmed gray baseline
        assert!(
            p[2] > dim_w + 50,
            "low-overshoot HDR pixel should be clearly blue: {p:?} (dim={dim_w})"
        );
    }

    #[test]
    fn overlay_hdr_highlight_keeps_sdr_monochrome_and_highlights_hdr_in_color() {
        let mut img = over_sdr_image();
        // Left: colored SDR pixel with zero gain -> dimmed monochrome backdrop
        img.base.put_pixel(0, 0, Rgb([180, 60, 20]));
        // Right: warm bright HDR pixel -> bright natural color above SDR ceiling
        img.base.put_pixel(1, 0, Rgb([255, 200, 100]));
        let out = render(&img, ViewMode::OverlayHdrHighlight, 2.0);
        let pl = out.get_pixel(0, 0).0;
        let pr = out.get_pixel(1, 0).0;
        let sdr_max_gray = (255.0 * SDR_MONO_DIM) as u8;
        assert_eq!(pl[0], pl[1]);
        assert_eq!(pl[1], pl[2]);
        assert!(pl[0] <= sdr_max_gray);
        assert!(
            pr[0] > sdr_max_gray && pr[0] > pr[1] && pr[1] > pr[2],
            "HDR pixel should be bright and keep warm natural color: {pr:?}"
        );
    }

    #[test]
    fn overlay_hdr_highlight_scales_brightness_with_overshoot() {
        let mut base = RgbImage::new(3, 1);
        base.put_pixel(0, 0, Rgb([255, 255, 255])); // pure SDR white (gain 0)
        base.put_pixel(1, 0, Rgb([255, 255, 255])); // modest HDR overshoot
        base.put_pixel(2, 0, Rgb([255, 255, 255])); // peak HDR overshoot
        let img = LoadedImage {
            path: "t".into(),
            format: "JPEG".into(),
            file_bytes: 0,
            color_space: None,
            alt_color_space: None,
            base,
            gain_map: Some(GainMap {
                width: 3,
                height: 1,
                native_width: 3,
                native_height: 1,
                samples: vec![0.0, 0.25, 1.0],
                rgb_samples: None,
            }),
            gain_map_bytes: None,
            metadata: Some(GainMapMetadata {
                gain_map_min: 0.0,
                gain_map_max: 2.0,
                gamma: 1.0,
                ..Default::default()
            }),
            raw_meta: vec![],
            iso21496_raw: None,
        };
        let out = render(&img, ViewMode::OverlayHdrHighlight, 2.0);
        let p0 = out.get_pixel(0, 0).0[0];
        let p1 = out.get_pixel(1, 0).0[0];
        let p2 = out.get_pixel(2, 0).0[0];
        assert_eq!(p0, (255.0 * SDR_MONO_DIM) as u8);
        assert!(
            p1 > p0 + 20,
            "modest HDR ({p1}) should pop above SDR white ({p0})"
        );
        assert!(
            p2 > p1 + 20,
            "peak HDR ({p2}) should be brighter than modest HDR ({p1})"
        );
        assert_eq!(p2, 255);
    }

    #[test]
    fn overlay_colorscale_all_applies_gain_in_linear_light() {
        let mut img = over_sdr_image();
        // Mid-gray [128,128,128] (~0.216 linear) with +1.0 log2 gain (2x linear -> ~0.432 -> sRGB ~176)
        // Gamma-domain multiplication would clip 128 * 2 = 256 to 255.
        img.base.put_pixel(1, 0, Rgb([128, 128, 128]));
        img.gain_map.as_mut().unwrap().samples[1] = 0.5; // log2_gain = 1.0
        let out = render(&img, ViewMode::OverlayColorScaleAll, 2.0);
        let p = out.get_pixel(1, 0).0;
        // Blend of ~176 (weight 0.55) with mid colormap (~128, 225, 115, weight 0.45):
        // red channel should stay well below the ~200+ that clipped 255 would give.
        assert!(
            p[0] < 185,
            "mid-gray with +1 EV should not clip in linear light: {p:?}"
        );
    }

    #[test]
    fn gain_map_view_renders_rgb_for_3ch_gain_map() {
        let mut img = over_sdr_image();
        img.gain_map = Some(GainMap {
            width: 2,
            height: 1,
            native_width: 2,
            native_height: 1,
            samples: vec![0.5, 0.5],
            rgb_samples: Some(vec![[1.0, 0.0, 0.5], [0.25, 0.75, 0.0]]),
        });
        let out = render(&img, ViewMode::GainMapGray, 2.0);
        assert_eq!(out.get_pixel(0, 0).0, [255, 0, 128, 255]);
        assert_eq!(out.get_pixel(1, 0).0, [64, 191, 0, 255]);
    }

    #[test]
    fn overlay_wide_gamut_highlight_keeps_srgb_gray_and_pops_p3_red() {
        let mut img = over_sdr_image();
        img.color_space = Some("Display P3 (ICC)".into());
        // Left: neutral gray (inside sRGB) -> dimmed monochrome
        img.base.put_pixel(0, 0, Rgb([180, 180, 180]));
        // Right: pure Display P3 red (wide gamut, excess = 1.0) -> vivid bright red
        img.base.put_pixel(1, 0, Rgb([255, 0, 0]));
        img.gain_map = None;
        let out = render(&img, ViewMode::OverlayWideGamutHighlight, 1.0);
        let pl = out.get_pixel(0, 0).0;
        let pr = out.get_pixel(1, 0).0;
        assert_eq!(pl[0], pl[1]);
        assert_eq!(pl[1], pl[2]);
        assert!(pl[0] <= (255.0 * SDR_MONO_DIM) as u8);
        assert_eq!(pr, [255, 0, 0, 255]);
    }

    #[test]
    fn overlay_hdr_and_gamut_separates_all_four_classes() {
        let mut base = RgbImage::new(4, 1);
        base.put_pixel(0, 0, Rgb([128, 128, 128])); // neither HDR nor WG
        base.put_pixel(1, 0, Rgb([255, 255, 255])); // HDR only (neutral white + gain)
        base.put_pixel(2, 0, Rgb([255, 0, 0])); // WG only (P3 red, zero gain -> <= SDR white)
        base.put_pixel(3, 0, Rgb([255, 0, 0])); // HDR + WG (P3 red + high gain -> > SDR white)
        let img = LoadedImage {
            path: "t".into(),
            format: "JPEG".into(),
            file_bytes: 0,
            color_space: Some("Display P3 (ICC)".into()),
            alt_color_space: None,
            base,
            gain_map: Some(GainMap {
                width: 4,
                height: 1,
                native_width: 4,
                native_height: 1,
                samples: vec![0.0, 1.0, 0.0, 1.0],
                rgb_samples: None,
            }),
            gain_map_bytes: None,
            metadata: Some(GainMapMetadata {
                gain_map_min: 0.0,
                gain_map_max: 3.0,
                gamma: 1.0,
                ..Default::default()
            }),
            raw_meta: vec![],
            iso21496_raw: None,
        };
        let out = render(&img, ViewMode::OverlayHdrAndGamut, 3.0);
        let p0 = out.get_pixel(0, 0).0; // neutral gray
        let p1 = out.get_pixel(1, 0).0; // orange (R > G > B)
        let p2 = out.get_pixel(2, 0).0; // cyan (B > R, G > R)
        let p3 = out.get_pixel(3, 0).0; // magenta (R > G, B > G)
        assert_eq!(p0[0], p0[1]);
        assert_eq!(p0[1], p0[2]);
        assert!(p1[0] > p1[1] && p1[1] > p1[2], "HDR only orange: {p1:?}");
        assert!(
            p2[1] > p2[0] + 60 && p2[2] > p2[0] + 60,
            "WG only cyan: {p2:?}"
        );
        assert!(
            p3[0] > p3[1] + 60 && p3[2] > p3[1] + 40,
            "HDR+WG magenta: {p3:?}"
        );
    }
}
