//! Rendering of the different view modes into an RGBA image (pure Rust,
//! image crate only; the GUI converts it to an egui texture).

use crate::colorspace::{wide_gamut_excess, ColorPrimaries, SRGB_LUMA};
use crate::gainmap::{linear_to_srgb, srgb_to_linear, HdrEvaluator};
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

/// Diverging colormap for signed gain in `[-1, +1]`:
/// `-1` = deep blue (darkened), `0` = neutral gray (unchanged), `+1` = red (brightened).
pub fn colormap_diverging(t: f32) -> [u8; 3] {
    let stops: [(f32, [u8; 3]); 5] = [
        (-1.0, [30, 80, 255]),
        (-0.35, [0, 210, 235]),
        (0.0, [110, 110, 115]),
        (0.35, [255, 225, 30]),
        (1.0, [255, 35, 35]),
    ];
    let t = t.clamp(-1.0, 1.0);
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
    let eval = HdrEvaluator::new(img);
    let base_primaries = img.base_primaries();
    let base_luma = base_primaries.luma_weights();
    let hdr_primaries = img.hdr_primaries();
    let (gmin_all, gmax_all) = eval.meta().gain_range_all();
    let lin_lut = eval.lin_lut();
    let gm = img.gain_map.as_ref();
    let px = img.base.as_raw();

    let report_every = (n / 64).max(1);
    for i in 0..n {
        if i % report_every == 0 {
            progress(i as f32 / n as f32);
        }
        let r = px[i * 3];
        let g = px[i * 3 + 1];
        let b = px[i * 3 + 2];
        let rgb = [r, g, b];
        let p = match mode {
            ViewMode::Sdr => {
                if base_primaries == ColorPrimaries::Srgb {
                    [r, g, b, 255]
                } else {
                    let lin = [
                        lin_lut[r as usize],
                        lin_lut[g as usize],
                        lin_lut[b as usize],
                    ];
                    let srgb = base_primaries.to_srgb_linear(lin);
                    [
                        (linear_to_srgb(srgb[0].clamp(0.0, 1.0)) * 255.0).round() as u8,
                        (linear_to_srgb(srgb[1].clamp(0.0, 1.0)) * 255.0).round() as u8,
                        (linear_to_srgb(srgb[2].clamp(0.0, 1.0)) * 255.0).round() as u8,
                        255,
                    ]
                }
            }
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
                let hp = eval.eval_pixel(i, rgb);
                let exposure = 2f32.powf(-hdr_axis_max.max(0.01));
                let mut out_rgb = [0u8; 3];
                for c in 0..3 {
                    // simple exponential tonemap into [0, 1]
                    let tm = 1.0 - (-hp.hdr_srgb[c] * exposure).exp();
                    out_rgb[c] = (linear_to_srgb(tm.clamp(0.0, 1.0)) * 255.0) as u8;
                }
                [out_rgb[0], out_rgb[1], out_rgb[2], 255]
            }
            ViewMode::OverlayPink | ViewMode::OverlayColorScale => {
                // Mark only pixels whose HDR luminance exceeds SDR white
                // (log2 ratio > 0); intensity scales with the overshoot.
                // Base image is dimmed *grayscale* so the overlay color pops.
                let hp = eval.eval_pixel(i, rgb);
                let l2 = hp.hdr_lin_lum.log2();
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
                // Color scale over ALL pixels with gain-proportional alpha:
                // - Unchanged pixels (|gain| <= 0.015 EV) stay calm dimmed grayscale (alpha = 0).
                // - Signed gain maps (gmin < 0 < gmax) use a diverging blue <- gray -> yellow/red
                //   scale centered at 0 EV; one-sided gain maps scale from 0 EV to max.
                const GAIN_EPS: f32 = 0.015;
                let hp = eval.eval_pixel(i, rgb);
                let gray = linear_to_srgb(hp.hdr_lin_lum.clamp(0.0, 1.0)) * 255.0 * 0.65;
                let g = hp.eff_log2_gain;
                if g.abs() <= GAIN_EPS {
                    let v = gray.round() as u8;
                    [v, v, v, 255]
                } else {
                    let diverging = gmin_all < -GAIN_EPS && gmax_all > GAIN_EPS;
                    let (c, a) = if diverging {
                        if g < 0.0 {
                            let s = (-g / (-gmin_all).max(1e-4)).clamp(0.0, 1.0);
                            (colormap_diverging(-s), 0.25 + 0.60 * s.sqrt())
                        } else {
                            let s = (g / gmax_all.max(1e-4)).clamp(0.0, 1.0);
                            (colormap_diverging(s), 0.25 + 0.60 * s.sqrt())
                        }
                    } else {
                        let max_abs = gmax_all.abs().max(gmin_all.abs()).max(1e-4);
                        let s = (g.abs() / max_abs).clamp(0.0, 1.0);
                        let col = if g >= 0.0 {
                            colormap(s)
                        } else {
                            colormap_diverging(-s)
                        };
                        (col, 0.22 + 0.63 * s.sqrt())
                    };
                    [
                        (gray * (1.0 - a) + c[0] as f32 * a).round() as u8,
                        (gray * (1.0 - a) + c[1] as f32 * a).round() as u8,
                        (gray * (1.0 - a) + c[2] as f32 * a).round() as u8,
                        255,
                    ]
                }
            }
            ViewMode::OverlayHdrHighlight => {
                // Render SDR pixels (<= SDR white) as a calm dimmed monochrome backdrop
                // and pop only HDR pixels (> SDR white) in full natural color, mapped
                // perceptually across the upper display brightness range.
                let hp = eval.eval_pixel(i, rgb);
                let sdr_lin_lum = base_luma[0] * lin_lut[r as usize]
                    + base_luma[1] * lin_lut[g as usize]
                    + base_luma[2] * lin_lut[b as usize];
                let l2 = hp.hdr_lin_lum.log2();
                if l2 <= HDR_EPS_LOG2 {
                    let gray =
                        (linear_to_srgb(sdr_lin_lum.clamp(0.0, 1.0)) * 255.0 * SDR_MONO_DIM) as u8;
                    [gray, gray, gray, 255]
                } else {
                    let t = (l2 / hdr_axis_max.max(0.01)).clamp(0.0, 1.0);
                    let target_srgb =
                        HDR_HIGHLIGHT_FLOOR_SRGB + (1.0 - HDR_HIGHLIGHT_FLOOR_SRGB) * t;
                    let target_lum = srgb_to_linear(target_srgb);
                    let hdr_rgb_lum = (SRGB_LUMA[0] * hp.hdr_srgb[0]
                        + SRGB_LUMA[1] * hp.hdr_srgb[1]
                        + SRGB_LUMA[2] * hp.hdr_srgb[2])
                        .max(1e-9);
                    let scale = target_lum / hdr_rgb_lum;
                    let mut scaled = hp.hdr_srgb.map(|c| c * scale);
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
                let hp = eval.eval_pixel(i, rgb);
                let excess = wide_gamut_excess(hp.hdr_primaries_rgb, hdr_primaries);
                if excess <= 0.0 {
                    let sdr_lin_lum = base_luma[0] * lin_lut[r as usize]
                        + base_luma[1] * lin_lut[g as usize]
                        + base_luma[2] * lin_lut[b as usize];
                    let gray =
                        (linear_to_srgb(sdr_lin_lum.clamp(0.0, 1.0)) * 255.0 * SDR_MONO_DIM) as u8;
                    [gray, gray, gray, 255]
                } else {
                    let srgb_pos = hdr_primaries
                        .to_srgb_linear(hp.hdr_primaries_rgb)
                        .map(|c| c.max(0.0));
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
                let hp = eval.eval_pixel(i, rgb);
                let l2 = hp.hdr_lin_lum.log2();
                let is_hdr = l2 > HDR_EPS_LOG2;
                let excess = wide_gamut_excess(hp.hdr_primaries_rgb, hdr_primaries);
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
        // ColorScaleAll: unchanged pixel (gain = 0) stays pure neutral grayscale (alpha = 0)
        let out = render(&img, ViewMode::OverlayColorScaleAll, 2.0);
        let p = out.get_pixel(0, 0).0;
        assert_eq!(
            p[0], p[1],
            "ColorScaleAll: unchanged pixel must be neutral gray: {p:?}"
        );
        assert_eq!(
            p[1], p[2],
            "ColorScaleAll: unchanged pixel must be neutral gray: {p:?}"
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

    #[test]
    fn sdr_view_color_manages_prophoto_rgb() {
        let base = RgbImage::from_pixel(1, 1, Rgb([128, 128, 128]));
        let img = LoadedImage {
            path: "t".into(),
            format: "JPEG".into(),
            file_bytes: 0,
            color_space: Some("ProPhoto RGB (ICC)".into()),
            alt_color_space: None,
            base,
            gain_map: None,
            gain_map_bytes: None,
            metadata: None,
            raw_meta: vec![],
            iso21496_raw: None,
        };
        let out = render(&img, ViewMode::Sdr, 0.0);
        let p = out.get_pixel(0, 0).0;
        // ProPhoto gamma 1.8 mid-gray (128/255) has linear Y ~ 0.289 -> sRGB ~ 146 (neutral).
        assert!(
            (p[0] as i32 - 146).abs() <= 2,
            "ProPhoto gray -> sRGB: {p:?}"
        );
        assert!((p[0] as i32 - p[1] as i32).abs() <= 1);
        assert!((p[1] as i32 - p[2] as i32).abs() <= 1);
    }
}
