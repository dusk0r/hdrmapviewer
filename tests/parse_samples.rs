//! Integration tests against the user's own anonymized sample files.

use hdrmapviewer::colorspace::GainColorSpace;
use hdrmapviewer::jpeg_segments::{self, APP1};
use hdrmapviewer::render::{self, ViewMode};
use hdrmapviewer::{analyze, exif, model};
use std::path::{Path, PathBuf};

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("samples")
}

#[test]
fn ultrahdr_samples_haben_gain_map() {
    let dir = samples().join("ultrahdr");
    let mut count = 0;
    for e in std::fs::read_dir(&dir).expect("samples/ultrahdr fehlt") {
        let p = e.unwrap().path();
        if p.extension().map(|x| x == "jpg").unwrap_or(false) {
            count += 1;
            let img = model::load(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            let m = img
                .metadata
                .clone()
                .unwrap_or_else(|| panic!("hdrgm-Metadaten fehlen: {}", p.display()));
            assert!(
                img.gain_map.is_some(),
                "Gain-Map-Bild fehlt: {}",
                p.display()
            );
            assert!(
                img.gain_map_bytes.is_some_and(|n| n > 100),
                "komprimierte Gain-Map-Grösse fehlt: {}",
                p.display()
            );
            let pct = img.gain_map_size_percent().expect("Prozentangabe fehlt");
            assert!(
                pct > 0.0 && pct < 100.0,
                "Prozentangabe unplausibel: {pct} ({})",
                p.display()
            );
            assert_eq!(
                img.file_bytes,
                std::fs::metadata(&p).unwrap().len() as usize
            );
            assert!(
                (m.gain_map_max - 2.3).abs() < 0.01,
                "GainMapMax unerwartet: {} ({})",
                m.gain_map_max,
                p.display()
            );
            assert!(img.base.width() > 100 && img.base.height() > 100);
            let a = analyze::analyze(&img);
            assert!(a.max_log2_gain > 0.0, "kein positiver Gain gefunden");
            assert!(
                a.max_hdr_log2_lum > 0.0,
                "keine HDR-Helligkeit über SDR-Weiss"
            );
            assert!(img.iso21496_raw.is_some(), "ISO-21496-1-APP2 fehlt");
        }
    }
    assert!(
        count >= 3,
        "mindestens 3 Ultra-HDR-Samples erwartet, {count} gefunden"
    );
}

#[test]
fn embedded_sample_ist_kompakt_und_gueltig() {
    let p = samples().join("embedded_sample.jpg");
    let img = model::load(&p).expect("embedded_sample.jpg decode");
    assert_eq!(img.format, "JPEG");
    assert!(img.base.width().max(img.base.height()) <= 1280);
    assert!(img.file_bytes < 300_000, "embedded sample zu gross");
    let m = img.metadata.as_ref().expect("Metadaten fehlen");
    assert!((m.gain_map_max - 2.3).abs() < 0.01);
    assert!(img.gain_map.is_some());
    assert!(img.iso21496_raw.is_some());
    let a = analyze::analyze(&img);
    assert!(a.hdr_pixel_count > 0);
}

#[test]
fn rgb_3kanal_gainmap_jpeg_wird_erkannt() {
    let p = samples().join("ultrahdr_rgb/sample_p3_from_srgb.jpg");
    let img = model::load(&p).expect("sample_p3_from_srgb.jpg decode");
    assert_eq!(img.format, "JPEG");
    assert_eq!(img.color_space.as_deref(), Some("sRGB (EXIF)"));
    assert!(
        img.alt_color_space
            .as_deref()
            .is_some_and(|s| s.contains("P3")),
        "Display-P3-Alternate-Farbraum fehlt: {:?}",
        img.alt_color_space
    );
    assert_eq!(img.gain_color_space(), GainColorSpace::AlternateDisplayP3);
    let m = img.metadata.as_ref().expect("Metadaten fehlen");
    assert!(
        m.multichannel,
        "3-Kanal-RGB-Gain-Map nicht als mehrkanalig erkannt"
    );
    assert!(!m.use_base_colour_space);
    let chs = m.channels.expect("3 Kanal-Parameter fehlen");
    assert!(
        chs[1].gain_map_min < -0.5,
        "erwarteter negativer Gruen-Gain fuer P3-Rekonstruktion: {}",
        chs[1].gain_map_min
    );
    assert_eq!(
        img.iso21496_raw.as_ref().map(|v| v.len()),
        Some(141),
        "3-Kanal ISO-21496-1 Annex C.2 muss 141 Bytes haben"
    );
    let gm = img.gain_map.as_ref().expect("Gain Map fehlt");
    assert!(gm.rgb_samples.is_some(), "RGB-Samples der Gain Map fehlen");

    let a = analyze::analyze(&img);
    assert!(a.hdr_pixel_count > 0);
    assert!(
        a.wide_gamut_pixel_count > 1000,
        "3-Kanal P3-Gain-Map sollte Wide-Gamut-Pixel wiederherstellen, nur {} gefunden",
        a.wide_gamut_pixel_count
    );
    assert!(
        a.cie_grid.iter().copied().sum::<u32>() > 100_000,
        "CIE-xy-Grid sollte befuellt sein"
    );
    // Gain-Map view must render colored pixels (R != G or G != B)
    let gm_view = render::render(&img, ViewMode::GainMapGray, a.hdr_axis_max);
    let colored_px = gm_view
        .pixels()
        .filter(|px| px.0[0].abs_diff(px.0[1]) > 10 || px.0[1].abs_diff(px.0[2]) > 10)
        .count();
    assert!(
        colored_px > 1000,
        "erwartete farbige 3-Kanal-Gain-Map-Pixel, nur {colored_px} gefunden"
    );
    // Wide-Gamut highlight must pop colored pixels over the grayscale backdrop
    let wg_view = render::render(&img, ViewMode::OverlayWideGamutHighlight, a.hdr_axis_max);
    let wg_colored = wg_view
        .pixels()
        .filter(|px| px.0[0].abs_diff(px.0[1]) > 15 || px.0[1].abs_diff(px.0[2]) > 15)
        .count();
    assert!(
        wg_colored > 1000,
        "erwartete farbige Wide-Gamut-Leuchten-Pixel, nur {wg_colored} gefunden"
    );
    for mode in ViewMode::ALL {
        let r = render::render(&img, mode, a.hdr_axis_max);
        assert_eq!(r.dimensions(), img.base.dimensions());
    }
}

#[test]
fn sdr_samples_ohne_gain_map() {
    let dir = samples().join("sdr");
    let mut count = 0;
    for e in std::fs::read_dir(&dir).expect("samples/sdr fehlt") {
        let p = e.unwrap().path();
        if p.extension().map(|x| x == "jpg").unwrap_or(false) {
            count += 1;
            let img = model::load(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
            assert!(
                img.metadata.is_none(),
                "unerwartete Metadaten: {}",
                p.display()
            );
            assert!(
                img.gain_map.is_none(),
                "unerwartete Gain Map: {}",
                p.display()
            );
            let a = analyze::analyze(&img);
            assert!(a.max_log2_gain <= 0.0);
        }
    }
    assert!(count >= 1);
}

#[test]
fn exif_orientation_wird_angewendet() {
    // samples/ultrahdr/sample_01.jpg carries EXIF Orientation = 3 (180° rotation)
    let p = samples().join("ultrahdr/sample_01.jpg");
    let img = model::load(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    assert!(img.gain_map.is_some(), "Gain Map fehlt");
    assert!(
        img.raw_meta.iter().any(|(k, _)| k == "EXIF-Orientierung"),
        "EXIF-Orientierung wurde nicht erkannt/angewendet"
    );
    let a = analyze::analyze(&img);
    assert!(a.max_hdr_log2_lum > 0.0);
}

fn exif_has_gps_or_datetime(tiff: &[u8]) -> bool {
    if tiff.len() < 8 {
        return false;
    }
    let le = match &tiff[0..2] {
        b"II" => true,
        b"MM" => false,
        _ => return false,
    };
    let r16 = |o: usize| -> Option<u16> {
        let b = tiff.get(o..o + 2)?;
        Some(if le {
            u16::from_le_bytes([b[0], b[1]])
        } else {
            u16::from_be_bytes([b[0], b[1]])
        })
    };
    let r32 = |o: usize| -> Option<u32> {
        let b = tiff.get(o..o + 4)?;
        Some(if le {
            u32::from_le_bytes([b[0], b[1], b[2], b[3]])
        } else {
            u32::from_be_bytes([b[0], b[1], b[2], b[3]])
        })
    };
    let Some(ifd0) = r32(4).map(|v| v as usize) else {
        return false;
    };
    let Some(cnt) = r16(ifd0).map(|v| v as usize) else {
        return false;
    };
    for i in 0..cnt {
        let e = ifd0 + 2 + i * 12;
        if let Some(tag) = r16(e) {
            // 0x8825 = GPSInfoIFDPointer, 0x0132 = DateTime, 0x9003/0x9004 = DateTimeOriginal/Digitized
            if matches!(tag, 0x8825 | 0x0132 | 0x9003 | 0x9004) {
                return true;
            }
        }
    }
    false
}

fn collect_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("read_dir") {
        let p = entry.unwrap().path();
        if p.is_dir() {
            collect_files(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}

#[test]
fn samples_enthalten_keine_gps_oder_zeitstempel() {
    let mut files = Vec::new();
    collect_files(&samples(), &mut files);
    assert!(!files.is_empty());

    for p in files {
        let name = p.file_name().unwrap().to_string_lossy();
        assert!(
            !name.starts_with("202"),
            "Dateiname enthält noch Datum: {}",
            p.display()
        );
        let data = std::fs::read(&p).expect("read sample");
        if model::sniff(&data) == model::Format::Jpeg {
            let segs = jpeg_segments::parse_segments(&data).expect("parse jpeg");
            for s in &segs {
                if s.marker == APP1 && s.payload.starts_with(exif::EXIF_MAGIC) {
                    let tiff = &s.payload[exif::EXIF_MAGIC.len()..];
                    assert!(
                        !exif_has_gps_or_datetime(tiff),
                        "GPS oder DateTime noch im EXIF von {}",
                        p.display()
                    );
                }
            }
        }
        // Check header/metadata regions (and full container) for literal EXIF/ISO date strings.
        let text = String::from_utf8_lossy(&data);
        for needle in [
            "2026:08:", "2026:09:", "2026:10:", "2026-08-", "2026-09-", "2026-10-",
        ] {
            assert!(
                !text.contains(needle),
                "Zeitstempel '{needle}' gefunden in {}",
                p.display()
            );
        }
    }
}

#[test]
fn sniffing() {
    assert_eq!(model::sniff(&[0xFF, 0xD8, 0xFF, 0xE0]), model::Format::Jpeg);
    let mut avif = vec![0u8; 12];
    avif[4..8].copy_from_slice(b"ftyp");
    assert_eq!(model::sniff(&avif), model::Format::Avif);
    let jxl = b"\x00\x00\x00\x0C\x4A\x58\x4C\x20\x0D\x0A\x87\x0A";
    assert_eq!(model::sniff(jxl), model::Format::Jxl);
    assert_eq!(model::sniff(b"\xFF\x0A\x00\x00"), model::Format::Jxl);
    assert_eq!(model::sniff(b"hello world!!"), model::Format::Unknown);
}

#[test]
fn synthetische_bt2020_und_romm_samples_werden_erkannt() {
    use hdrmapviewer::colorspace::ColorPrimaries;
    for (file, expected_prim) in [
        ("ultrahdr_rgb/synthetic_bt2020.jpg", ColorPrimaries::Bt2020),
        (
            "ultrahdr_rgb/synthetic_romm_prophoto.jpg",
            ColorPrimaries::ProPhotoRgb,
        ),
    ] {
        let p = samples().join(file);
        let img = model::load(&p).unwrap_or_else(|e| panic!("{file}: {e}"));
        assert_eq!(img.base_primaries(), expected_prim, "{file}");
        assert_eq!(img.hdr_primaries(), expected_prim, "{file}");
        assert!(img.gain_map.is_some(), "{file} braucht Gain Map");
        let a = analyze::analyze(&img);
        assert!(a.hdr_pixel_count > 10_000, "{file}: zu wenige HDR-Pixel");
        assert!(
            a.wide_gamut_pixel_count > 10_000,
            "{file}: zu wenige Wide-Gamut-Pixel"
        );
        assert!(
            a.hdr_and_wide_gamut_count > 5_000,
            "{file}: zu wenige HDR+Wide-Gamut-Pixel"
        );
        // Neutral gray ramp at top-left must remain inside sRGB (0 wide-gamut excess).
        let pi = analyze::pixel_info(&img, 100, 20).unwrap();
        assert!(
            !pi.is_wide_gamut,
            "{file}: neutrales Grau darf kein Wide Gamut sein"
        );
    }
}
