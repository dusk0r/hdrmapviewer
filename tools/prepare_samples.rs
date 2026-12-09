//! Anonymizes the user's own Ultra-HDR JPEGs in `samples/ultrahdr/` (losslessly
//! stripping GPS, timestamps, camera MakerNotes, and vendor trailers while
//! preserving Orientation, ICC profile, XMP hdrgm, ISO 21496-1, and MPF offsets),
//! renames them to generic `sample_01.jpg`..`sample_NN.jpg`, builds a compact
//! embedded app sample (`samples/embedded_sample.jpg`, max 1280 px), and derives
//! SDR-JPEG, AVIF, HEIC (4:0:0 monochrome tmap + Apple auxC), and JPEG XL
//! samples via the local `ffmpeg` binary.
//!
//! Usage: `cargo run --bin prepare_samples`

use hdrmapviewer::colorspace::{mat3_mul, ICC_MAGIC, P3_TO_SRGB, SRGB_TO_P3};
use hdrmapviewer::gainmap::{linear_to_srgb, srgb_to_linear};
use hdrmapviewer::iso21496::URN as ISO21496_URN;
use hdrmapviewer::jpeg_segments::{self, APP1, APP2};
use hdrmapviewer::mpf::MPF_MAGIC;
use hdrmapviewer::xmp::XMP_HEADER;
use hdrmapviewer::{exif, heif, iso21496_meta, isobmff, jxl, model, mpf};
use image::imageops::{self, FilterType};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn write_seg(out: &mut Vec<u8>, marker: u8, payload: &[u8]) {
    out.push(0xFF);
    out.push(marker);
    let len = (payload.len() + 2) as u16;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
}

/// Build a minimal APP1 Exif payload containing ONLY `ExifIFD -> ColorSpace = 1 (sRGB)`.
fn minimal_exif_srgb() -> Vec<u8> {
    let mut p = Vec::with_capacity(50);
    p.extend_from_slice(b"Exif\0\0");
    p.extend_from_slice(b"II"); // little-endian
    p.extend_from_slice(&42u16.to_le_bytes());
    p.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
                                              // IFD0 at 8: 1 entry (ExifIFDPointer -> 26)
    p.extend_from_slice(&1u16.to_le_bytes());
    p.extend_from_slice(&0x8769u16.to_le_bytes()); // ExifIFDPointer
    p.extend_from_slice(&4u16.to_le_bytes()); // LONG
    p.extend_from_slice(&1u32.to_le_bytes()); // count 1
    p.extend_from_slice(&26u32.to_le_bytes()); // ExifIFD offset
    p.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
                                              // ExifIFD at 26: 1 entry (ColorSpace = 1 -> sRGB)
    p.extend_from_slice(&1u16.to_le_bytes());
    p.extend_from_slice(&0xA001u16.to_le_bytes()); // ColorSpace
    p.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    p.extend_from_slice(&1u32.to_le_bytes()); // count 1
    p.extend_from_slice(&1u16.to_le_bytes()); // 1 = sRGB
    p.extend_from_slice(&0u16.to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
    p
}

/// Measure what fraction (0..100%) of pixels in a Display-P3 image lie outside
/// the sRGB gamut.
fn p3_out_of_srgb_percent(img: &image::RgbImage) -> f64 {
    let raw = img.as_raw();
    let total = (img.width() as usize) * (img.height() as usize);
    if total == 0 {
        return 0.0;
    }
    let mut out_count = 0usize;
    for px in raw.as_chunks::<3>().0 {
        let p3 = [
            srgb_to_linear(px[0] as f32 / 255.0),
            srgb_to_linear(px[1] as f32 / 255.0),
            srgb_to_linear(px[2] as f32 / 255.0),
        ];
        let srgb = mat3_mul(&P3_TO_SRGB, p3);
        if srgb[0] < -0.005
            || srgb[1] < -0.005
            || srgb[2] < -0.005
            || srgb[0] > 1.005
            || srgb[1] > 1.005
            || srgb[2] > 1.005
        {
            out_count += 1;
        }
    }
    out_count as f64 / total as f64 * 100.0
}

/// Encode paired linear Display-P3 SDR and HDR pixel buffers (`tw * th`) as an
/// sRGB base JPEG + true 3-channel RGB ISO 21496-1 gain map that reconstructs
/// both Display-P3 gamut and HDR headroom (`use_base_colour_space = false`).
fn encode_p3_hdr_as_srgb_3ch_jpeg(
    tw: u32,
    th: u32,
    p3_sdr: &[[f32; 3]],
    p3_hdr: &[[f32; 3]],
    min_hdr_cap: f32,
    p3_icc_chunks: &[Vec<u8>],
) -> Result<Vec<u8>, String> {
    const OFFSET: f32 = 1.0 / 64.0; // ISO 21496-1 standard offset (0.015625)

    let n = (tw as usize) * (th as usize);
    let mut srgb_base_raw = vec![0u8; n * 3];
    let mut log2_gains = vec![[0.0f32; 3]; n];
    let mut min_g = [f32::INFINITY; 3];
    let mut max_g = [f32::NEG_INFINITY; 3];
    let mut chroma_diff_px = 0usize;

    for i in 0..n {
        // Convert Display P3 SDR -> sRGB SDR with gamut clipping, quantize to 8-bit
        let srgb_lin = mat3_mul(&P3_TO_SRGB, p3_sdr[i]);
        let mut srgb_q = [0.0f32; 3];
        for c in 0..3 {
            let u =
                (linear_to_srgb(srgb_lin[c].clamp(0.0, 1.0)).clamp(0.0, 1.0) * 255.0).round() as u8;
            srgb_base_raw[i * 3 + c] = u;
            srgb_q[c] = srgb_to_linear(u as f32 / 255.0);
        }

        // Project the quantized sRGB base back into Display P3 (the alternate color space)
        let p3_from_srgb = mat3_mul(&SRGB_TO_P3, srgb_q);
        let mut g = [0.0f32; 3];
        for c in 0..3 {
            let base_c = p3_from_srgb[c].max(0.0);
            let hdr_c = p3_hdr[i][c].max(0.0);
            let lg = ((hdr_c + OFFSET) / (base_c + OFFSET)).log2();
            g[c] = lg;
            min_g[c] = min_g[c].min(lg);
            max_g[c] = max_g[c].max(lg);
        }
        let spread = g[0].max(g[1]).max(g[2]) - g[0].min(g[1]).min(g[2]);
        if spread > 0.05 {
            chroma_diff_px += 1;
        }
        log2_gains[i] = g;
    }

    for c in 0..3 {
        if (max_g[c] - min_g[c]) < 1e-4 {
            max_g[c] = min_g[c] + 1.0;
        }
    }

    // Encode 3-channel RGB gain map to 8-bit RGB
    let mut gm_rgb_raw = vec![0u8; n * 3];
    for i in 0..n {
        for c in 0..3 {
            let t = ((log2_gains[i][c] - min_g[c]) / (max_g[c] - min_g[c])).clamp(0.0, 1.0);
            gm_rgb_raw[i * 3 + c] = (t * 255.0).round() as u8;
        }
    }

    println!(
        "3-Kanal Gain Map: {}x{} px | GainMapMin=[{:.3}, {:.3}, {:.3}] | GainMapMax=[{:.3}, {:.3}, {:.3}] | Kanal-Abweichung >0.05 EV: {:.2}%",
        tw,
        th,
        min_g[0],
        min_g[1],
        min_g[2],
        max_g[0],
        max_g[1],
        max_g[2],
        chroma_diff_px as f64 / n as f64 * 100.0
    );

    let mut base_jpg = Vec::new();
    let mut base_enc = jpeg_encoder::Encoder::new(&mut base_jpg, 94);
    base_enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    base_enc
        .encode(
            &srgb_base_raw,
            tw as u16,
            th as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| format!("sRGB-Basis-JPEG Encode: {e}"))?;

    let mut gm_jpg_raw = Vec::new();
    let mut gm_enc = jpeg_encoder::Encoder::new(&mut gm_jpg_raw, 94);
    gm_enc.set_sampling_factor(jpeg_encoder::SamplingFactor::F_1_1);
    gm_enc
        .encode(
            &gm_rgb_raw,
            tw as u16,
            th as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| format!("RGB-Gain-Map-JPEG Encode: {e}"))?;

    let hdr_cap = min_hdr_cap.max(max_g[0].max(max_g[1]).max(max_g[2]));
    let iso_c2 = iso21496_meta::write_annex_c2_rgb(
        [min_g[0] as f64, min_g[1] as f64, min_g[2] as f64],
        [max_g[0] as f64, max_g[1] as f64, max_g[2] as f64],
        [1.0, 1.0, 1.0],
        [OFFSET as f64; 3],
        [OFFSET as f64; 3],
        0.0,
        hdr_cap as f64,
        false, // alternate colour space = Display P3 (carried on gain-map JPEG ICC)
    );
    let mut iso_app2 = ISO21496_URN.to_vec();
    iso_app2.push(0);
    iso_app2.extend_from_slice(&iso_c2);

    let gm_xmp_xml = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:HDRCapacityMin="0.000000" hdrgm:HDRCapacityMax="{hdr_cap:.6}" hdrgm:BaseRenditionIsHDR="False"><hdrgm:GainMapMin><rdf:Seq><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li></rdf:Seq></hdrgm:GainMapMin><hdrgm:GainMapMax><rdf:Seq><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li><rdf:li>{:.6}</rdf:li></rdf:Seq></hdrgm:GainMapMax><hdrgm:Gamma><rdf:Seq><rdf:li>1.000000</rdf:li><rdf:li>1.000000</rdf:li><rdf:li>1.000000</rdf:li></rdf:Seq></hdrgm:Gamma><hdrgm:OffsetSDR><rdf:Seq><rdf:li>{OFFSET:.6}</rdf:li><rdf:li>{OFFSET:.6}</rdf:li><rdf:li>{OFFSET:.6}</rdf:li></rdf:Seq></hdrgm:OffsetSDR><hdrgm:OffsetHDR><rdf:Seq><rdf:li>{OFFSET:.6}</rdf:li><rdf:li>{OFFSET:.6}</rdf:li><rdf:li>{OFFSET:.6}</rdf:li></rdf:Seq></hdrgm:OffsetHDR></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        min_g[0], min_g[1], min_g[2], max_g[0], max_g[1], max_g[2]
    );
    let mut gm_xmp_payload = XMP_HEADER.to_vec();
    gm_xmp_payload.extend_from_slice(gm_xmp_xml.as_bytes());

    let gm_body = extract_jpeg_body(&gm_jpg_raw)?;
    let mut gm_jpg = vec![0xFF, 0xD8];
    // Carry Display P3 ICC on the gain-map JPEG to signal the alternate color space.
    for icc in p3_icc_chunks {
        write_seg(&mut gm_jpg, APP2, icc);
    }
    write_seg(&mut gm_jpg, APP1, &gm_xmp_payload);
    write_seg(&mut gm_jpg, APP2, &iso_app2);
    gm_jpg.extend_from_slice(gm_body);

    let primary_xmp_xml = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{}"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        gm_jpg.len()
    );
    let mut primary_xmp_payload = XMP_HEADER.to_vec();
    primary_xmp_payload.extend_from_slice(primary_xmp_xml.as_bytes());

    let srgb_exif = minimal_exif_srgb();
    let base_body = extract_jpeg_body(&base_jpg)?;

    let assemble = |mpf_payload: &[u8]| -> (Vec<u8>, usize, usize) {
        let mut out = vec![0xFF, 0xD8];
        write_seg(&mut out, APP1, &srgb_exif);
        write_seg(&mut out, APP1, &primary_xmp_payload);
        write_seg(&mut out, APP2, &iso_app2);
        let mpf_tiff_start = out.len() + 4 + MPF_MAGIC.len();
        write_seg(&mut out, APP2, mpf_payload);
        out.extend_from_slice(base_body);
        let primary_size = out.len();
        out.extend_from_slice(&gm_jpg);
        (out, primary_size, mpf_tiff_start)
    };

    let (_, primary_size, mpf_tiff_start) = assemble(&build_mpf(0, 0, 0));
    let gm_off = (primary_size - mpf_tiff_start) as u32;
    let (out, _, _) = assemble(&build_mpf(primary_size as u32, gm_jpg.len() as u32, gm_off));
    Ok(out)
}

/// Convert a Display-P3 Ultra-HDR image into an sRGB base JPEG paired with a
/// true 3-channel RGB ISO 21496-1 gain map that reconstructs both Display-P3
/// gamut and HDR headroom (`use_base_colour_space = false`).
fn build_p3_from_srgb_3ch_jpeg(
    img: &model::LoadedImage,
    p3_icc_chunks: &[Vec<u8>],
    max_edge: u32,
) -> Result<Vec<u8>, String> {
    let meta = img.metadata.as_ref().ok_or("Metadaten fehlen")?;
    let gm = img.gain_map.as_ref().ok_or("Gain Map fehlt")?;

    let (bw, bh) = img.base.dimensions();
    let scale = (max_edge as f32 / bw.max(bh) as f32).min(1.0);
    let tw = ((bw as f32 * scale).round() as u32).max(16) & !1;
    let th = ((bh as f32 * scale).round() as u32).max(16) & !1;

    let p3_base_img = imageops::resize(&img.base, tw, th, FilterType::CatmullRom);
    let gm_full = image::GrayImage::from_raw(
        gm.width,
        gm.height,
        gm.samples
            .iter()
            .map(|&s| (s.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect(),
    )
    .ok_or("ungültige Gain-Map-Grösse")?;
    let gm_resized = imageops::resize(&gm_full, tw, th, FilterType::Triangle);

    let n = (tw as usize) * (th as usize);
    let mut p3_sdr = vec![[0.0f32; 3]; n];
    let mut p3_hdr = vec![[0.0f32; 3]; n];

    let p3_raw = p3_base_img.as_raw();
    let gm_raw = gm_resized.as_raw();
    for i in 0..n {
        let sdr = [
            srgb_to_linear(p3_raw[i * 3] as f32 / 255.0),
            srgb_to_linear(p3_raw[i * 3 + 1] as f32 / 255.0),
            srgb_to_linear(p3_raw[i * 3 + 2] as f32 / 255.0),
        ];
        let orig_gain = 2f32.powf(meta.log2_gain(gm_raw[i] as f32 / 255.0));
        p3_sdr[i] = sdr;
        p3_hdr[i] = [sdr[0] * orig_gain, sdr[1] * orig_gain, sdr[2] * orig_gain];
    }

    encode_p3_hdr_as_srgb_3ch_jpeg(
        tw,
        th,
        &p3_sdr,
        &p3_hdr,
        meta.hdr_capacity_max,
        p3_icc_chunks,
    )
}

/// Convert HSV `(h in [0, 1], s in [0, 1], v in [0, 1])` to linear RGB.
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let h6 = (h.rem_euclid(1.0)) * 6.0;
    let sector = h6.floor() as i32;
    let f = h6 - sector as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match sector.rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

/// Generate a synthetic 1280x720 3-channel Ultra-HDR Wide-Gamut test chart
/// (`sRGB base -> Display P3 + HDR`) exercising all 4 classes:
/// - Row 1: 6 side-by-side sRGB (left) vs. pure Display-P3 (right) SDR patches
/// - Row 2 left: smooth Display-P3 saturation/hue sweep (fills the P3 CIE triangle)
/// - Row 2 right: neutral sRGB HDR brightness ramp (0..+2.3 EV, HDR only)
/// - Row 3: 6 Display-P3 HDR bars (+2.3 EV, simultaneously HDR + Wide Gamut)
fn build_wide_gamut_chart_3ch_jpeg(p3_icc_chunks: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let tw = 1280u32;
    let th = 720u32;
    let n = (tw as usize) * (th as usize);
    let bg = [0.020f32, 0.020, 0.024]; // calm dark neutral background (in sRGB)
    let mut p3_sdr = vec![bg; n];
    let mut p3_hdr = vec![bg; n];

    // 6 vivid hues in Display P3 linear (Red, Orange, Yellow, Green, Cyan, Magenta)
    let swatches: [[f32; 3]; 6] = [
        [1.0, 0.0, 0.0],
        [1.0, 0.45, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 1.0, 0.85],
        [1.0, 0.0, 0.85],
    ];

    let margin_x = 40u32;
    let usable_w = tw - 2 * margin_x; // 1200 px
    let gap = 16u32;

    // Row 1 (y: 36..228): 6 split patches — left half pure sRGB, right half pure Display P3 (SDR only)
    let swatch_w = (usable_w - 5 * gap) / 6; // 186 px
    for (idx, &p3_col) in swatches.iter().enumerate() {
        let x0 = margin_x + idx as u32 * (swatch_w + gap);
        let mid = x0 + swatch_w / 2;
        let x1 = x0 + swatch_w;
        // Exact sRGB equivalent converted into P3 linear -> stays strictly inside sRGB!
        let srgb_in_p3 = mat3_mul(&SRGB_TO_P3, p3_col);
        for y in 36..228 {
            for x in x0..x1 {
                let i = (y * tw + x) as usize;
                let col = if x < mid { srgb_in_p3 } else { p3_col };
                p3_sdr[i] = col;
                p3_hdr[i] = col;
            }
        }
    }

    // Row 2 left (x: 40..624, y: 264..456): smooth Display-P3 hue/saturation sweep (SDR)
    let r2_mid = margin_x + (usable_w - gap) / 2;
    for y in 264..456 {
        let v_hue = (y - 264) as f32 / (456 - 264) as f32;
        for x in margin_x..r2_mid {
            let sat = (x - margin_x) as f32 / (r2_mid - margin_x) as f32;
            let col = hsv_to_rgb(v_hue, sat, 0.85);
            let i = (y * tw + x) as usize;
            p3_sdr[i] = col;
            p3_hdr[i] = col;
        }
    }

    // Row 2 right (x: 640..1240, y: 264..456): neutral HDR ramp (0..+2.3 EV, strictly inside sRGB)
    let r2_r0 = r2_mid + gap;
    let r2_r1 = tw - margin_x;
    for y in 264..456 {
        for x in r2_r0..r2_r1 {
            let t = (x - r2_r0) as f32 / (r2_r1 - r2_r0) as f32;
            let sdr_v = 0.25 + 0.75 * t.min(0.4) / 0.4; // ramps to SDR white by 40%
            let ev = if t <= 0.35 {
                0.0
            } else {
                ((t - 0.35) / 0.65) * 2.3
            };
            let hdr_v = sdr_v * 2f32.powf(ev);
            let i = (y * tw + x) as usize;
            p3_sdr[i] = [sdr_v, sdr_v, sdr_v];
            p3_hdr[i] = [hdr_v, hdr_v, hdr_v];
        }
    }

    // Row 3 (y: 492..684): 6 Display-P3 + HDR bars (gain ramps left->right from +1.2 to +2.3 EV)
    for (idx, &p3_col) in swatches.iter().enumerate() {
        let x0 = margin_x + idx as u32 * (swatch_w + gap);
        let x1 = x0 + swatch_w;
        for y in 492..684 {
            let ty = (y - 492) as f32 / (684 - 492) as f32;
            let ev = 2.25 - 0.45 * ty; // bright enough so even pure P3 red exceeds SDR white
            let mult = 2f32.powf(ev);
            for x in x0..x1 {
                let i = (y * tw + x) as usize;
                p3_sdr[i] = p3_col;
                p3_hdr[i] = [p3_col[0] * mult, p3_col[1] * mult, p3_col[2] * mult];
            }
        }
    }

    encode_p3_hdr_as_srgb_3ch_jpeg(tw, th, &p3_sdr, &p3_hdr, 2.3, p3_icc_chunks)
}

/// Build a minimal APP1 Exif payload containing ONLY the Orientation tag (0x0112).
fn minimal_exif_orientation(orient: u16) -> Vec<u8> {
    let mut p = Vec::with_capacity(32);
    p.extend_from_slice(b"Exif\0\0");
    p.extend_from_slice(b"II"); // little-endian
    p.extend_from_slice(&42u16.to_le_bytes());
    p.extend_from_slice(&8u32.to_le_bytes()); // IFD0 offset
    p.extend_from_slice(&1u16.to_le_bytes()); // 1 entry
    p.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
    p.extend_from_slice(&3u16.to_le_bytes()); // SHORT
    p.extend_from_slice(&1u32.to_le_bytes()); // count 1
    p.extend_from_slice(&orient.to_le_bytes());
    p.extend_from_slice(&0u16.to_le_bytes());
    p.extend_from_slice(&0u32.to_le_bytes()); // next IFD = 0
    p
}

/// Build a 2-image APP2 MPF payload (primary + secondary gain-map JPEG).
fn build_mpf(primary_size: u32, gm_size: u32, gm_offset_from_tiff: u32) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"II");
    tiff.extend_from_slice(&42u16.to_le_bytes());
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&3u16.to_le_bytes()); // 3 tags

    // Tag 0xB000 MPFVersion = "0100"
    tiff.extend_from_slice(&0xB000u16.to_le_bytes());
    tiff.extend_from_slice(&7u16.to_le_bytes());
    tiff.extend_from_slice(&4u32.to_le_bytes());
    tiff.extend_from_slice(b"0100");

    // Tag 0xB001 NumberOfImages = 2
    tiff.extend_from_slice(&0xB001u16.to_le_bytes());
    tiff.extend_from_slice(&4u16.to_le_bytes());
    tiff.extend_from_slice(&1u32.to_le_bytes());
    tiff.extend_from_slice(&2u32.to_le_bytes());

    // Tag 0xB002 MPEntry: 2 * 16 = 32 bytes at offset 50
    let entries_off = 8u32 + 2 + 3 * 12 + 4;
    tiff.extend_from_slice(&0xB002u16.to_le_bytes());
    tiff.extend_from_slice(&7u16.to_le_bytes());
    tiff.extend_from_slice(&32u32.to_le_bytes());
    tiff.extend_from_slice(&entries_off.to_le_bytes());

    tiff.extend_from_slice(&0u32.to_le_bytes()); // next IFD

    // Entry 0: primary
    tiff.extend_from_slice(&0x0003_0000u32.to_le_bytes());
    tiff.extend_from_slice(&primary_size.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    // Entry 1: gain map
    tiff.extend_from_slice(&0x0000_0000u32.to_le_bytes());
    tiff.extend_from_slice(&gm_size.to_le_bytes());
    tiff.extend_from_slice(&gm_offset_from_tiff.to_le_bytes());
    tiff.extend_from_slice(&0u32.to_le_bytes());

    let mut payload = MPF_MAGIC.to_vec();
    payload.extend_from_slice(&tiff);
    payload
}

/// Find the byte range of the non-APP JPEG image body (from the first non-APP
/// marker like DQT/SOF/DHT/DRI/SOS through the matching EOI `FF D9`).
fn extract_jpeg_body(data: &[u8]) -> Result<&[u8], String> {
    if data.len() < 4 || data[0] != 0xFF || data[1] != 0xD8 {
        return Err("keine gültige JPEG-SOI".into());
    }
    let mut pos = 2usize;
    let mut body_start = None;
    while pos + 2 <= data.len() {
        if data[pos] != 0xFF {
            return Err(format!("erwartetes 0xFF bei Offset {pos}"));
        }
        let seg_start = pos;
        while pos < data.len() && data[pos] == 0xFF {
            pos += 1;
        }
        if pos >= data.len() {
            break;
        }
        let marker = data[pos];
        pos += 1;
        if marker == 0xD9 {
            return Err("vorzeitiges EOI vor SOS".into());
        }
        if marker == 0xDA {
            // SOS: scan entropy-coded data to matching EOI (FF D9, skipping FF 00 & RSTn).
            let start = body_start.unwrap_or(seg_start);
            if pos + 2 > data.len() {
                return Err("abgeschnittenes SOS".into());
            }
            let sos_len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
            pos += sos_len;
            while pos + 1 < data.len() {
                if data[pos] == 0xFF {
                    let next = data[pos + 1];
                    if next == 0x00 || (0xD0..=0xD7).contains(&next) {
                        pos += 2;
                        continue;
                    }
                    if next == 0xFF {
                        pos += 1;
                        continue;
                    }
                    if next == 0xD9 {
                        return Ok(&data[start..pos + 2]);
                    }
                }
                pos += 1;
            }
            return Err("kein EOI nach SOS gefunden".into());
        }
        if pos + 2 > data.len() {
            return Err("abgeschnittenes Segment".into());
        }
        let len = u16::from_be_bytes([data[pos], data[pos + 1]]) as usize;
        if len < 2 || pos + len > data.len() {
            return Err("ungültige Segmentlänge".into());
        }
        let is_app_or_com = (0xE0..=0xEF).contains(&marker) || marker == 0xFE;
        if !is_app_or_com && body_start.is_none() {
            body_start = Some(seg_start);
        }
        pos += len;
    }
    Err("kein SOS gefunden".into())
}

/// Update `Item:Length="..."` inside an XMP string to match the exact new
/// gain-map byte length.
fn patch_xmp_item_length(xml: &str, new_len: usize) -> String {
    let needle = "Item:Length=\"";
    if let Some(start) = xml.find(needle) {
        let val_start = start + needle.len();
        if let Some(rel_end) = xml[val_start..].find('"') {
            let mut out = String::with_capacity(xml.len() + 8);
            out.push_str(&xml[..val_start]);
            out.push_str(&new_len.to_string());
            out.push_str(&xml[val_start + rel_end..]);
            return out;
        }
    }
    xml.to_string()
}

/// Losslessly strip all EXIF (except Orientation), vendor APP segments, and
/// trailing vendor blobs from an Ultra-HDR JPEG. Returns `(clean_ultrahdr, clean_sdr)`.
fn sanitize_ultrahdr_jpeg(data: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let segs = jpeg_segments::parse_segments(data)?;
    let orient = exif::orientation(&segs).unwrap_or(1);

    // Locate gain-map JPEG via MPF
    let (gm_slice, _) = mpf::locate_secondary_jpeg(data, &segs);
    let gm_raw = gm_slice.ok_or("Gain-Map-JPEG im MPF nicht gefunden")?;

    // Clean gain-map JPEG: keep only XMP, ISO 21496-1 APP2, and lossless body
    let gm_segs = jpeg_segments::parse_segments(gm_raw)?;
    let gm_body = extract_jpeg_body(gm_raw)?;
    let mut clean_gm = vec![0xFF, 0xD8];
    for s in &gm_segs {
        let keep_xmp = s.marker == APP1 && s.payload.starts_with(XMP_HEADER);
        let keep_iso = s.marker == APP2 && s.payload.starts_with(ISO21496_URN);
        if keep_xmp || keep_iso {
            write_seg(&mut clean_gm, s.marker, &s.payload);
        }
    }
    clean_gm.extend_from_slice(gm_body);

    // Collect ICC profiles, primary XMP, and primary ISO 21496-1 APP2
    let mut icc_payloads: Vec<Vec<u8>> = Vec::new();
    let mut primary_xmp: Option<String> = None;
    let mut primary_iso: Option<Vec<u8>> = None;
    for s in &segs {
        if s.marker == APP2 && s.payload.starts_with(ICC_MAGIC) {
            icc_payloads.push(s.payload.clone());
        } else if s.marker == APP1 && s.payload.starts_with(XMP_HEADER) && primary_xmp.is_none() {
            let xml = String::from_utf8_lossy(&s.payload[XMP_HEADER.len()..]).into_owned();
            primary_xmp = Some(patch_xmp_item_length(&xml, clean_gm.len()));
        } else if s.marker == APP2 && s.payload.starts_with(ISO21496_URN) && primary_iso.is_none() {
            primary_iso = Some(s.payload.clone());
        }
    }

    let primary_body = extract_jpeg_body(data)?;

    // Build clean SDR JPEG (primary without gain map / MPF / hdrgm XMP / ISO)
    let mut clean_sdr = vec![0xFF, 0xD8];
    if orient != 1 {
        write_seg(&mut clean_sdr, APP1, &minimal_exif_orientation(orient));
    }
    for icc in &icc_payloads {
        write_seg(&mut clean_sdr, APP2, icc);
    }
    clean_sdr.extend_from_slice(primary_body);

    // Build clean Ultra-HDR JPEG (two-pass to compute exact MPF offset)
    let build_uhdr = |mpf_payload: &[u8]| -> (Vec<u8>, usize, usize) {
        let mut out = vec![0xFF, 0xD8];
        if orient != 1 {
            write_seg(&mut out, APP1, &minimal_exif_orientation(orient));
        }
        for icc in &icc_payloads {
            write_seg(&mut out, APP2, icc);
        }
        if let Some(xml) = &primary_xmp {
            let mut p = XMP_HEADER.to_vec();
            p.extend_from_slice(xml.trim_end().as_bytes());
            write_seg(&mut out, APP1, &p);
        }
        if let Some(iso) = &primary_iso {
            write_seg(&mut out, APP2, iso);
        }
        let mpf_tiff_start = out.len() + 4 + MPF_MAGIC.len();
        write_seg(&mut out, APP2, mpf_payload);
        out.extend_from_slice(primary_body);
        let primary_size = out.len();
        out.extend_from_slice(&clean_gm);
        (out, primary_size, mpf_tiff_start)
    };

    let dummy_mpf = build_mpf(0, 0, 0);
    let (_, primary_size, mpf_tiff_start) = build_uhdr(&dummy_mpf);
    let gm_offset = (primary_size - mpf_tiff_start) as u32;
    let real_mpf = build_mpf(primary_size as u32, clean_gm.len() as u32, gm_offset);
    let (clean_uhdr, _, _) = build_uhdr(&real_mpf);

    Ok((clean_uhdr, clean_sdr))
}

/// Build a compact Ultra-HDR JPEG (for `samples/embedded_sample.jpg`) from an
/// already-oriented `LoadedImage` and the original ICC profile chunks.
fn build_embedded_ultrahdr_jpeg(
    img: &model::LoadedImage,
    icc_chunks: &[Vec<u8>],
    max_edge: u32,
) -> Result<Vec<u8>, String> {
    let meta = img.metadata.as_ref().ok_or("Metadaten fehlen")?;
    let gm = img.gain_map.as_ref().ok_or("Gain Map fehlt")?;

    let (bw, bh) = img.base.dimensions();
    let scale = (max_edge as f32 / bw.max(bh) as f32).min(1.0);
    let tw = ((bw as f32 * scale).round() as u32).max(2) & !1;
    let th = ((bh as f32 * scale).round() as u32).max(2) & !1;
    let gw = (tw / 2).max(2) & !1;
    let gh = (th / 2).max(2) & !1;

    let resized_base = imageops::resize(&img.base, tw, th, FilterType::CatmullRom);
    let gm_gray_full = image::GrayImage::from_raw(
        gm.width,
        gm.height,
        gm.samples
            .iter()
            .map(|&s| (s.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect(),
    )
    .ok_or("ungültige Gain-Map-Grösse")?;
    let resized_gm = imageops::resize(&gm_gray_full, gw, gh, FilterType::Triangle);

    let mut base_jpg = Vec::new();
    jpeg_encoder::Encoder::new(&mut base_jpg, 88)
        .encode(
            resized_base.as_raw(),
            tw as u16,
            th as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| format!("Basis-JPEG Encode: {e}"))?;

    let mut gm_jpg_raw = Vec::new();
    jpeg_encoder::Encoder::new(&mut gm_jpg_raw, 85)
        .encode(
            resized_gm.as_raw(),
            gw as u16,
            gh as u16,
            jpeg_encoder::ColorType::Luma,
        )
        .map_err(|e| format!("Gain-Map-JPEG Encode: {e}"))?;

    // ISO 21496-1 Annex C.2 payload + gain-map XMP
    let iso_c2 = iso21496_meta::write_annex_c2_mono(
        meta.gain_map_min as f64,
        meta.gain_map_max as f64,
        meta.gamma as f64,
        meta.offset_sdr as f64,
        meta.offset_hdr as f64,
        meta.hdr_capacity_min as f64,
        meta.hdr_capacity_max as f64,
    );
    let mut iso_app2 = ISO21496_URN.to_vec();
    iso_app2.push(0);
    iso_app2.extend_from_slice(&iso_c2);

    let gm_xmp_xml = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:GainMapMin="{:.6}" hdrgm:GainMapMax="{:.6}" hdrgm:Gamma="{:.6}" hdrgm:OffsetSDR="{:.6}" hdrgm:OffsetHDR="{:.6}" hdrgm:HDRCapacityMin="{:.6}" hdrgm:HDRCapacityMax="{:.6}" hdrgm:BaseRenditionIsHDR="False"/></rdf:RDF></x:xmpmeta>"#,
        meta.gain_map_min,
        meta.gain_map_max,
        meta.gamma,
        meta.offset_sdr,
        meta.offset_hdr,
        meta.hdr_capacity_min,
        meta.hdr_capacity_max
    );
    let mut gm_xmp_payload = XMP_HEADER.to_vec();
    gm_xmp_payload.extend_from_slice(gm_xmp_xml.as_bytes());

    let gm_body = extract_jpeg_body(&gm_jpg_raw)?;
    let mut gm_jpg = vec![0xFF, 0xD8];
    write_seg(&mut gm_jpg, APP1, &gm_xmp_payload);
    write_seg(&mut gm_jpg, APP2, &iso_app2);
    gm_jpg.extend_from_slice(gm_body);

    let primary_xmp_xml = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:Container="http://ns.google.com/photos/1.0/container/" xmlns:Item="http://ns.google.com/photos/1.0/container/item/" xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0"><Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="{}"/></rdf:li></rdf:Seq></Container:Directory></rdf:Description></rdf:RDF></x:xmpmeta>"#,
        gm_jpg.len()
    );
    let mut primary_xmp_payload = XMP_HEADER.to_vec();
    primary_xmp_payload.extend_from_slice(primary_xmp_xml.as_bytes());

    let base_body = extract_jpeg_body(&base_jpg)?;

    let assemble = |mpf_payload: &[u8]| -> (Vec<u8>, usize, usize) {
        let mut out = vec![0xFF, 0xD8];
        for icc in icc_chunks {
            write_seg(&mut out, APP2, icc);
        }
        write_seg(&mut out, APP1, &primary_xmp_payload);
        write_seg(&mut out, APP2, &iso_app2);
        let mpf_tiff_start = out.len() + 4 + MPF_MAGIC.len();
        write_seg(&mut out, APP2, mpf_payload);
        out.extend_from_slice(base_body);
        let primary_size = out.len();
        out.extend_from_slice(&gm_jpg);
        (out, primary_size, mpf_tiff_start)
    };

    let (_, primary_size, mpf_tiff_start) = assemble(&build_mpf(0, 0, 0));
    let gm_off = (primary_size - mpf_tiff_start) as u32;
    let (out, _, _) = assemble(&build_mpf(primary_size as u32, gm_jpg.len() as u32, gm_off));
    Ok(out)
}

fn run_ffmpeg(args: &[&str]) -> Result<(), String> {
    let status = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(args)
        .status()
        .map_err(|e| format!("ffmpeg konnte nicht gestartet werden: {e}"))?;
    if !status.success() {
        return Err(format!("ffmpeg fehlgeschlagen: {:?}", args));
    }
    Ok(())
}

/// Build an ISOBMFF `colr` (`nclx`) box: sRGB (primaries=1, transfer=13, matrix=1, full_range=true).
fn nclx_srgb_box() -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(b"nclx");
    p.extend_from_slice(&1u16.to_be_bytes()); // BT.709 / sRGB primaries
    p.extend_from_slice(&13u16.to_be_bytes()); // sRGB transfer
    p.extend_from_slice(&1u16.to_be_bytes()); // BT.709 matrix
    p.push(0x80); // full_range = true
    isobmff::make_box(b"colr", &p)
}

fn pict_hdlr_box() -> Vec<u8> {
    let mut p = Vec::with_capacity(25);
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(b"pict");
    p.extend_from_slice(&[0; 12]);
    p.push(0);
    isobmff::make_box(b"hdlr", &p)
}

fn ispe_box(w: u32, h: u32) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&w.to_be_bytes());
    p.extend_from_slice(&h.to_be_bytes());
    isobmff::make_box(b"ispe", &p)
}

fn infe_box(id: u16, ty: &[u8; 4], mime_ct: Option<&str>) -> Vec<u8> {
    let mut p = Vec::new();
    p.extend_from_slice(&[2, 0, 0, 0]);
    p.extend_from_slice(&id.to_be_bytes());
    p.extend_from_slice(&0u16.to_be_bytes());
    p.extend_from_slice(ty);
    p.push(0); // item_name = ""
    if let Some(ct) = mime_ct {
        p.extend_from_slice(ct.as_bytes());
        p.push(0);
    }
    isobmff::make_box(b"infe", &p)
}

/// Build a single-item SDR HEIC from Annex-B HEVC + dimensions + `colr(nclx)`.
fn build_sdr_heic(annex_b: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (hvcc, payload) = heif::annex_b_to_item(annex_b);
    let ftyp = isobmff::make_box(b"ftyp", b"heic\0\0\0\0mif1heic");
    let hdlr = pict_hdlr_box();
    let pitm = isobmff::make_box(b"pitm", &[0, 0, 0, 0, 0, 1]);
    let infe = infe_box(1, b"hvc1", None);
    let mut iinf_p = vec![0, 0, 0, 0, 0, 1];
    iinf_p.extend_from_slice(&infe);
    let iinf = isobmff::make_box(b"iinf", &iinf_p);

    let mut ipco_p = ispe_box(w, h);
    ipco_p.extend_from_slice(&hvcc);
    ipco_p.extend_from_slice(&nclx_srgb_box());
    let ipco = isobmff::make_box(b"ipco", &ipco_p);
    let ipma = isobmff::make_box(b"ipma", &[0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 3, 1, 2, 3]);
    let mut iprp_p = ipco;
    iprp_p.extend_from_slice(&ipma);
    let iprp = isobmff::make_box(b"iprp", &iprp_p);

    let mk_iloc = |off: u32| {
        let mut p = vec![0, 0, 0, 0, 0x44, 0x00, 0, 1, 0, 1, 0, 0, 0, 1];
        p.extend_from_slice(&off.to_be_bytes());
        p.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        isobmff::make_box(b"iloc", &p)
    };
    let mk_meta = |iloc: &[u8]| {
        let mut p = vec![0, 0, 0, 0];
        p.extend_from_slice(&hdlr);
        p.extend_from_slice(&pitm);
        p.extend_from_slice(&iinf);
        p.extend_from_slice(&iprp);
        p.extend_from_slice(iloc);
        isobmff::make_box(b"meta", &p)
    };
    let mdat_start = (ftyp.len() + mk_meta(&mk_iloc(0)).len() + 8) as u32;
    let meta = mk_meta(&mk_iloc(mdat_start));
    let mdat = isobmff::make_box(b"mdat", &payload);
    let mut out = ftyp;
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    out
}

/// Build an Ultra-HDR HEIC (`tmap` + ISO 21496-1 Annex C.2) with arbitrary
/// dimensions and a 4:0:0 monochrome gain map.
fn build_ultrahdr_tmap_heic(
    base_annex_b: &[u8],
    bw: u32,
    bh: u32,
    gm_annex_b: &[u8],
    gw: u32,
    gh: u32,
    meta: &hdrmapviewer::gainmap::GainMapMetadata,
) -> Vec<u8> {
    let (hvcc_base, base_cs) = heif::annex_b_to_item(base_annex_b);
    let (hvcc_gm, gm_cs) = heif::annex_b_to_item(gm_annex_b);
    let mut tmap_body = vec![0u8];
    tmap_body.extend_from_slice(&iso21496_meta::write_annex_c2_mono(
        meta.gain_map_min as f64,
        meta.gain_map_max as f64,
        meta.gamma as f64,
        meta.offset_sdr as f64,
        meta.offset_hdr as f64,
        meta.hdr_capacity_min as f64,
        meta.hdr_capacity_max as f64,
    ));

    let ftyp = isobmff::make_box(b"ftyp", b"heic\0\0\0\0mif1heic");
    let hdlr = pict_hdlr_box();
    let pitm = isobmff::make_box(b"pitm", &[0, 0, 0, 0, 0, 1]);
    let mut iinf_p = vec![0, 0, 0, 0, 0, 3];
    iinf_p.extend_from_slice(&infe_box(1, b"hvc1", None));
    iinf_p.extend_from_slice(&infe_box(2, b"tmap", None));
    iinf_p.extend_from_slice(&infe_box(3, b"hvc1", None));
    let iinf = isobmff::make_box(b"iinf", &iinf_p);

    let mut ipco_p = ispe_box(bw, bh);
    ipco_p.extend_from_slice(&hvcc_base);
    ipco_p.extend_from_slice(&nclx_srgb_box());
    ipco_p.extend_from_slice(&ispe_box(gw, gh));
    ipco_p.extend_from_slice(&hvcc_gm);
    let ipco = isobmff::make_box(b"ipco", &ipco_p);

    let ipma = isobmff::make_box(
        b"ipma",
        &[
            0, 0, 0, 0, 0, 0, 0, 3, // v0, 3 entries
            0, 1, 3, 1, 2, 3, // item 1: ispe, hvcC, colr
            0, 2, 0, // item 2: tmap
            0, 3, 2, 4, 5, // item 3: ispe, hvcC
        ],
    );
    let mut iprp_p = ipco;
    iprp_p.extend_from_slice(&ipma);
    let iprp = isobmff::make_box(b"iprp", &iprp_p);

    let dimg = isobmff::make_box(b"dimg", &[0, 2, 0, 2, 0, 1, 0, 3]);
    let mut iref_p = vec![0, 0, 0, 0];
    iref_p.extend_from_slice(&dimg);
    let iref = isobmff::make_box(b"iref", &iref_p);

    let mk_iloc = |b_off: u32, g_off: u32, t_off: u32| {
        let mut p = vec![0, 0, 0, 0, 0x44, 0x00, 0, 3];
        for (id, off, len) in [
            (1u16, b_off, base_cs.len() as u32),
            (2, t_off, tmap_body.len() as u32),
            (3, g_off, gm_cs.len() as u32),
        ] {
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&off.to_be_bytes());
            p.extend_from_slice(&len.to_be_bytes());
        }
        isobmff::make_box(b"iloc", &p)
    };
    let mk_meta = |iloc: &[u8]| {
        let mut p = vec![0, 0, 0, 0];
        p.extend_from_slice(&hdlr);
        p.extend_from_slice(&pitm);
        p.extend_from_slice(&iinf);
        p.extend_from_slice(&iprp);
        p.extend_from_slice(&iref);
        p.extend_from_slice(iloc);
        isobmff::make_box(b"meta", &p)
    };

    let mdat_start = (ftyp.len() + mk_meta(&mk_iloc(0, 0, 0)).len() + 8) as u32;
    let b_off = mdat_start;
    let g_off = b_off + base_cs.len() as u32;
    let t_off = g_off + gm_cs.len() as u32;
    let meta_box = mk_meta(&mk_iloc(b_off, g_off, t_off));
    let mut mdat_p = base_cs;
    mdat_p.extend_from_slice(&gm_cs);
    mdat_p.extend_from_slice(&tmap_body);
    let mdat = isobmff::make_box(b"mdat", &mdat_p);

    let mut out = ftyp;
    out.extend_from_slice(&meta_box);
    out.extend_from_slice(&mdat);
    out
}

/// Build an Apple-style HDR HEIC (`auxC = urn:com:apple:photo:2020:aux:hdrgainmap`
/// + `auxl` + `cdsc` XMP with `HDRGainMapHeadroom`) using a 4:0:0 monochrome gain map.
fn build_apple_gainmap_heic(
    base_annex_b: &[u8],
    bw: u32,
    bh: u32,
    gm_annex_b: &[u8],
    gw: u32,
    gh: u32,
    headroom_linear: f32,
) -> Vec<u8> {
    let (hvcc_base, base_cs) = heif::annex_b_to_item(base_annex_b);
    let (hvcc_gm, gm_cs) = heif::annex_b_to_item(gm_annex_b);
    let xmp_body = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:HDRGainMap="http://ns.apple.com/HDRGainMap/1.0/" HDRGainMap:HDRGainMapHeadroom="{headroom_linear:.6}"><HDRGainMap:HDRGainMapVersion>65536</HDRGainMap:HDRGainMapVersion></rdf:Description></rdf:RDF></x:xmpmeta>"#
    )
    .into_bytes();

    let ftyp = isobmff::make_box(b"ftyp", b"heic\0\0\0\0mif1heic");
    let hdlr = pict_hdlr_box();
    let pitm = isobmff::make_box(b"pitm", &[0, 0, 0, 0, 0, 1]);
    let mut iinf_p = vec![0, 0, 0, 0, 0, 3];
    iinf_p.extend_from_slice(&infe_box(1, b"hvc1", None));
    iinf_p.extend_from_slice(&infe_box(2, b"hvc1", None));
    iinf_p.extend_from_slice(&infe_box(3, b"mime", Some("application/rdf+xml")));
    let iinf = isobmff::make_box(b"iinf", &iinf_p);

    let mut auxc_p = vec![0, 0, 0, 0];
    auxc_p.extend_from_slice(heif::APPLE_AUXC_URN);
    auxc_p.push(0);
    let auxc = isobmff::make_box(b"auxC", &auxc_p);

    let mut ipco_p = ispe_box(bw, bh);
    ipco_p.extend_from_slice(&hvcc_base);
    ipco_p.extend_from_slice(&nclx_srgb_box());
    ipco_p.extend_from_slice(&ispe_box(gw, gh));
    ipco_p.extend_from_slice(&hvcc_gm);
    ipco_p.extend_from_slice(&auxc);
    let ipco = isobmff::make_box(b"ipco", &ipco_p);

    let ipma = isobmff::make_box(
        b"ipma",
        &[
            0, 0, 0, 0, 0, 0, 0, 2, // v0, 2 entries
            0, 1, 3, 1, 2, 3, // item 1: ispe, hvcC, colr
            0, 2, 3, 4, 5, 6, // item 2: ispe, hvcC, auxC
        ],
    );
    let mut iprp_p = ipco;
    iprp_p.extend_from_slice(&ipma);
    let iprp = isobmff::make_box(b"iprp", &iprp_p);

    let auxl = isobmff::make_box(b"auxl", &[0, 2, 0, 1, 0, 1]); // 2 -> [1]
    let cdsc = isobmff::make_box(b"cdsc", &[0, 3, 0, 1, 0, 2]); // 3 -> [2]
    let mut iref_p = vec![0, 0, 0, 0];
    iref_p.extend_from_slice(&auxl);
    iref_p.extend_from_slice(&cdsc);
    let iref = isobmff::make_box(b"iref", &iref_p);

    let mk_iloc = |b_off: u32, g_off: u32, x_off: u32| {
        let mut p = vec![0, 0, 0, 0, 0x44, 0x00, 0, 3];
        for (id, off, len) in [
            (1u16, b_off, base_cs.len() as u32),
            (2, g_off, gm_cs.len() as u32),
            (3, x_off, xmp_body.len() as u32),
        ] {
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(&1u16.to_be_bytes());
            p.extend_from_slice(&off.to_be_bytes());
            p.extend_from_slice(&len.to_be_bytes());
        }
        isobmff::make_box(b"iloc", &p)
    };
    let mk_meta = |iloc: &[u8]| {
        let mut p = vec![0, 0, 0, 0];
        p.extend_from_slice(&hdlr);
        p.extend_from_slice(&pitm);
        p.extend_from_slice(&iinf);
        p.extend_from_slice(&iprp);
        p.extend_from_slice(&iref);
        p.extend_from_slice(iloc);
        isobmff::make_box(b"meta", &p)
    };

    let mdat_start = (ftyp.len() + mk_meta(&mk_iloc(0, 0, 0)).len() + 8) as u32;
    let b_off = mdat_start;
    let g_off = b_off + base_cs.len() as u32;
    let x_off = g_off + gm_cs.len() as u32;
    let meta_box = mk_meta(&mk_iloc(b_off, g_off, x_off));
    let mut mdat_p = base_cs;
    mdat_p.extend_from_slice(&gm_cs);
    mdat_p.extend_from_slice(&xmp_body);
    let mdat = isobmff::make_box(b"mdat", &mdat_p);

    let mut out = ftyp;
    out.extend_from_slice(&meta_box);
    out.extend_from_slice(&mdat);
    out
}

/// Build an official libjxl `JxlGainMapBundle` container (`jxlc` + `jhgm`).
fn build_jxl_bundle(
    base_cs: &[u8],
    gm_cs: &[u8],
    meta: &hdrmapviewer::gainmap::GainMapMetadata,
) -> Vec<u8> {
    let c2 = iso21496_meta::write_annex_c2_mono(
        meta.gain_map_min as f64,
        meta.gain_map_max as f64,
        meta.gamma as f64,
        meta.offset_sdr as f64,
        meta.offset_hdr as f64,
        meta.hdr_capacity_min as f64,
        meta.hdr_capacity_max as f64,
    );
    let mut jhgm = Vec::new();
    jhgm.push(0u8); // JxlGainMapBundle version 0
    jhgm.extend_from_slice(&(c2.len() as u16).to_be_bytes());
    jhgm.extend_from_slice(&c2);
    jhgm.push(0u8); // color_encoding_length = 0
    jhgm.extend_from_slice(&0u32.to_be_bytes()); // icc_length = 0
    jhgm.extend_from_slice(gm_cs);

    let mut out = jxl::JXL_SIG.to_vec();
    out.extend_from_slice(&isobmff::make_box(b"jxlc", base_cs));
    out.extend_from_slice(&isobmff::make_box(b"jhgm", &jhgm));
    out
}

/// Build a synthetic Ultra-HDR AVIF (`tmap`) from two plain still AVIF files (base + gain map).
fn build_synthetic_ultrahdr_avif(base_avif: &[u8], gm_avif: &[u8]) -> Result<Vec<u8>, String> {
    let bc = isobmff::parse_container(base_avif)?;
    let gc = isobmff::parse_container(gm_avif)?;
    let base_cs = bc
        .item_extent(base_avif, bc.base_id)
        .ok_or("Basis-Codestream nicht gefunden")?;
    let gm_id = gc.base_id;
    let gm_cs = gc
        .item_extent(gm_avif, gm_id)
        .ok_or("Gain-Map-Codestream nicht gefunden")?;
    let (gw, gh) = gc
        .prop_of(gm_id, b"ispe")
        .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
        .unwrap_or((0, 0));
    let (bw, bh) = bc
        .prop_of(bc.base_id, b"ispe")
        .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
        .unwrap_or((0, 0));

    let mut tmap_body = vec![0u8];
    tmap_body.extend_from_slice(&iso21496_meta::write_annex_c2_mono(
        0.0, 2.0, 1.0, 0.0, 0.0, 0.0, 2.0,
    ));

    let mk = |t: &[u8; 4], p: &[u8]| isobmff::make_box(t, p);
    let ftyp = mk(b"ftyp", &{
        let mut p = Vec::new();
        p.extend_from_slice(b"avif");
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"avif");
        p.extend_from_slice(b"avis");
        p
    });
    let hdlr = mk(b"hdlr", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"pict");
        p.extend_from_slice(&[0; 12]);
        p
    });
    let pitm = mk(b"pitm", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    });
    let infe = |id: u16, ty: &[u8; 4]| {
        mk(b"infe", &{
            let mut p = Vec::new();
            p.extend_from_slice(&[2, 0, 0, 0]);
            p.extend_from_slice(&id.to_be_bytes());
            p.extend_from_slice(&0u16.to_be_bytes());
            p.extend_from_slice(ty);
            p.push(0);
            p
        })
    };
    let iinf = mk(b"iinf", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&3u16.to_be_bytes());
        p.extend_from_slice(&infe(1, b"av01"));
        p.extend_from_slice(&infe(2, b"tmap"));
        p.extend_from_slice(&infe(3, b"av01"));
        p
    });
    let ispe = |w: u32, h: u32| {
        mk(b"ispe", &{
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&w.to_be_bytes());
            p.extend_from_slice(&h.to_be_bytes());
            p
        })
    };
    let pixi_rgb = mk(b"pixi", &[0, 0, 0, 0, 3, 8, 8, 8]);
    let pixi_gray = mk(b"pixi", &[0, 0, 0, 0, 1, 12]);
    let av1c_base = bc
        .ipco
        .iter()
        .find(|p| &p.boxtype == b"av1C")
        .map(|p| mk(b"av1C", &p.payload))
        .unwrap_or_default();
    let av1c_gm = gc
        .ipco
        .iter()
        .find(|p| &p.boxtype == b"av1C")
        .map(|p| mk(b"av1C", &p.payload))
        .unwrap_or_default();
    let mut ipco_payload = ispe(bw, bh);
    ipco_payload.extend_from_slice(&pixi_rgb);
    ipco_payload.extend_from_slice(&av1c_base);
    ipco_payload.extend_from_slice(&ispe(gw, gh));
    ipco_payload.extend_from_slice(&pixi_gray);
    ipco_payload.extend_from_slice(&av1c_gm);
    let ipco = mk(b"ipco", &ipco_payload);
    let ipma = mk(b"ipma", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&3u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.push(3);
        p.push(1);
        p.push(2);
        p.push(3);
        p.extend_from_slice(&2u16.to_be_bytes());
        p.push(0);
        p.extend_from_slice(&3u16.to_be_bytes());
        p.push(3);
        p.push(4);
        p.push(5);
        p.push(6);
        p
    });
    let iprp = mk(b"iprp", &{
        let mut p = ipco;
        p.extend_from_slice(&ipma);
        p
    });
    let dimg = mk(b"dimg", &{
        let mut p = Vec::new();
        p.extend_from_slice(&2u16.to_be_bytes());
        p.extend_from_slice(&2u16.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p.extend_from_slice(&3u16.to_be_bytes());
        p
    });
    let iref = mk(b"iref", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&dimg);
        p
    });
    let mk_iloc = |base_off: u32, gm_off: u32, tmap_off: u32| {
        mk(b"iloc", &{
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.push(0x44);
            p.push(0x00);
            p.extend_from_slice(&3u16.to_be_bytes());
            for (id, off, len) in [
                (1u16, base_off, base_cs.len() as u32),
                (2, tmap_off, tmap_body.len() as u32),
                (3, gm_off, gm_cs.len() as u32),
            ] {
                p.extend_from_slice(&id.to_be_bytes());
                p.extend_from_slice(&0u16.to_be_bytes());
                p.extend_from_slice(&1u16.to_be_bytes());
                p.extend_from_slice(&off.to_be_bytes());
                p.extend_from_slice(&len.to_be_bytes());
            }
            p
        })
    };
    let mk_meta = |iloc: &[u8]| {
        mk(b"meta", &{
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&hdlr);
            p.extend_from_slice(&pitm);
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iprp);
            p.extend_from_slice(&iref);
            p.extend_from_slice(iloc);
            p
        })
    };
    let probe_meta = mk_meta(&mk_iloc(0, 0, 0));
    let mdat_data_start = (ftyp.len() + probe_meta.len() + 8) as u32;
    let base_off = mdat_data_start;
    let gm_off = base_off + base_cs.len() as u32;
    let tmap_off = gm_off + gm_cs.len() as u32;
    let iloc = mk_iloc(base_off, gm_off, tmap_off);
    let meta = mk_meta(&iloc);
    let mut mdat_payload = base_cs;
    mdat_payload.extend_from_slice(&gm_cs);
    mdat_payload.extend_from_slice(&tmap_body);
    let mdat = mk(b"mdat", &mdat_payload);

    let mut out = ftyp;
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    Ok(out)
}

/// Build a plain SDR JXL container (`jxlc` only).
fn build_jxl_sdr(base_cs: &[u8]) -> Vec<u8> {
    let mut out = jxl::JXL_SIG.to_vec();
    out.extend_from_slice(&isobmff::make_box(b"jxlc", base_cs));
    out
}

/// Smoothly and irreversibly redact axis-aligned rectangles `[x0, y0, x1, y1]`
/// in `img` by replacing each rectangle with its average color (4-px soft feather).
fn redact_rects(img: &mut image::RgbImage, rects: &[[u32; 4]]) {
    let (w, h) = img.dimensions();
    for &[rx0, ry0, rx1, ry1] in rects {
        let x0 = rx0.min(w);
        let y0 = ry0.min(h);
        let x1 = rx1.min(w);
        let y1 = ry1.min(h);
        if x1 <= x0 || y1 <= y0 {
            continue;
        }
        // Compute mean color over the rectangle (no residual spatial information).
        let mut sum = [0u64; 3];
        let mut cnt = 0u64;
        for y in y0..y1 {
            for x in x0..x1 {
                let p = img.get_pixel(x, y).0;
                sum[0] += p[0] as u64;
                sum[1] += p[1] as u64;
                sum[2] += p[2] as u64;
                cnt += 1;
            }
        }
        let avg = [
            (sum[0] / cnt.max(1)) as f32,
            (sum[1] / cnt.max(1)) as f32,
            (sum[2] / cnt.max(1)) as f32,
        ];
        let feather = 4.0f32
            .min((x1 - x0) as f32 * 0.2)
            .min((y1 - y0) as f32 * 0.2);
        for y in y0..y1 {
            let dy = ((y - y0).min(y1 - 1 - y)) as f32;
            for x in x0..x1 {
                let dx = ((x - x0).min(x1 - 1 - x)) as f32;
                let a = if feather > 0.0 {
                    (dx.min(dy) / feather).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let p = img.get_pixel(x, y).0;
                let out = [
                    (p[0] as f32 * (1.0 - a) + avg[0] * a).round() as u8,
                    (p[1] as f32 * (1.0 - a) + avg[1] * a).round() as u8,
                    (p[2] as f32 * (1.0 - a) + avg[2] * a).round() as u8,
                ];
                img.put_pixel(x, y, image::Rgb(out));
            }
        }
    }
}

/// Redact license plates in an Ultra-HDR JPEG while preserving ICC profile,
/// XMP `hdrgm`, ISO 21496-1 APP2, and the untouched gain-map JPEG.
fn redact_ultrahdr_jpeg(data: &[u8], rects: &[[u32; 4]]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let segs = jpeg_segments::parse_segments(data)?;
    let orient = exif::orientation(&segs).unwrap_or(1);

    let (gm_slice, _) = mpf::locate_secondary_jpeg(data, &segs);
    let gm_raw = gm_slice.ok_or("Gain-Map-JPEG im MPF nicht gefunden")?;

    let mut icc_payloads: Vec<Vec<u8>> = Vec::new();
    let mut primary_xmp: Option<String> = None;
    let mut primary_iso: Option<Vec<u8>> = None;
    for s in &segs {
        if s.marker == APP2 && s.payload.starts_with(ICC_MAGIC) {
            icc_payloads.push(s.payload.clone());
        } else if s.marker == APP1 && s.payload.starts_with(XMP_HEADER) && primary_xmp.is_none() {
            let xml = String::from_utf8_lossy(&s.payload[XMP_HEADER.len()..]).into_owned();
            primary_xmp = Some(patch_xmp_item_length(&xml, gm_raw.len()));
        } else if s.marker == APP2 && s.payload.starts_with(ISO21496_URN) && primary_iso.is_none() {
            primary_iso = Some(s.payload.clone());
        }
    }

    // Decode primary image, redact license plates, re-encode at high quality.
    let mut primary_rgb = image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
        .map_err(|e| format!("JPEG-Dekode: {e}"))?
        .to_rgb8();
    redact_rects(&mut primary_rgb, rects);
    let (w, h) = primary_rgb.dimensions();
    let mut reencoded = Vec::new();
    jpeg_encoder::Encoder::new(&mut reencoded, 95)
        .encode(
            primary_rgb.as_raw(),
            w as u16,
            h as u16,
            jpeg_encoder::ColorType::Rgb,
        )
        .map_err(|e| format!("JPEG-Encode: {e}"))?;
    let primary_body = extract_jpeg_body(&reencoded)?;

    let mut clean_sdr = vec![0xFF, 0xD8];
    if orient != 1 {
        write_seg(&mut clean_sdr, APP1, &minimal_exif_orientation(orient));
    }
    for icc in &icc_payloads {
        write_seg(&mut clean_sdr, APP2, icc);
    }
    clean_sdr.extend_from_slice(primary_body);

    let build_uhdr = |mpf_payload: &[u8]| -> (Vec<u8>, usize, usize) {
        let mut out = vec![0xFF, 0xD8];
        if orient != 1 {
            write_seg(&mut out, APP1, &minimal_exif_orientation(orient));
        }
        for icc in &icc_payloads {
            write_seg(&mut out, APP2, icc);
        }
        if let Some(xml) = &primary_xmp {
            let mut p = XMP_HEADER.to_vec();
            p.extend_from_slice(xml.trim_end().as_bytes());
            write_seg(&mut out, APP1, &p);
        }
        if let Some(iso) = &primary_iso {
            write_seg(&mut out, APP2, iso);
        }
        let mpf_tiff_start = out.len() + 4 + MPF_MAGIC.len();
        write_seg(&mut out, APP2, mpf_payload);
        out.extend_from_slice(primary_body);
        let primary_size = out.len();
        out.extend_from_slice(gm_raw);
        (out, primary_size, mpf_tiff_start)
    };

    let dummy_mpf = build_mpf(0, 0, 0);
    let (_, primary_size, mpf_tiff_start) = build_uhdr(&dummy_mpf);
    let gm_offset = (primary_size - mpf_tiff_start) as u32;
    let real_mpf = build_mpf(primary_size as u32, gm_raw.len() as u32, gm_offset);
    let (clean_uhdr, _, _) = build_uhdr(&real_mpf);
    Ok((clean_uhdr, clean_sdr))
}

fn main() {
    if std::env::args().any(|a| a == "--redact-sample02") {
        let src = Path::new("samples/ultrahdr/sample_02.jpg");
        let raw = fs::read(src).expect("read sample_02.jpg");
        // License plate bounding boxes [x0, y0, x1, y1] in 4000x2252 coordinates.
        let plates: [[u32; 4]; 8] = [
            [3315, 1230, 3542, 1345], // BMW front plate + dealer frame
            [1782, 920, 1875, 980],   // Red Seat front plate
            [2430, 802, 2505, 838],   // White Audi rear plate
            [2730, 834, 2780, 862],   // Dark Fiat 500 front plate
            [2842, 830, 2930, 864],   // Dark Nissan rear plate
            [1850, 735, 1898, 768],   // Silver car behind charging station
            [1164, 738, 1196, 766],   // White Citroen front plate
            [1244, 758, 1274, 784],   // Dark Audi front plate
        ];
        let (uhdr, sdr) = redact_ultrahdr_jpeg(&raw, &plates).expect("redact sample_02.jpg");
        fs::write(src, &uhdr).expect("write redacted sample_02.jpg");
        fs::write("samples/sdr/sample_02_sdr.jpg", &sdr).expect("write redacted sample_02_sdr.jpg");
        println!(
            "Kennzeichen anonymisiert: sample_02.jpg ({} Bytes), sample_02_sdr.jpg ({} Bytes)",
            uhdr.len(),
            sdr.len()
        );
        return;
    }

    if std::env::args().any(|a| a == "--build-rgb-extras") {
        let src = Path::new("samples/ultrahdr/sample_02.jpg");
        let raw = fs::read(src).expect("read sample_02.jpg");
        let mut p3_icc: Vec<Vec<u8>> = Vec::new();
        if let Ok(segs) = jpeg_segments::parse_segments(&raw) {
            for s in segs {
                if s.marker == APP2 && s.payload.starts_with(ICC_MAGIC) {
                    p3_icc.push(s.payload);
                }
            }
        }
        assert!(!p3_icc.is_empty(), "Display-P3-ICC in sample_02.jpg fehlt");
        let img02 = model::load(src).expect("load sample_02.jpg");
        let s02_3ch =
            build_p3_from_srgb_3ch_jpeg(&img02, &p3_icc, 1280).expect("build sample_02 3ch");
        fs::write("samples/ultrahdr_rgb/sample_02_p3_from_srgb.jpg", &s02_3ch)
            .expect("write sample_02_p3_from_srgb.jpg");
        println!(
            "erzeugt: samples/ultrahdr_rgb/sample_02_p3_from_srgb.jpg ({} Bytes)",
            s02_3ch.len()
        );

        let chart_3ch = build_wide_gamut_chart_3ch_jpeg(&p3_icc).expect("build wide gamut chart");
        fs::write("samples/ultrahdr_rgb/wide_gamut_chart_3ch.jpg", &chart_3ch)
            .expect("write wide_gamut_chart_3ch.jpg");
        println!(
            "erzeugt: samples/ultrahdr_rgb/wide_gamut_chart_3ch.jpg ({} Bytes)",
            chart_3ch.len()
        );
        return;
    }

    let uhdr_dir = PathBuf::from("samples/ultrahdr");
    let mut files: Vec<PathBuf> = fs::read_dir(&uhdr_dir)
        .expect("samples/ultrahdr fehlt")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().map(|e| e == "jpg").unwrap_or(false))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "keine JPEGs in samples/ultrahdr");

    for d in [
        "samples/sdr",
        "samples/avif",
        "samples/heic",
        "samples/jxl",
        "samples/ultrahdr_rgb",
    ] {
        fs::create_dir_all(d).expect("mkdir");
    }

    // 1. Anonymize all JPEGs in samples/ultrahdr/ and rename to sample_01..NN.jpg
    let mut clean_paths: Vec<PathBuf> = Vec::new();
    let mut first_icc: Vec<Vec<u8>> = Vec::new();

    for (idx, src) in files.iter().enumerate() {
        let raw = fs::read(src).expect("read src jpeg");
        if idx == 0 {
            if let Ok(segs) = jpeg_segments::parse_segments(&raw) {
                for s in segs {
                    if s.marker == APP2 && s.payload.starts_with(ICC_MAGIC) {
                        first_icc.push(s.payload);
                    }
                }
            }
        }
        let (clean_uhdr, clean_sdr) = sanitize_ultrahdr_jpeg(&raw)
            .unwrap_or_else(|e| panic!("Bereinigung fehlgeschlagen ({}): {e}", src.display()));

        let target = uhdr_dir.join(format!("sample_{:02}.jpg", idx + 1));
        fs::write(&target, &clean_uhdr).expect("write clean uhdr");
        if *src != target {
            fs::remove_file(src).expect("remove old named jpeg");
        }
        println!(
            "anonymisiert: {} -> {} ({} -> {} Bytes)",
            src.file_name().unwrap().to_string_lossy(),
            target.file_name().unwrap().to_string_lossy(),
            raw.len(),
            clean_uhdr.len()
        );

        // Save first two as lossless SDR-only JPEGs under samples/sdr/
        if idx < 2 {
            let sdr_target =
                Path::new("samples/sdr").join(format!("sample_{:02}_sdr.jpg", idx + 1));
            fs::write(&sdr_target, &clean_sdr).expect("write clean sdr");
            println!(
                "erzeugt SDR-JPEG: {} ({} Bytes)",
                sdr_target.display(),
                clean_sdr.len()
            );
        }
        clean_paths.push(target);
    }

    // 2. Load cleaned sample_01.jpg to build embedded app sample + AVIF/HEIC/JXL
    let sample1 = model::load(&clean_paths[0]).expect("load cleaned sample_01.jpg");
    let meta = sample1.metadata.as_ref().expect("sample_01 metadata");
    let gm = sample1.gain_map.as_ref().expect("sample_01 gain map");

    // 2a. Compact embedded sample for the GUI ("Beispiel laden", max 1280 px)
    let embedded =
        build_embedded_ultrahdr_jpeg(&sample1, &first_icc, 1280).expect("build embedded sample");
    fs::write("samples/embedded_sample.jpg", &embedded).expect("write embedded_sample.jpg");
    println!(
        "erzeugt App-Beispiel: samples/embedded_sample.jpg ({} Bytes)",
        embedded.len()
    );

    // 3. Prepare resized RGB + Gray raw frames (max 800 px) in temp dir for ffmpeg
    let (bw, bh) = sample1.base.dimensions();
    let scale = (800.0 / bw.max(bh) as f32).min(1.0);
    let tw = ((bw as f32 * scale).round() as u32).max(16) & !1;
    let th = ((bh as f32 * scale).round() as u32).max(16) & !1;
    let gw = (tw / 2).max(16) & !1;
    let gh = (th / 2).max(16) & !1;

    let base_small = imageops::resize(&sample1.base, tw, th, FilterType::CatmullRom);
    let gm_full = image::GrayImage::from_raw(
        gm.width,
        gm.height,
        gm.samples
            .iter()
            .map(|&s| (s.clamp(0.0, 1.0) * 255.0).round() as u8)
            .collect(),
    )
    .expect("gm gray");
    let gm_small = imageops::resize(&gm_full, gw, gh, FilterType::Triangle);

    let tmp = std::env::temp_dir().join("hdrmapviewer_prepare_samples");
    let _ = fs::create_dir_all(&tmp);
    let base_raw = tmp.join("base.rgb");
    let gm_raw = tmp.join("gm.gray");
    fs::write(&base_raw, base_small.as_raw()).expect("write base.rgb");
    fs::write(&gm_raw, gm_small.as_raw()).expect("write gm.gray");

    let base_size = format!("{tw}x{th}");
    let gm_size = format!("{gw}x{gh}");
    let base_raw_s = base_raw.to_string_lossy().into_owned();
    let gm_raw_s = gm_raw.to_string_lossy().into_owned();

    // 3a. AVIF via ffmpeg libaom-av1
    let avif_base_p = tmp.join("base.avif");
    let avif_gm_p = tmp.join("gm.avif");
    run_ffmpeg(&[
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        &base_size,
        "-i",
        &base_raw_s,
        "-c:v",
        "libaom-av1",
        "-still-picture",
        "1",
        "-crf",
        "30",
        "-pix_fmt",
        "yuv420p",
        "-color_range",
        "pc",
        "-f",
        "avif",
        &avif_base_p.to_string_lossy(),
    ])
    .expect("ffmpeg avif base");
    run_ffmpeg(&[
        "-f",
        "rawvideo",
        "-pix_fmt",
        "gray",
        "-s",
        &gm_size,
        "-i",
        &gm_raw_s,
        "-c:v",
        "libaom-av1",
        "-still-picture",
        "1",
        "-crf",
        "24",
        "-pix_fmt",
        "yuv420p",
        "-color_range",
        "pc",
        "-f",
        "avif",
        &avif_gm_p.to_string_lossy(),
    ])
    .expect("ffmpeg avif gm");
    let avif_base = fs::read(&avif_base_p).expect("read avif base");
    let avif_gm = fs::read(&avif_gm_p).expect("read avif gm");
    fs::write("samples/avif/sample_sdr.avif", &avif_base).expect("write sample_sdr.avif");
    let avif_uhdr =
        build_synthetic_ultrahdr_avif(&avif_base, &avif_gm).expect("build sample_ultrahdr.avif");
    fs::write("samples/avif/sample_ultrahdr.avif", &avif_uhdr).expect("write sample_ultrahdr.avif");
    println!(
        "erzeugt AVIF: sample_sdr.avif ({} B), sample_ultrahdr.avif ({} B)",
        avif_base.len(),
        avif_uhdr.len()
    );

    // 3b. HEIC via ffmpeg libx265 (base 4:2:0 + gain map 4:0:0 monochrome!)
    let h265_base_p = tmp.join("base.h265");
    let h265_gm_p = tmp.join("gm.h265");
    run_ffmpeg(&[
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        &base_size,
        "-i",
        &base_raw_s,
        "-c:v",
        "libx265",
        "-x265-params",
        "keyint=1:log-level=error",
        "-crf",
        "24",
        "-pix_fmt",
        "yuv420p",
        "-color_range",
        "pc",
        "-f",
        "hevc",
        &h265_base_p.to_string_lossy(),
    ])
    .expect("ffmpeg hevc base");
    run_ffmpeg(&[
        "-f",
        "rawvideo",
        "-pix_fmt",
        "gray",
        "-s",
        &gm_size,
        "-i",
        &gm_raw_s,
        "-c:v",
        "libx265",
        "-x265-params",
        "keyint=1:range=full:log-level=error",
        "-crf",
        "20",
        "-pix_fmt",
        "gray",
        "-f",
        "hevc",
        &h265_gm_p.to_string_lossy(),
    ])
    .expect("ffmpeg hevc gm 4:0:0");
    let h265_base = fs::read(&h265_base_p).expect("read base.h265");
    let h265_gm = fs::read(&h265_gm_p).expect("read gm.h265");

    let heic_sdr = build_sdr_heic(&h265_base, tw, th);
    let heic_tmap = build_ultrahdr_tmap_heic(&h265_base, tw, th, &h265_gm, gw, gh, meta);
    let heic_apple = build_apple_gainmap_heic(
        &h265_base,
        tw,
        th,
        &h265_gm,
        gw,
        gh,
        2f32.powf(meta.hdr_capacity_max),
    );
    fs::write("samples/heic/sample_sdr.heic", &heic_sdr).expect("write sample_sdr.heic");
    fs::write("samples/heic/sample_ultrahdr_tmap.heic", &heic_tmap)
        .expect("write sample_ultrahdr_tmap.heic");
    fs::write("samples/heic/sample_apple_gainmap.heic", &heic_apple)
        .expect("write sample_apple_gainmap.heic");
    println!(
        "erzeugt HEIC: sample_sdr.heic ({} B), sample_ultrahdr_tmap.heic ({} B), sample_apple_gainmap.heic ({} B)",
        heic_sdr.len(),
        heic_tmap.len(),
        heic_apple.len()
    );

    // 3c. JPEG XL via ffmpeg libjxl
    let jxl_base_p = tmp.join("base.jxl");
    let jxl_gm_p = tmp.join("gm.jxl");
    run_ffmpeg(&[
        "-f",
        "rawvideo",
        "-pix_fmt",
        "rgb24",
        "-s",
        &base_size,
        "-i",
        &base_raw_s,
        "-c:v",
        "libjxl",
        "-distance",
        "1.5",
        "-f",
        "image2pipe",
        &jxl_base_p.to_string_lossy(),
    ])
    .expect("ffmpeg jxl base");
    run_ffmpeg(&[
        "-f",
        "rawvideo",
        "-pix_fmt",
        "gray",
        "-s",
        &gm_size,
        "-i",
        &gm_raw_s,
        "-c:v",
        "libjxl",
        "-distance",
        "1.0",
        "-f",
        "image2pipe",
        &jxl_gm_p.to_string_lossy(),
    ])
    .expect("ffmpeg jxl gm");
    let jxl_base = fs::read(&jxl_base_p).expect("read base.jxl");
    let jxl_gm = fs::read(&jxl_gm_p).expect("read gm.jxl");
    // Ensure raw JXL codestream magic FF 0A
    assert!(
        jxl_base.starts_with(jxl::JXL_CODESTREAM_MAGIC),
        "ffmpeg libjxl hat keinen Raw-Codestream erzeugt"
    );
    let jxl_sdr = build_jxl_sdr(&jxl_base);
    let jxl_uhdr = build_jxl_bundle(&jxl_base, &jxl_gm, meta);
    fs::write("samples/jxl/sample_sdr.jxl", &jxl_sdr).expect("write sample_sdr.jxl");
    fs::write("samples/jxl/sample_ultrahdr.jxl", &jxl_uhdr).expect("write sample_ultrahdr.jxl");
    println!(
        "erzeugt JXL: sample_sdr.jxl ({} B), sample_ultrahdr.jxl ({} B)",
        jxl_sdr.len(),
        jxl_uhdr.len()
    );

    // 4. Pick the own photo with the highest Display-P3 out-of-sRGB pixel share
    //    and generate a 3-channel RGB Ultra-HDR JPEG (sRGB base -> Display P3 + HDR).
    let mut best_idx = 0usize;
    let mut best_pct = -1.0f64;
    let mut best_img: Option<model::LoadedImage> = None;
    for (idx, p) in clean_paths.iter().enumerate() {
        let loaded = model::load(p).expect("load clean sample for P3 scan");
        let pct = p3_out_of_srgb_percent(&loaded.base);
        println!(
            "P3-Check {}: {:.2}% Pixel ausserhalb sRGB",
            p.file_name().unwrap().to_string_lossy(),
            pct
        );
        if pct > best_pct {
            best_pct = pct;
            best_idx = idx;
            best_img = Some(loaded);
        }
    }
    let best_img = best_img.expect("mindestens ein Bild");
    let best_raw = fs::read(&clean_paths[best_idx]).expect("read best p3 jpeg");
    let mut best_icc: Vec<Vec<u8>> = Vec::new();
    if let Ok(segs) = jpeg_segments::parse_segments(&best_raw) {
        for s in segs {
            if s.marker == APP2 && s.payload.starts_with(ICC_MAGIC) {
                best_icc.push(s.payload);
            }
        }
    }
    println!(
        "gewaehlt fuer 3-Kanal-Gain-Map: {} ({:.2}% P3-Pixel ausserhalb sRGB)",
        clean_paths[best_idx].file_name().unwrap().to_string_lossy(),
        best_pct
    );
    let rgb_uhdr = build_p3_from_srgb_3ch_jpeg(&best_img, &best_icc, 1280)
        .expect("build 3-channel RGB Ultra-HDR JPEG");
    fs::write("samples/ultrahdr_rgb/sample_p3_from_srgb.jpg", &rgb_uhdr)
        .expect("write sample_p3_from_srgb.jpg");
    println!(
        "erzeugt 3-Kanal-JPEG: samples/ultrahdr_rgb/sample_p3_from_srgb.jpg ({} Bytes)",
        rgb_uhdr.len()
    );

    let _ = fs::remove_dir_all(&tmp);
    println!("Fertig!");
}
