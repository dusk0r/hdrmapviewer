//! Integration tests for the AVIF, HEIF/HEIC, and JPEG XL backends.
//! All test images are derived solely from the user's own anonymized photos
//! in `samples/ultrahdr/` via `cargo run --bin prepare_samples`.

use hdrmapviewer::{analyze, model, render::ViewMode};
use std::path::PathBuf;

fn sample(rel: &str) -> Vec<u8> {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("samples")
        .join(rel);
    std::fs::read(&p).unwrap_or_else(|e| panic!("sample {rel}: {e}"))
}

#[test]
fn avif_sdr_decodes_without_gain_map() {
    let data = sample("avif/sample_sdr.avif");
    let img = model::load_from_bytes("sample_sdr.avif", &data).expect("AVIF SDR decode");
    assert_eq!(img.format, "AVIF");
    assert!(img.base.width() > 100 && img.base.height() > 100);
    assert!(img.metadata.is_none());
    assert!(img.gain_map.is_none());
    let a = analyze::analyze(&img);
    assert!(a.max_log2_gain <= 0.0);
}

#[test]
fn png_ultrahdr_gmap_gdat_end_to_end() {
    // real Android-style HDR screenshot: SDR PNG + gmAP + gdAT (embedded gain-map PNG)
    let data = sample("png/sample_ultrahdr.png");
    let img = model::load_from_bytes("sample_ultrahdr.png", &data).expect("PNG Ultra-HDR decode");
    assert_eq!(img.format, "PNG");
    assert_eq!(model::sniff(&data), model::Format::Png);
    let m = img.metadata.as_ref().expect("gmAP metadata missing");
    assert!(
        (m.gain_map_max - 2.3).abs() < 0.05,
        "gain_map_max = {}",
        m.gain_map_max
    );
    assert!(!m.multichannel);
    let g = img.gain_map.as_ref().expect("gain map pixels missing");
    assert_eq!((g.width, g.height), (img.base.width(), img.base.height()));
    assert_eq!((g.native_width, g.native_height), (1000, 462));
    assert_eq!(
        img.base_primaries(),
        hdrmapviewer::colorspace::ColorPrimaries::DisplayP3
    );
    assert!(img.gain_map_bytes.is_some_and(|n| n > 1000));
    assert!(img.gain_map_size_percent().is_some());
    let a = analyze::analyze(&img);
    assert!(a.hdr_pixel_count > 0, "expected HDR pixels in the sample");
    for mode in ViewMode::ALL {
        let r = hdrmapviewer::render::render(&img, mode, a.hdr_axis_max);
        assert_eq!(r.dimensions(), img.base.dimensions());
    }
}

#[test]
fn avif_ultrahdr_tmap_end_to_end() {
    let data = sample("avif/sample_ultrahdr.avif");
    let img = model::load_from_bytes("sample_ultrahdr.avif", &data).expect("AVIF Ultra-HDR decode");
    assert_eq!(img.format, "AVIF");
    let m = img.metadata.as_ref().expect("tmap metadata missing");
    assert!(
        (m.gain_map_max - 2.0).abs() < 0.05 || (m.gain_map_max - 2.3).abs() < 0.05,
        "unexpected gain_map_max = {}",
        m.gain_map_max
    );
    assert!(m.hdr_capacity_max >= 1.9);
    assert!(!m.multichannel);
    let g = img.gain_map.as_ref().expect("gain map pixels missing");
    assert_eq!((g.width, g.height), (img.base.width(), img.base.height()));
    assert!(img.gain_map_bytes.is_some_and(|n| n > 100));
    assert!(img.gain_map_size_percent().is_some());
    let a = analyze::analyze(&img);
    assert!(a.pixel_count > 0);
    assert!(a.hdr_pixel_count > 0);
    for mode in ViewMode::ALL {
        let r = hdrmapviewer::render::render(&img, mode, a.hdr_axis_max);
        assert_eq!(r.dimensions(), img.base.dimensions());
    }
}

#[test]
fn jxl_sdr_decodes_without_gain_map() {
    let data = sample("jxl/sample_sdr.jxl");
    let img = model::load_from_bytes("sample_sdr.jxl", &data).expect("JXL SDR decode");
    assert_eq!(img.format, "JPEG XL");
    assert!(img.base.width() > 100 && img.base.height() > 100);
    assert!(img.metadata.is_none());
    assert!(img.gain_map.is_none());
}

#[test]
fn jxl_ultrahdr_jhgm_end_to_end() {
    let data = sample("jxl/sample_ultrahdr.jxl");
    let img = model::load_from_bytes("sample_ultrahdr.jxl", &data).expect("JXL Ultra-HDR decode");
    assert_eq!(img.format, "JPEG XL");
    let m = img.metadata.as_ref().expect("jhgm metadata missing");
    assert!((m.gain_map_max - 2.3).abs() < 0.02);
    assert!((m.hdr_capacity_max - 2.3).abs() < 0.02);
    assert!(!m.multichannel);
    let g = img.gain_map.as_ref().expect("gain map pixels missing");
    assert_eq!((g.width, g.height), (img.base.width(), img.base.height()));
    assert!(img.gain_map_bytes.is_some_and(|n| n > 100));
    let a = analyze::analyze(&img);
    assert!(a.hdr_pixel_count > 0);
    for mode in ViewMode::ALL {
        let r = hdrmapviewer::render::render(&img, mode, a.hdr_axis_max);
        assert_eq!(r.dimensions(), img.base.dimensions());
    }
}

#[test]
fn heif_sdr_decodes_without_gain_map() {
    let data = sample("heic/sample_sdr.heic");
    let img = model::load_from_bytes("sample_sdr.heic", &data).expect("HEIF SDR decode");
    assert_eq!(img.format, "HEIF");
    assert!(img.base.width() > 100 && img.base.height() > 100);
    assert_eq!(img.color_space.as_deref(), Some("sRGB (nclx)"));
    assert!(img.metadata.is_none());
    assert!(img.gain_map.is_none());
}

#[test]
fn heif_ultrahdr_tmap_400_monochrome_end_to_end() {
    let data = sample("heic/sample_ultrahdr_tmap.heic");
    let img = model::load_from_bytes("sample_ultrahdr_tmap.heic", &data).expect("HEIF tmap decode");
    assert_eq!(img.format, "HEIF");
    assert_eq!(img.color_space.as_deref(), Some("sRGB (nclx)"));
    let m = img.metadata.as_ref().expect("tmap metadata missing");
    assert!((m.gain_map_max - 2.3).abs() < 0.02);
    assert!((m.hdr_capacity_max - 2.3).abs() < 0.02);
    assert!(!m.multichannel);
    let g = img
        .gain_map
        .as_ref()
        .expect("4:0:0 monochrome gain map pixels missing");
    assert_eq!((g.width, g.height), (img.base.width(), img.base.height()));
    assert!(img.gain_map_bytes.is_some_and(|n| n > 100));
    assert!(img.gain_map_size_percent().is_some());
    let a = analyze::analyze(&img);
    assert!(a.hdr_pixel_count > 0);
    for mode in ViewMode::ALL {
        let r = hdrmapviewer::render::render(&img, mode, a.hdr_axis_max);
        assert_eq!(r.dimensions(), img.base.dimensions());
    }
}

#[test]
fn heif_apple_gainmap_400_monochrome_end_to_end() {
    let data = sample("heic/sample_apple_gainmap.heic");
    let img =
        model::load_from_bytes("sample_apple_gainmap.heic", &data).expect("HEIF Apple decode");
    assert_eq!(img.format, "HEIF");
    let m = img.metadata.as_ref().expect("Apple HDR metadata missing");
    assert!((m.hdr_capacity_max - 2.3).abs() < 0.02);
    assert!(!m.multichannel);
    let g = img
        .gain_map
        .as_ref()
        .expect("4:0:0 Apple gain map pixels missing");
    assert_eq!((g.width, g.height), (img.base.width(), img.base.height()));
    let a = analyze::analyze(&img);
    assert!(a.hdr_pixel_count > 0);
    for mode in ViewMode::ALL {
        let r = hdrmapviewer::render::render(&img, mode, a.hdr_axis_max);
        assert_eq!(r.dimensions(), img.base.dimensions());
    }
}

#[test]
fn sniffing_formats() {
    assert_eq!(
        model::sniff(&sample("avif/sample_sdr.avif")),
        model::Format::Avif
    );
    assert_eq!(
        model::sniff(&sample("heic/sample_sdr.heic")),
        model::Format::Heif
    );
    assert_eq!(
        model::sniff(&sample("jxl/sample_sdr.jxl")),
        model::Format::Jxl
    );
    assert_eq!(
        model::sniff(&sample("embedded_sample.jpg")),
        model::Format::Jpeg
    );
}
