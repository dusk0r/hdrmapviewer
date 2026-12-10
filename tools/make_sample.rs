//! Generates a synthetic Ultra-HDR JPEG (ISO 21496-1) for testing:
//! base JPEG + optional APP2 ICC + APP1 XMP (hdrgm) + APP2 MPF with an appended gain-map JPEG.
//!
//! Usage: make_sample <output.jpg> [width] [height] [exif-orientation 1-8] [colorspace: srgb|p3|adobe|bt2020|romm]

use std::io::Write;

/// Build a minimal ICC v2 profile containing a `desc` tag with `name`.
fn make_minimal_icc(name: &str) -> Vec<u8> {
    let mut desc = Vec::new();
    desc.extend_from_slice(b"desc");
    desc.extend_from_slice(&0u32.to_be_bytes());
    let ascii = format!("{name}\0");
    desc.extend_from_slice(&(ascii.len() as u32).to_be_bytes());
    desc.extend_from_slice(ascii.as_bytes());
    // Minimal trailing fields required by ICC v2 textDescriptionType
    desc.extend_from_slice(&[0u8; 78]);
    while desc.len() % 4 != 0 {
        desc.push(0);
    }

    let tag_off: u32 = 128 + 4 + 12;
    let total_size = tag_off as usize + desc.len();
    let mut icc = vec![0u8; 128];
    icc[0..4].copy_from_slice(&(total_size as u32).to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x40, 0, 0]); // ICC v2.4
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(b"RGB ");
    icc[20..24].copy_from_slice(b"XYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    icc.extend_from_slice(&1u32.to_be_bytes()); // 1 tag
    icc.extend_from_slice(b"desc");
    icc.extend_from_slice(&tag_off.to_be_bytes());
    icc.extend_from_slice(&(desc.len() as u32).to_be_bytes());
    icc.extend_from_slice(&desc);
    icc
}

/// Convert HSV (`h in [0, 360)`, `s, v in [0, 1]`) to `[r, g, b]` in `[0, 1]`.
fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r1, g1, b1) = match hp as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = v - c;
    [r1 + m, g1 + m, b1 + m]
}

fn encode_jpeg_rgb(w: u32, h: u32, px: &[u8], quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.encode(px, w as u16, h as u16, jpeg_encoder::ColorType::Rgb)
        .unwrap();
    out
}

fn encode_jpeg_gray(w: u32, h: u32, px: &[u8], quality: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let enc = jpeg_encoder::Encoder::new(&mut out, quality);
    enc.encode(px, w as u16, h as u16, jpeg_encoder::ColorType::Luma)
        .unwrap();
    out
}

/// Rebalance an existing Ultra-HDR JPEG so that its SDR base image is lifted in
/// shadows/midtones while its gain map contains BOTH negative (darkening) and
/// positive (brightening) gains that reconstruct the exact same HDR image.
fn rebalance_signed(in_path: &str, out_path: &str) {
    use hdrmapviewer::colorspace::ICC_MAGIC;
    use hdrmapviewer::gainmap::{linear_to_srgb, srgb_to_linear};
    use hdrmapviewer::jpeg_segments::{self, APP2};
    use hdrmapviewer::model;

    let raw_in = std::fs::read(in_path).expect("read input JPEG");
    let img = model::load_from_bytes(in_path, &raw_in).expect("decode input Ultra-HDR JPEG");
    let meta = img
        .metadata
        .as_ref()
        .expect("input JPEG has no gain map metadata");
    let gm = img.gain_map.as_ref().expect("input JPEG has no gain map");

    // Preserve any embedded ICC profile segments from the original JPEG.
    let icc_segments: Vec<Vec<u8>> = jpeg_segments::parse_segments(&raw_in)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.marker == APP2 && s.payload.starts_with(ICC_MAGIC))
        .map(|s| s.payload.to_vec())
        .collect();

    let (w, h) = img.base.dimensions();
    let n = (w * h) as usize;
    let src = img.base.as_raw();
    let mut new_base = vec![0u8; n * 3];
    let mut new_gains = vec![0.0f32; n];
    let l_target = 2f32.powf(1.7); // +1.7 EV shadow/midtone lift in SDR base
    let mut g_min = f32::INFINITY;
    let mut g_max = f32::NEG_INFINITY;

    for i in 0..n {
        let lin = [
            srgb_to_linear(src[i * 3] as f32 / 255.0),
            srgb_to_linear(src[i * 3 + 1] as f32 / 255.0),
            srgb_to_linear(src[i * 3 + 2] as f32 / 255.0),
        ];
        let g_old = meta.log2_gain(gm.samples[i]);
        let m = lin[0].max(lin[1]).max(lin[2]);
        // Smooth, strictly non-clipping lift: L(0) = 2^1.7, L(1) = 1.0, m * L(m) <= 1.0
        let lift = l_target / (1.0 + (l_target - 1.0) * m.powf(1.2));
        for c in 0..3 {
            let v = (lin[c] * lift).clamp(0.0, 1.0);
            new_base[i * 3 + c] = (linear_to_srgb(v) * 255.0).round() as u8;
        }
        let g_new = g_old - lift.log2();
        g_min = g_min.min(g_new);
        g_max = g_max.max(g_new);
        new_gains[i] = g_new;
    }

    // Downsample gain map to 1/2 resolution (box average) for crisp, low-halo reconstruction.
    let gw = (w / 2).max(1);
    let gh = (h / 2).max(1);
    let span = (g_max - g_min).max(1e-4);
    let mut gm_u8 = vec![0u8; (gw * gh) as usize];
    for gy in 0..gh {
        for gx in 0..gw {
            let x0 = (gx * 2).min(w - 1);
            let x1 = (x0 + 1).min(w - 1);
            let y0 = (gy * 2).min(h - 1);
            let y1 = (y0 + 1).min(h - 1);
            let avg = 0.25
                * (new_gains[(y0 * w + x0) as usize]
                    + new_gains[(y0 * w + x1) as usize]
                    + new_gains[(y1 * w + x0) as usize]
                    + new_gains[(y1 * w + x1) as usize]);
            let norm = ((avg - g_min) / span).clamp(0.0, 1.0);
            gm_u8[(gy * gw + gx) as usize] = (norm * 255.0).round() as u8;
        }
    }

    let base_jpg = encode_jpeg_rgb(w, h, &new_base, 92);
    let gm_jpg = encode_jpeg_gray(gw, gh, &gm_u8, 94);

    let xmp = format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gainmap/1.0/\"\n    hdrgm:Version=\"1.0\" hdrgm:GainMapMin=\"{g_min:.6}\" hdrgm:GainMapMax=\"{g_max:.6}\"\n    hdrgm:Gamma=\"1.000000\" hdrgm:OffsetSDR=\"0.000000\" hdrgm:OffsetHDR=\"0.000000\"\n    hdrgm:HDRCapacityMin=\"0.000000\" hdrgm:HDRCapacityMax=\"{:.6}\"\n    hdrgm:BaseRenditionIsHDR=\"False\">\n   <Container:Directory>\n    <rdf:Seq>\n     <rdf:li rdf:parseType=\"Resource\">\n      <Container:Item Item:Semantic=\"Primary\" Item:Mime=\"image/jpeg\"/>\n     </rdf:li>\n     <rdf:li rdf:parseType=\"Resource\">\n      <Container:Item Item:Semantic=\"GainMap\" Item:Mime=\"image/jpeg\" Item:Length=\"{}\"/>\n     </rdf:li>\n    </rdf:Seq>\n   </Container:Directory>\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>",
        meta.hdr_capacity_max,
        gm_jpg.len()
    );

    let mut file: Vec<u8> = Vec::new();
    file.write_all(&base_jpg[..2]).unwrap(); // SOI

    // APP1 XMP
    let xmp_full = format!("http://ns.adobe.com/xap/1.0/\0{xmp}");
    file.write_all(&[0xFF, 0xE1]).unwrap();
    file.write_all(&((xmp_full.len() + 2) as u16).to_be_bytes())
        .unwrap();
    file.write_all(xmp_full.as_bytes()).unwrap();

    // Preserved ICC APP2 chunks
    for payload in &icc_segments {
        file.write_all(&[0xFF, 0xE2]).unwrap();
        file.write_all(&((payload.len() + 2) as u16).to_be_bytes())
            .unwrap();
        file.write_all(payload).unwrap();
    }

    // APP2 MPF
    let app2_payload_start = file.len() + 2 + 2;
    let tiff_start = app2_payload_start + 4;
    let app2_len = 4 + 8 + 2 + 12 * 2 + 4 + 16 * 2;
    let gm_abs = app2_payload_start + app2_len + (base_jpg.len() - 2);
    let gm_off = (gm_abs - tiff_start) as u32;

    let mut mpf: Vec<u8> = Vec::new();
    mpf.extend_from_slice(b"MPF\0");
    mpf.extend_from_slice(b"II");
    mpf.extend_from_slice(&42u16.to_le_bytes());
    mpf.extend_from_slice(&8u32.to_le_bytes());
    mpf.extend_from_slice(&2u16.to_le_bytes());
    mpf.extend_from_slice(&0xB001u16.to_le_bytes());
    mpf.extend_from_slice(&4u16.to_le_bytes());
    mpf.extend_from_slice(&1u32.to_le_bytes());
    mpf.extend_from_slice(&2u32.to_le_bytes());
    let mpentry_off = 8 + 2 + 12 * 2 + 4;
    mpf.extend_from_slice(&0xB002u16.to_le_bytes());
    mpf.extend_from_slice(&7u16.to_le_bytes());
    mpf.extend_from_slice(&32u32.to_le_bytes());
    mpf.extend_from_slice(&(mpentry_off as u32).to_le_bytes());
    mpf.extend_from_slice(&0u32.to_le_bytes());
    for (size, off) in [(base_jpg.len() as u32, 0u32), (gm_jpg.len() as u32, gm_off)] {
        mpf.extend_from_slice(&0u32.to_le_bytes());
        mpf.extend_from_slice(&size.to_le_bytes());
        mpf.extend_from_slice(&off.to_le_bytes());
        mpf.extend_from_slice(&0u16.to_le_bytes());
        mpf.extend_from_slice(&0u16.to_le_bytes());
    }
    file.write_all(&[0xFF, 0xE2]).unwrap();
    file.write_all(&((mpf.len() + 2) as u16).to_be_bytes())
        .unwrap();
    file.write_all(&mpf).unwrap();

    file.write_all(&base_jpg[2..]).unwrap();
    file.write_all(&gm_jpg).unwrap();

    std::fs::write(out_path, &file).unwrap();
    println!(
        "rebalanced {in_path} -> {out_path}: {w}x{h}, gain [{g_min:+.3} .. {g_max:+.3}] EV, base {} B, gm {} B ({gw}x{gh})",
        base_jpg.len(),
        gm_jpg.len()
    );
}

/// IEEE 802.3 CRC32 for PNG chunks.
fn png_crc32(chunk_type: &[u8; 4], data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in chunk_type.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Append a valid PNG chunk `(length, type, data, crc32)` to `out`.
fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    out.extend_from_slice(&png_crc32(chunk_type, data).to_be_bytes());
}

/// Insert `extra_chunks` into a valid PNG byte stream right before the first
/// chunk whose type equals `before_type` (e.g. `b"IDAT"` or `b"IEND"`).
fn inject_png_chunks(png: &[u8], before_type: &[u8; 4], extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    assert!(png.len() > 8 && &png[..8] == b"\x89PNG\r\n\x1a\n");
    let mut out = Vec::with_capacity(png.len() + 4096);
    out.extend_from_slice(&png[..8]);
    let mut off = 8usize;
    let mut inserted = false;
    while off + 12 <= png.len() {
        let len = u32::from_be_bytes(png[off..off + 4].try_into().unwrap()) as usize;
        let ctype: &[u8; 4] = png[off + 4..off + 8].try_into().unwrap();
        let total = 12 + len;
        if !inserted && ctype == before_type {
            for &(t, d) in extra {
                write_png_chunk(&mut out, t, d);
            }
            inserted = true;
        }
        out.extend_from_slice(&png[off..off + total]);
        off += total;
    }
    out
}

/// Convert an Ultra-HDR JPEG into an Android 16 / Skia-style HDR PNG (`gmAP` + `gdAT`
/// PNG-in-PNG encapsulation with ISO 21496-1 binary metadata).
fn convert_to_hdr_png(in_path: &str, out_path: &str) {
    use hdrmapviewer::colorspace::ColorPrimaries;
    use hdrmapviewer::{iso21496_meta, model};
    use image::ImageEncoder;

    let img = model::load(std::path::Path::new(in_path)).expect("decode input Ultra-HDR image");
    let meta = img
        .metadata
        .as_ref()
        .expect("input image has no gain map metadata");
    let gm = img.gain_map.as_ref().expect("input image has no gain map");

    // 1. Encode SDR base RGB as PNG
    let (w, h) = img.base.dimensions();
    let mut base_png = Vec::new();
    image::codecs::png::PngEncoder::new(&mut base_png)
        .write_image(img.base.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .expect("encode base PNG");

    // Add cICP chunk before IDAT if Display P3 or BT.2020 (PNG 3rd Edition)
    let cicp: Option<[u8; 4]> = match img.base_primaries() {
        ColorPrimaries::DisplayP3 => Some([12, 13, 0, 1]),
        ColorPrimaries::Bt2020 => Some([9, 13, 0, 1]),
        ColorPrimaries::Srgb => Some([1, 13, 0, 1]),
        _ => None,
    };
    if let Some(c) = cicp {
        base_png = inject_png_chunks(&base_png, b"IDAT", &[(b"cICP", &c)]);
    }

    // 2. Encode gain map at its native resolution as PNG + inner `gmAP` ISO 21496-1 chunk
    let gw = gm.native_width.max(1);
    let gh = gm.native_height.max(1);
    let mut gm_png = Vec::new();
    if let Some(rgb_gm) = &gm.rgb_samples {
        // Resample down to native resolution if needed
        let mut raw = vec![0u8; (gw * gh * 3) as usize];
        for y in 0..gh {
            let sy = ((y as f32 + 0.5) * h as f32 / gh as f32) as u32;
            let sy = sy.min(h - 1);
            for x in 0..gw {
                let sx = ((x as f32 + 0.5) * w as f32 / gw as f32) as u32;
                let sx = sx.min(w - 1);
                let s = rgb_gm[(sy * w + sx) as usize];
                let d = ((y * gw + x) * 3) as usize;
                raw[d] = (s[0].clamp(0.0, 1.0) * 255.0).round() as u8;
                raw[d + 1] = (s[1].clamp(0.0, 1.0) * 255.0).round() as u8;
                raw[d + 2] = (s[2].clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        image::codecs::png::PngEncoder::new(&mut gm_png)
            .write_image(&raw, gw, gh, image::ExtendedColorType::Rgb8)
            .expect("encode RGB gain map PNG");
    } else {
        let mut raw = vec![0u8; (gw * gh) as usize];
        for y in 0..gh {
            let sy = ((y as f32 + 0.5) * h as f32 / gh as f32) as u32;
            let sy = sy.min(h - 1);
            for x in 0..gw {
                let sx = ((x as f32 + 0.5) * w as f32 / gw as f32) as u32;
                let sx = sx.min(w - 1);
                let s = gm.samples[(sy * w + sx) as usize];
                raw[(y * gw + x) as usize] = (s.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        image::codecs::png::PngEncoder::new(&mut gm_png)
            .write_image(&raw, gw, gh, image::ExtendedColorType::L8)
            .expect("encode mono gain map PNG");
    }

    let iso_bytes = img.iso21496_raw.clone().unwrap_or_else(|| {
        iso21496_meta::write_annex_c2_mono(
            meta.gain_map_min as f64,
            meta.gain_map_max as f64,
            meta.gamma as f64,
            meta.offset_sdr as f64,
            meta.offset_hdr as f64,
            meta.hdr_capacity_min as f64,
            meta.hdr_capacity_max as f64,
        )
    });
    let gm_png_with_meta = inject_png_chunks(&gm_png, b"IDAT", &[(b"gmAP", &iso_bytes)]);

    // 3. Inject outer `gmAP` (4-byte ISO version header 0/0) + `gdAT` (nested gain-map PNG)
    let version_header = [0u8, 0, 0, 0];
    let final_png = inject_png_chunks(
        &base_png,
        b"IEND",
        &[(b"gmAP", &version_header), (b"gdAT", &gm_png_with_meta)],
    );

    if let Some(parent) = std::path::Path::new(out_path).parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    std::fs::write(out_path, &final_png).expect("write output HDR PNG");
    println!(
        "wrote {out_path}: {w}x{h} PNG ({} B), gain map {gw}x{gh} ({} B in gdAT), ISO 21496-1 ({} B in gmAP)",
        final_png.len(),
        gm_png_with_meta.len(),
        iso_bytes.len()
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(|s| s.as_str()) == Some("--to-hdr-png") {
        if args.len() != 3 {
            eprintln!("usage: make_sample --to-hdr-png <in.jpg> <out.png>");
            std::process::exit(2);
        }
        convert_to_hdr_png(&args[1], &args[2]);
        return;
    }
    if args.first().map(|s| s.as_str()) == Some("--rebalance-signed") {
        if args.len() != 3 {
            eprintln!("usage: make_sample --rebalance-signed <in.jpg> <out.jpg>");
            std::process::exit(2);
        }
        rebalance_signed(&args[1], &args[2]);
        return;
    }
    if args.is_empty() {
        eprintln!(
            "usage: make_sample <output.jpg> [width] [height] [exif-orientation 1-8] [colorspace: srgb|p3|adobe|bt2020|romm]"
        );
        std::process::exit(2);
    }
    let out_path = &args[0];
    let w = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(320);
    let h = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(240);
    let orientation: u16 = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(1);
    let cs_arg = args.get(4).map(|s| s.to_ascii_lowercase());
    let icc_name: Option<&str> = match cs_arg.as_deref() {
        Some("bt2020") | Some("rec2020") => Some("Rec. 2020"),
        Some("romm") | Some("prophoto") => Some("ROMM RGB (ProPhoto)"),
        Some("adobe") | Some("adobergb") => Some("Adobe RGB (1998)"),
        Some("p3") | Some("displayp3") => Some("Display P3"),
        _ => None,
    };

    let mut base = vec![0u8; (w * h * 3) as usize];
    let gw = (w / 4).max(1);
    let gh = (h / 4).max(1);
    let mut gm = vec![0u8; (gw * gh) as usize];

    if icc_name.is_some() {
        // Wide-gamut + HDR test chart:
        // - Top 22%: neutral gray ramp (left = SDR, right = HDR)
        // - Middle 53%: full hue x saturation sweep in target primaries (left = SDR, right = HDR)
        // - Bottom 25%: 6 saturated primary/secondary patches with HDR highlight spots
        for y in 0..h {
            let yn = y as f32 / (h - 1).max(1) as f32;
            for x in 0..w {
                let xn = x as f32 / (w - 1).max(1) as f32;
                let rgb = if yn < 0.22 {
                    let g = (xn * 255.0).round() as u8;
                    [g, g, g]
                } else if yn < 0.75 {
                    let ty = (yn - 0.22) / 0.53;
                    let hue = xn * 360.0;
                    let sat = (1.0 - (ty - 0.5).abs() * 2.0).clamp(0.0, 1.0);
                    let val = 0.85;
                    let c = hsv_to_rgb(hue, sat, val);
                    [
                        (c[0] * 255.0).round() as u8,
                        (c[1] * 255.0).round() as u8,
                        (c[2] * 255.0).round() as u8,
                    ]
                } else {
                    const PATCHES: [[u8; 3]; 6] = [
                        [245, 10, 10],
                        [10, 245, 10],
                        [10, 10, 245],
                        [10, 245, 245],
                        [245, 10, 245],
                        [245, 245, 10],
                    ];
                    let idx = ((xn * 6.0) as usize).min(5);
                    PATCHES[idx]
                };
                let i = ((y * w + x) * 3) as usize;
                base[i] = rgb[0];
                base[i + 1] = rgb[1];
                base[i + 2] = rgb[2];
            }
        }
        for y in 0..gh {
            let yn = y as f32 / (gh - 1).max(1) as f32;
            for x in 0..gw {
                let xn = x as f32 / (gw - 1).max(1) as f32;
                let val = if yn < 0.75 {
                    if xn > 0.52 {
                        220
                    } else {
                        0
                    }
                } else {
                    // Centered HDR spot inside each of the 6 bottom patches
                    let cell_x = (xn * 6.0).fract() - 0.5;
                    let cell_y = (yn - 0.875) / 0.125;
                    if cell_x * cell_x + cell_y * cell_y < 0.18 {
                        255
                    } else {
                        0
                    }
                };
                gm[(y * gw + x) as usize] = val;
            }
        }
    } else {
        // Default legacy synthetic image: gradient + bright HDR spot (top right)
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 3) as usize;
                base[i] = (x * 255 / w) as u8; // R gradient
                base[i + 1] = (y * 255 / h) as u8; // G gradient
                base[i + 2] = 60;
                let dx = x as i32 - w as i32 * 3 / 4;
                let dy = y as i32 - h as i32 / 4;
                if dx * dx + dy * dy < (w.min(h) / 8) as i32 * (w.min(h) / 8) as i32 {
                    base[i] = 255;
                    base[i + 1] = 255;
                    base[i + 2] = 255;
                }
            }
        }
        for y in 0..gh {
            for x in 0..gw {
                let i = (y * gw + x) as usize;
                let dx = x as i32 - gw as i32 * 3 / 4;
                let dy = y as i32 - gh as i32 / 4;
                let d2 = dx * dx + dy * dy;
                let r = (gw.min(gh) / 8) as i32;
                gm[i] = if d2 < r * r { 255 } else { 40 };
            }
        }
    }

    let base_jpg = encode_jpeg_rgb(w, h, &base, 90);
    let gm_jpg = encode_jpeg_gray(gw, gh, &gm, 90);

    // ---- assemble Ultra HDR JPEG ----
    let gain_map_max = 2.0f32; // log2
    let xmp = format!(
        "<?xpacket begin=\"\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\n<x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\n <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\n  <rdf:Description rdf:about=\"\" xmlns:hdrgm=\"http://ns.adobe.com/hdr-gainmap/1.0/\"\n    hdrgm:Version=\"1.0\" hdrgm:GainMapMin=\"0.000000\" hdrgm:GainMapMax=\"{gain_map_max:.6}\"\n    hdrgm:Gamma=\"1.000000\" hdrgm:OffsetSDR=\"0.000000\" hdrgm:OffsetHDR=\"0.000000\"\n    hdrgm:HDRCapacityMin=\"0.000000\" hdrgm:HDRCapacityMax=\"{gain_map_max:.6}\"\n    hdrgm:BaseRenditionIsHDR=\"False\">\n   <Container:Directory>\n    <rdf:Seq>\n     <rdf:li rdf:parseType=\"Resource\">\n      <Container:Item Item:Semantic=\"Primary\" Item:Mime=\"image/jpeg\"/>\n     </rdf:li>\n     <rdf:li rdf:parseType=\"Resource\">\n      <Container:Item Item:Semantic=\"GainMap\" Item:Mime=\"image/jpeg\" Item:Length=\"{}\"/>\n     </rdf:li>\n    </rdf:Seq>\n   </Container:Directory>\n  </rdf:Description>\n </rdf:RDF>\n</x:xmpmeta>\n<?xpacket end=\"w\"?>",
        gm_jpg.len()
    );

    // file layout: SOI + [APP1 Exif] + APP1 XMP + APP2 MPF + rest of base JPEG + gain map JPEG
    let mut file: Vec<u8> = Vec::new();
    file.write_all(&base_jpg[..2]).unwrap(); // SOI

    // APP1 Exif with Orientation tag (optional)
    if orientation != 1 {
        let mut exif: Vec<u8> = Vec::new();
        exif.extend_from_slice(b"Exif\0\0");
        exif.extend_from_slice(b"II");
        exif.extend_from_slice(&42u16.to_le_bytes());
        exif.extend_from_slice(&8u32.to_le_bytes());
        exif.extend_from_slice(&1u16.to_le_bytes()); // 1 IFD entry
        exif.extend_from_slice(&0x0112u16.to_le_bytes()); // Orientation
        exif.extend_from_slice(&3u16.to_le_bytes()); // SHORT
        exif.extend_from_slice(&1u32.to_le_bytes());
        exif.extend_from_slice(&orientation.to_le_bytes());
        exif.extend_from_slice(&0u16.to_le_bytes());
        exif.extend_from_slice(&0u32.to_le_bytes());
        file.write_all(&[0xFF, 0xE1]).unwrap();
        file.write_all(&((exif.len() + 2) as u16).to_be_bytes())
            .unwrap();
        file.write_all(&exif).unwrap();
    }

    // APP1 XMP
    let xmp_full = format!("http://ns.adobe.com/xap/1.0/\0{xmp}");
    file.write_all(&[0xFF, 0xE1]).unwrap();
    file.write_all(&((xmp_full.len() + 2) as u16).to_be_bytes())
        .unwrap();
    file.write_all(xmp_full.as_bytes()).unwrap();

    // Optional APP2 ICC_PROFILE
    if let Some(name) = icc_name {
        let icc = make_minimal_icc(name);
        let mut payload = Vec::with_capacity(14 + icc.len());
        payload.extend_from_slice(b"ICC_PROFILE\0");
        payload.push(1); // chunk 1
        payload.push(1); // of 1
        payload.extend_from_slice(&icc);
        file.write_all(&[0xFF, 0xE2]).unwrap();
        file.write_all(&((payload.len() + 2) as u16).to_be_bytes())
            .unwrap();
        file.write_all(&payload).unwrap();
    }

    // APP2 MPF (entry offsets relative to TIFF header start)
    let app2_payload_start = file.len() + 2 + 2; // after marker + length field
    let tiff_start = app2_payload_start + 4; // after "MPF\0"
    let app2_len = 4 + 8 + 2 + 12 * 2 + 4 + 16 * 2; // magic+TIFF hdr+count+2 entries+next+2 MPEntries
                                                    // base_jpg[2..] (without SOI) is written right after the APP2 MPF segment.
    let gm_abs = app2_payload_start + app2_len + (base_jpg.len() - 2);
    let gm_off = (gm_abs - tiff_start) as u32;

    let mut mpf: Vec<u8> = Vec::new();
    mpf.extend_from_slice(b"MPF\0");
    mpf.extend_from_slice(b"II");
    mpf.extend_from_slice(&42u16.to_le_bytes());
    mpf.extend_from_slice(&8u32.to_le_bytes()); // IFD0 at 8
    mpf.extend_from_slice(&2u16.to_le_bytes()); // 2 entries
                                                // tag 0xB001 NumberOfImages = 2
    mpf.extend_from_slice(&0xB001u16.to_le_bytes());
    mpf.extend_from_slice(&4u16.to_le_bytes());
    mpf.extend_from_slice(&1u32.to_le_bytes());
    mpf.extend_from_slice(&2u32.to_le_bytes());
    // tag 0xB002 MPEntry -> offset 8+2+24+4 = 38
    let mpentry_off = 8 + 2 + 12 * 2 + 4;
    mpf.extend_from_slice(&0xB002u16.to_le_bytes());
    mpf.extend_from_slice(&7u16.to_le_bytes());
    mpf.extend_from_slice(&32u32.to_le_bytes());
    mpf.extend_from_slice(&(mpentry_off as u32).to_le_bytes());
    mpf.extend_from_slice(&0u32.to_le_bytes()); // next IFD
                                                // MP entries: primary image (offset 0 = this file), then gain map
    for (size, off) in [(base_jpg.len() as u32, 0u32), (gm_jpg.len() as u32, gm_off)] {
        mpf.extend_from_slice(&0u32.to_le_bytes()); // attributes
        mpf.extend_from_slice(&size.to_le_bytes());
        mpf.extend_from_slice(&off.to_le_bytes());
        mpf.extend_from_slice(&0u16.to_le_bytes());
        mpf.extend_from_slice(&0u16.to_le_bytes());
    }
    file.write_all(&[0xFF, 0xE2]).unwrap();
    file.write_all(&((mpf.len() + 2) as u16).to_be_bytes())
        .unwrap();
    file.write_all(&mpf).unwrap();

    // rest of base JPEG (after its SOI) + gain map image
    file.write_all(&base_jpg[2..]).unwrap();
    file.write_all(&gm_jpg).unwrap();

    std::fs::write(out_path, &file).unwrap();
    println!(
        "wrote {out_path}: {w}x{h}, base {} bytes, gain map {} bytes ({gw}x{gh}), exif orientation {orientation}",
        base_jpg.len(),
        gm_jpg.len()
    );
}
