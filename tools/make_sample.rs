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

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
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
