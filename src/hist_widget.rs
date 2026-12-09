//! Custom egui widget: a 256-bin histogram with logarithmic y scale. Below
//! the plot, an optional narrow strip marks the axis range up to a given value
//! (e.g. the SDR part, up to SDR white, in the HDR histogram); the scale labels
//! sit underneath that strip.

use egui::{Align2, Color32, CornerRadius, FontId, Pos2, Rect, Sense, Ui, Vec2};

/// Semantic unit of a histogram's x-axis, used for precise hover tooltips.
#[derive(Clone, Copy, Debug)]
pub enum HistKind {
    SdrLuma,
    HdrLog2,
    GainSample { gmin: f32, gmax: f32 },
}

/// Color of the strip marking the SDR range below the HDR histogram.
fn strip_color() -> Color32 {
    Color32::from_rgba_unmultiplied(90, 150, 255, 130)
}

#[allow(clippy::too_many_arguments)]
pub fn histogram(
    ui: &mut Ui,
    title: &str,
    hist: &[u32; 256],
    axis_min: f32,
    axis_max: f32,
    x_min_label: &str,
    x_max_label: &str,
    color: Color32,
    strip_below: Option<f32>,
    // Optional axis value (e.g. the hovered/pinned pixel's luminance) to mark
    // with a vertical line across the plot.
    marker: Option<f32>,
    kind: HistKind,
    lang: crate::i18n::Lang,
) {
    let size = Vec2::new(ui.available_width().max(220.0), 118.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), Color32::from_gray(28));

    // Asymmetric margins: room for the title on top, and below the plot for
    // the marker strip plus the scale labels.
    let top_pad = 18.0;
    let strip_h = 5.0;
    let strip_gap = 3.0;
    let label_h = 12.0;
    let bottom_pad = strip_gap + strip_h + 3.0 + label_h;
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 8.0, rect.top() + top_pad),
        Pos2::new(rect.right() - 8.0, rect.bottom() - bottom_pad),
    );

    p.text(
        rect.left_top() + Vec2::new(6.0, 4.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(12.0),
        Color32::LIGHT_GRAY,
    );
    let max = *hist.iter().max().unwrap_or(&0);
    if max == 0 {
        p.text(
            rect.center(),
            Align2::CENTER_CENTER,
            crate::i18n::strings(lang).hist_no_data,
            FontId::proportional(12.0),
            Color32::GRAY,
        );
    } else {
        let log_max = ((1 + max) as f32).ln();
        let bw = inner.width() / 256.0;
        for (i, &c) in hist.iter().enumerate() {
            if c == 0 {
                continue;
            }
            let h = inner.height() * (((1 + c) as f32).ln()) / log_max;
            let x0 = inner.left() + i as f32 * bw;
            let bar = Rect::from_min_size(
                Pos2::new(x0, inner.bottom() - h),
                Vec2::new(bw.max(1.0), h.max(0.5)),
            );
            p.rect_filled(bar, CornerRadius::ZERO, color);
        }
    }

    let span = (axis_max - axis_min).max(1e-6);
    // Vertical marker for the hovered pixel's value.
    if let Some(v) = marker {
        let fx = ((v - axis_min) / span).clamp(0.0, 1.0);
        let x = inner.left() + fx * inner.width();
        p.line_segment(
            [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
            egui::Stroke::new(1.5, Color32::from_rgb(255, 255, 160)),
        );
    }

    // Narrow strip under the plot: from the left edge up to `strip_below`
    // (e.g. 0 = SDR white in the HDR histogram's log2 axis), plus a subtle
    // divider line at the SDR/HDR boundary.
    let strip_top = inner.bottom() + strip_gap;
    let label_y = strip_top + strip_h + 3.0;
    if let Some(v) = strip_below {
        let fx = ((v - axis_min) / span).clamp(0.0, 1.0);
        let x = inner.left() + fx * inner.width();
        p.rect_filled(
            Rect::from_min_size(
                Pos2::new(inner.left(), strip_top),
                Vec2::new(x - inner.left(), strip_h),
            ),
            CornerRadius::ZERO,
            strip_color(),
        );
        if fx > 0.02 && fx < 0.98 {
            p.line_segment(
                [Pos2::new(x, inner.top()), Pos2::new(x, strip_top + strip_h)],
                egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(120, 175, 255, 160)),
            );
            // Label the SDR-white boundary when clear of the left/right labels.
            if x - inner.left() > 54.0 && inner.right() - x > 62.0 {
                p.text(
                    Pos2::new(x, label_y),
                    Align2::CENTER_TOP,
                    "0 (SDR)",
                    FontId::proportional(10.0),
                    Color32::from_rgb(120, 175, 255),
                );
            }
        }
    }

    // Scale labels below the strip, clear of the diagram.
    p.text(
        Pos2::new(inner.left(), label_y),
        Align2::LEFT_TOP,
        x_min_label,
        FontId::proportional(10.0),
        Color32::GRAY,
    );
    p.text(
        Pos2::new(inner.right(), label_y),
        Align2::RIGHT_TOP,
        x_max_label,
        FontId::proportional(10.0),
        Color32::GRAY,
    );

    // Interactive bin hover hairline + precise measurement tooltip.
    if max > 0 {
        if let Some(pos) = resp.hover_pos() {
            if inner.contains(pos) {
                let fx = ((pos.x - inner.left()) / inner.width()).clamp(0.0, 1.0);
                let bin = ((fx * 255.0).round() as usize).min(255);
                let count = hist[bin];
                let total: u64 = hist.iter().map(|&c| c as u64).sum();
                let pct = if total > 0 {
                    count as f64 / total as f64 * 100.0
                } else {
                    0.0
                };
                let hx = inner.left() + (bin as f32 / 255.0) * inner.width();
                p.line_segment(
                    [Pos2::new(hx, inner.top()), Pos2::new(hx, inner.bottom())],
                    egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(230, 230, 230, 150)),
                );
                let val_text = match kind {
                    HistKind::SdrLuma => format!("Luma {bin} / 255"),
                    HistKind::HdrLog2 => {
                        let ev = axis_min + (bin as f32 / 255.0) * span;
                        let nits = crate::gainmap::nits(ev);
                        format!("{ev:+.2} EV ≈ {nits:.0} cd/m²")
                    }
                    HistKind::GainSample { gmin, gmax } => {
                        let ev = gmin + (bin as f32 / 255.0) * (gmax - gmin);
                        format!("Sample {bin} / 255 ({ev:+.2} EV)")
                    }
                };
                let tip = format!("{val_text}  |  {count} px ({pct:.2} %)");
                resp.on_hover_text(egui::RichText::new(tip).monospace());
            }
        }
    }
}

/// Paint the 64-step overlay colormap gradient inside `bar`.
fn paint_colormap_bar(p: &egui::Painter, bar: Rect, diverging: bool) {
    let n = 64;
    for i in 0..n {
        let t = i as f32 / (n - 1) as f32;
        let c = if diverging {
            crate::render::colormap_diverging(t * 2.0 - 1.0)
        } else {
            crate::render::colormap(t)
        };
        let x0 = bar.left() + i as f32 * bar.width() / n as f32;
        let x1 = bar.left() + (i + 1) as f32 * bar.width() / n as f32;
        p.rect_filled(
            Rect::from_min_max(Pos2::new(x0, bar.top()), Pos2::new(x1, bar.bottom())),
            CornerRadius::ZERO,
            Color32::from_rgb(c[0], c[1], c[2]),
        );
    }
}

/// Floating color-scale legend painted in the bottom-right corner of `panel_rect`
/// on the foreground layer so it always stays visible in front of the image.
pub fn color_scale_overlay(
    ctx: &egui::Context,
    panel_rect: Rect,
    title: &str,
    min_label: &str,
    max_label: &str,
    diverging: bool,
) {
    let compact = panel_rect.width() < 520.0;
    let margin = if compact { 8.0 } else { 16.0 };
    let pad = if compact { 6.0 } else { 8.0 };
    let title_h = 14.0;
    let bar_h = 10.0;
    let label_h = 12.0;
    let card_w = if compact {
        (panel_rect.width() - margin * 2.0).clamp(160.0, 230.0)
    } else {
        (panel_rect.width() - margin * 2.0).clamp(220.0, 340.0)
    };
    let card_h = pad + title_h + 4.0 + bar_h + 4.0 + label_h + pad;
    let card = Rect::from_min_size(
        Pos2::new(
            (panel_rect.right() - margin - card_w).max(panel_rect.left() + 4.0),
            (panel_rect.bottom() - margin - card_h).max(panel_rect.top() + 4.0),
        ),
        Vec2::new(card_w, card_h),
    );
    let layer = egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("color_scale_overlay"),
    );
    let p = ctx.layer_painter(layer).with_clip_rect(panel_rect);
    p.rect(
        card,
        CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(20, 20, 24, 215),
        egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
        egui::StrokeKind::Inside,
    );
    let inner_left = card.left() + pad;
    let inner_right = card.right() - pad;
    let title_y = card.top() + pad;
    p.text(
        Pos2::new(inner_left, title_y),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(11.0),
        Color32::from_gray(230),
    );
    let bar_top = title_y + title_h + 4.0;
    let bar = Rect::from_min_max(
        Pos2::new(inner_left, bar_top),
        Pos2::new(inner_right, bar_top + bar_h),
    );
    paint_colormap_bar(&p, bar, diverging);
    let label_y = bar.bottom() + 4.0;
    p.text(
        Pos2::new(inner_left, label_y),
        Align2::LEFT_TOP,
        min_label,
        FontId::proportional(10.0),
        Color32::from_gray(215),
    );
    if diverging {
        p.text(
            Pos2::new(bar.center().x, label_y),
            Align2::CENTER_TOP,
            "0 EV",
            FontId::proportional(10.0),
            Color32::from_gray(180),
        );
    }
    p.text(
        Pos2::new(inner_right, label_y),
        Align2::RIGHT_TOP,
        max_label,
        FontId::proportional(10.0),
        Color32::from_gray(215),
    );
}

/// Floating 3-class legend for `ViewMode::OverlayHdrAndGamut` painted in the
/// bottom-right corner of `panel_rect` on the foreground layer.
pub fn hdr_gamut_legend_overlay(
    ctx: &egui::Context,
    panel_rect: Rect,
    primaries: crate::colorspace::ColorPrimaries,
    lang: crate::i18n::Lang,
) {
    use crate::render::{CLASS_GAMUT_ONLY_COLOR, CLASS_HDR_AND_GAMUT_COLOR, CLASS_HDR_ONLY_COLOR};
    let s = crate::i18n::strings(lang);

    let wg_name = if primaries == crate::colorspace::ColorPrimaries::Srgb {
        s.legend_3class_wg_generic.to_string()
    } else {
        format!(
            "{} ({})",
            s.legend_3class_wg_only_prefix,
            primaries.short_label()
        )
    };
    let rows: [([u8; 3], String); 3] = [
        (CLASS_HDR_ONLY_COLOR, s.legend_3class_hdr_only.to_string()),
        (CLASS_GAMUT_ONLY_COLOR, wg_name),
        (CLASS_HDR_AND_GAMUT_COLOR, s.legend_3class_both.to_string()),
    ];

    let compact = panel_rect.width() < 520.0;
    let margin = if compact { 8.0 } else { 16.0 };
    let pad = if compact { 6.0 } else { 8.0 };
    let title_h = 14.0;
    let row_h = 15.0;
    let card_w = if compact {
        (panel_rect.width() - margin * 2.0).clamp(165.0, 215.0)
    } else {
        (panel_rect.width() - margin * 2.0).clamp(200.0, 250.0)
    };
    let card_h = pad + title_h + 5.0 + row_h * rows.len() as f32 + pad;
    let card = Rect::from_min_size(
        Pos2::new(
            (panel_rect.right() - margin - card_w).max(panel_rect.left() + 4.0),
            (panel_rect.bottom() - margin - card_h).max(panel_rect.top() + 4.0),
        ),
        Vec2::new(card_w, card_h),
    );
    let layer = egui::LayerId::new(
        egui::Order::Foreground,
        egui::Id::unique("hdr_gamut_legend_overlay"),
    );
    let p = ctx.layer_painter(layer).with_clip_rect(panel_rect);
    p.rect(
        card,
        CornerRadius::same(6),
        Color32::from_rgba_unmultiplied(20, 20, 24, 215),
        egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 45)),
        egui::StrokeKind::Inside,
    );
    let x0 = card.left() + pad;
    let y0 = card.top() + pad;
    p.text(
        Pos2::new(x0, y0),
        Align2::LEFT_TOP,
        "HDR vs. Wide Gamut",
        FontId::proportional(11.0),
        Color32::from_gray(230),
    );
    for (idx, (rgb, label)) in rows.iter().enumerate() {
        let ry = y0 + title_h + 6.0 + idx as f32 * row_h;
        let swatch = Rect::from_min_size(Pos2::new(x0, ry + 1.5), Vec2::new(10.0, 10.0));
        p.rect_filled(
            swatch,
            CornerRadius::same(2),
            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
        );
        p.text(
            Pos2::new(x0 + 16.0, ry),
            Align2::LEFT_TOP,
            label,
            FontId::proportional(10.5),
            Color32::from_gray(220),
        );
    }
}

/// CIE 1931 2-degree spectral locus boundary (380 nm .. 700 nm).
const CIE_SPECTRAL_LOCUS: &[[f32; 2]] = &[
    [0.1741, 0.0050],
    [0.1738, 0.0049],
    [0.1714, 0.0051],
    [0.1644, 0.0109],
    [0.1566, 0.0177],
    [0.1440, 0.0297],
    [0.1241, 0.0578],
    [0.0913, 0.1327],
    [0.0454, 0.2950],
    [0.0082, 0.5384],
    [0.0139, 0.7502],
    [0.0743, 0.8338],
    [0.1547, 0.8059],
    [0.2296, 0.7543],
    [0.3016, 0.6923],
    [0.3731, 0.6245],
    [0.4441, 0.5547],
    [0.5125, 0.4866],
    [0.5752, 0.4242],
    [0.6270, 0.3725],
    [0.6658, 0.3340],
    [0.6915, 0.3083],
    [0.7079, 0.2920],
    [0.7219, 0.2781],
    [0.7300, 0.2700],
    [0.7347, 0.2653],
];

/// CIE 1931 `(x, y)` chromaticity diagram showing the spectral locus horseshoe,
/// pixel density heatmap, sRGB & Display P3 triangles, D65 white point, and
/// live hover marker (with SDR -> HDR shift arrow when they differ).
pub fn cie_chromaticity_diagram(
    ui: &mut Ui,
    grid: &[u32],
    primaries: crate::colorspace::ColorPrimaries,
    base_marker: Option<[f32; 2]>,
    hdr_marker: Option<[f32; 2]>,
    lang: crate::i18n::Lang,
) {
    use crate::analyze::{CIE_GRID_SIZE, CIE_X_MAX, CIE_Y_MAX};
    use crate::colorspace::{
        cie_xy_to_srgb_approx, ColorPrimaries, ADOBE_RGB_PRIMARIES_XY, BT2020_PRIMARIES_XY,
        D65_WHITE_XY, P3_PRIMARIES_XY, PROPHOTO_PRIMARIES_XY, SRGB_PRIMARIES_XY,
    };

    let avail_w = ui.available_width().max(220.0);
    let total_h = 228.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(avail_w, total_h), Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, CornerRadius::same(4), Color32::from_gray(28));

    p.text(
        rect.left_top() + Vec2::new(6.0, 4.0),
        Align2::LEFT_TOP,
        crate::i18n::strings(lang).cie_title,
        FontId::proportional(12.0),
        Color32::LIGHT_GRAY,
    );

    let top_pad = 22.0;
    let bottom_pad = 16.0;
    let side_pad = 22.0;
    let max_w = (rect.width() - side_pad * 2.0).max(80.0);
    let max_h = (rect.height() - top_pad - bottom_pad).max(80.0);
    let aspect = CIE_X_MAX / CIE_Y_MAX;
    let (plot_w, plot_h) = if max_w / max_h > aspect {
        (max_h * aspect, max_h)
    } else {
        (max_w, max_w / aspect)
    };
    let plot_left = rect.left() + side_pad + (max_w - plot_w) * 0.5;
    let plot_top = rect.top() + top_pad + (max_h - plot_h) * 0.5;
    let plot = Rect::from_min_size(Pos2::new(plot_left, plot_top), Vec2::new(plot_w, plot_h));

    let to_pos = |cx: f32, cy: f32| -> Pos2 {
        Pos2::new(
            plot.left() + (cx / CIE_X_MAX).clamp(0.0, 1.0) * plot.width(),
            plot.bottom() - (cy / CIE_Y_MAX).clamp(0.0, 1.0) * plot.height(),
        )
    };

    // Subtle background grid & axis bounds.
    let grid_stroke = egui::Stroke::new(0.75, Color32::from_gray(44));
    for step in [0.2f32, 0.4, 0.6] {
        p.line_segment([to_pos(step, 0.0), to_pos(step, CIE_Y_MAX)], grid_stroke);
    }
    for step in [0.2f32, 0.4, 0.6, 0.8] {
        p.line_segment([to_pos(0.0, step), to_pos(CIE_X_MAX, step)], grid_stroke);
    }
    p.rect_stroke(
        plot,
        CornerRadius::ZERO,
        egui::Stroke::new(0.75, Color32::from_gray(55)),
        egui::StrokeKind::Inside,
    );

    // Spectral locus horseshoe + closing purple line.
    let locus_pts: Vec<Pos2> = CIE_SPECTRAL_LOCUS
        .iter()
        .map(|&[x, y]| to_pos(x, y))
        .collect();
    let locus_stroke = egui::Stroke::new(1.0, Color32::from_gray(95));
    for w in locus_pts.windows(2) {
        p.line_segment([w[0], w[1]], locus_stroke);
    }
    if let (Some(&first), Some(&last)) = (locus_pts.first(), locus_pts.last()) {
        p.line_segment([last, first], locus_stroke);
    }

    // 2D pixel chromaticity density heatmap (log-scaled).
    let max_count = grid.iter().copied().max().unwrap_or(0);
    if max_count > 0 && grid.len() == CIE_GRID_SIZE * CIE_GRID_SIZE {
        let log_max = ((1 + max_count) as f32).ln().max(1e-6);
        let cell_w = (plot.width() / CIE_GRID_SIZE as f32).max(2.0);
        let cell_h = (plot.height() / CIE_GRID_SIZE as f32).max(2.0);
        for gy in 0..CIE_GRID_SIZE {
            let cy = gy as f32 / (CIE_GRID_SIZE - 1) as f32 * CIE_Y_MAX;
            for gx in 0..CIE_GRID_SIZE {
                let c = grid[gy * CIE_GRID_SIZE + gx];
                if c == 0 {
                    continue;
                }
                let cx = gx as f32 / (CIE_GRID_SIZE - 1) as f32 * CIE_X_MAX;
                let rgb = cie_xy_to_srgb_approx(cx, cy);
                let density = ((1 + c) as f32).ln() / log_max;
                let alpha = (70.0 + 185.0 * density).clamp(0.0, 255.0) as u8;
                let center = to_pos(cx, cy);
                let cell = Rect::from_center_size(center, Vec2::new(cell_w, cell_h));
                p.rect_filled(
                    cell,
                    CornerRadius::ZERO,
                    Color32::from_rgba_unmultiplied(rgb[0], rgb[1], rgb[2], alpha),
                );
            }
        }
    }

    // Helper to draw a gamut triangle.
    let draw_triangle = |verts: [[f32; 2]; 3], stroke: egui::Stroke| {
        let pts = [
            to_pos(verts[0][0], verts[0][1]),
            to_pos(verts[1][0], verts[1][1]),
            to_pos(verts[2][0], verts[2][1]),
        ];
        p.line_segment([pts[0], pts[1]], stroke);
        p.line_segment([pts[1], pts[2]], stroke);
        p.line_segment([pts[2], pts[0]], stroke);
    };

    match primaries {
        ColorPrimaries::Bt2020 => draw_triangle(
            BT2020_PRIMARIES_XY,
            egui::Stroke::new(1.2, Color32::from_rgb(190, 140, 255)),
        ),
        ColorPrimaries::AdobeRgb => draw_triangle(
            ADOBE_RGB_PRIMARIES_XY,
            egui::Stroke::new(1.3, Color32::from_rgb(120, 230, 120)),
        ),
        ColorPrimaries::ProPhotoRgb => draw_triangle(
            PROPHOTO_PRIMARIES_XY,
            egui::Stroke::new(1.2, Color32::from_rgb(255, 175, 90)),
        ),
        ColorPrimaries::Srgb | ColorPrimaries::DisplayP3 => {}
    }
    draw_triangle(
        P3_PRIMARIES_XY,
        egui::Stroke::new(1.3, Color32::from_rgb(0, 220, 230)),
    );
    draw_triangle(
        SRGB_PRIMARIES_XY,
        egui::Stroke::new(1.3, Color32::from_rgba_unmultiplied(240, 240, 245, 225)),
    );

    // D65 white point crosshair.
    let wp = to_pos(D65_WHITE_XY[0], D65_WHITE_XY[1]);
    let wp_stroke = egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(220, 220, 220, 180));
    p.line_segment(
        [Pos2::new(wp.x - 3.5, wp.y), Pos2::new(wp.x + 3.5, wp.y)],
        wp_stroke,
    );
    p.line_segment(
        [Pos2::new(wp.x, wp.y - 3.5), Pos2::new(wp.x, wp.y + 3.5)],
        wp_stroke,
    );

    // Live hover pixel marker (+ SDR -> HDR vector when shifted by a 3-channel gain map).
    if let Some([hx, hy]) = hdr_marker {
        let hp = to_pos(hx, hy);
        if let Some([bx, by]) = base_marker {
            if (bx - hx).hypot(by - hy) > 0.008 {
                let bp = to_pos(bx, by);
                p.line_segment(
                    [bp, hp],
                    egui::Stroke::new(1.5, Color32::from_rgb(130, 195, 255)),
                );
                p.circle_filled(bp, 2.8, Color32::from_rgb(130, 195, 255));
            }
        }
        p.circle(
            hp,
            4.0,
            Color32::from_rgb(255, 255, 120),
            egui::Stroke::new(1.2, Color32::from_gray(20)),
        );
    }

    // Compact legend in the top-right corner of the plot.
    let lx = rect.right() - 8.0;
    let mut ly = plot.top() + 2.0;
    let legend_items: &[(&str, Color32)] = match primaries {
        ColorPrimaries::Bt2020 => &[
            ("sRGB", Color32::from_gray(235)),
            ("P3", Color32::from_rgb(0, 220, 230)),
            ("BT.2020", Color32::from_rgb(190, 140, 255)),
        ],
        ColorPrimaries::AdobeRgb => &[
            ("sRGB", Color32::from_gray(235)),
            ("P3", Color32::from_rgb(0, 220, 230)),
            ("Adobe RGB", Color32::from_rgb(120, 230, 120)),
        ],
        ColorPrimaries::ProPhotoRgb => &[
            ("sRGB", Color32::from_gray(235)),
            ("P3", Color32::from_rgb(0, 220, 230)),
            ("ProPhoto", Color32::from_rgb(255, 175, 90)),
        ],
        ColorPrimaries::Srgb | ColorPrimaries::DisplayP3 => &[
            ("sRGB", Color32::from_gray(235)),
            ("P3", Color32::from_rgb(0, 220, 230)),
        ],
    };
    for &(lbl, col) in legend_items {
        p.text(
            Pos2::new(lx, ly),
            Align2::RIGHT_TOP,
            lbl,
            FontId::proportional(10.0),
            col,
        );
        ly += 12.0;
    }

    // Axis labels.
    p.text(
        Pos2::new(plot.left(), plot.bottom() + 2.0),
        Align2::LEFT_TOP,
        "x: 0.0",
        FontId::proportional(9.5),
        Color32::GRAY,
    );
    p.text(
        Pos2::new(plot.right(), plot.bottom() + 2.0),
        Align2::RIGHT_TOP,
        "0.8",
        FontId::proportional(9.5),
        Color32::GRAY,
    );
    p.text(
        Pos2::new(plot.left() - 3.0, plot.top()),
        Align2::RIGHT_TOP,
        "y",
        FontId::proportional(9.5),
        Color32::GRAY,
    );

    // Interactive CIE (x, y) hover crosshair + gamut region + bin count tooltip.
    if let Some(pos) = resp.hover_pos() {
        if plot.contains(pos) {
            let cx = ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0) * CIE_X_MAX;
            let cy = ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0) * CIE_Y_MAX;
            let s = crate::i18n::strings(lang);
            let region = if point_in_triangle([cx, cy], SRGB_PRIMARIES_XY) {
                s.cie_in_srgb
            } else if point_in_triangle([cx, cy], P3_PRIMARIES_XY) {
                s.cie_in_p3
            } else if point_in_triangle([cx, cy], BT2020_PRIMARIES_XY) {
                s.cie_in_bt2020
            } else {
                s.cie_outside_gamut
            };
            let gx = ((cx / CIE_X_MAX) * (CIE_GRID_SIZE - 1) as f32)
                .round()
                .clamp(0.0, (CIE_GRID_SIZE - 1) as f32) as usize;
            let gy = ((cy / CIE_Y_MAX) * (CIE_GRID_SIZE - 1) as f32)
                .round()
                .clamp(0.0, (CIE_GRID_SIZE - 1) as f32) as usize;
            let cell_px = grid.get(gy * CIE_GRID_SIZE + gx).copied().unwrap_or(0);
            let ch_stroke =
                egui::Stroke::new(0.85, Color32::from_rgba_unmultiplied(230, 230, 230, 120));
            p.line_segment(
                [
                    Pos2::new(pos.x, plot.top()),
                    Pos2::new(pos.x, plot.bottom()),
                ],
                ch_stroke,
            );
            p.line_segment(
                [
                    Pos2::new(plot.left(), pos.y),
                    Pos2::new(plot.right(), pos.y),
                ],
                ch_stroke,
            );
            let tip = format!("CIE x={cx:.3}, y={cy:.3}  |  {region}  |  {cell_px} px");
            resp.on_hover_text(egui::RichText::new(tip).monospace());
        }
    }
}

/// 2D barycentric point-in-triangle test for CIE `(x, y)` gamut classification.
fn point_in_triangle(p: [f32; 2], tri: [[f32; 2]; 3]) -> bool {
    let cross = |a: [f32; 2], b: [f32; 2], c: [f32; 2]| {
        (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
    };
    let d1 = cross(tri[0], tri[1], p);
    let d2 = cross(tri[1], tri[2], p);
    let d3 = cross(tri[2], tri[0], p);
    let has_neg = d1 < 0.0 || d2 < 0.0 || d3 < 0.0;
    let has_pos = d1 > 0.0 || d2 > 0.0 || d3 > 0.0;
    !(has_neg && has_pos)
}
