//! Headless CLI: prints the Ultra-HDR analysis of image files.
//! Usage: hdrinfo [--json] <file>...
//!
//! With `--json`, prints a JSON array with one compact object per file
//! (English, machine-readable property names; optional properties are
//! omitted when not applicable).

use hdrmapviewer::analyze::{self, Analysis};
use hdrmapviewer::model::{self, LoadedImage};
use std::path::PathBuf;

// ---------- minimal JSON writer (no extra deps) ----------

fn jstr(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Compact number: integers without decimal point, floats trimmed to 4 places.
fn jnum(v: f64) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 9.0e15 {
        format!("{}", v as i64)
    } else if v.is_finite() {
        let s = format!("{v:.4}");
        let s = s.trim_end_matches('0').trim_end_matches('.');
        s.to_string()
    } else {
        "null".to_string()
    }
}

/// A flat JSON object builder; values are inserted as raw JSON.
#[derive(Default)]
struct Obj {
    fields: Vec<String>,
}

impl Obj {
    fn new() -> Self {
        Self::default()
    }
    fn add(&mut self, key: &str, raw_json: String) -> &mut Self {
        self.fields.push(format!("{}:{}", jstr(key), raw_json));
        self
    }
    fn str(&mut self, key: &str, v: &str) -> &mut Self {
        self.add(key, jstr(v))
    }
    fn num(&mut self, key: &str, v: f64) -> &mut Self {
        self.add(key, jnum(v))
    }
    fn uint(&mut self, key: &str, v: u64) -> &mut Self {
        self.add(key, format!("{v}"))
    }
    fn boolean(&mut self, key: &str, v: bool) -> &mut Self {
        self.add(key, if v { "true" } else { "false" }.to_string())
    }
    /// Optional string: omitted when `None`.
    fn opt_str(&mut self, key: &str, v: Option<&str>) -> &mut Self {
        if let Some(v) = v {
            self.str(key, v);
        }
        self
    }
    /// Optional number: omitted when `None`.
    fn opt_num(&mut self, key: &str, v: Option<f64>) -> &mut Self {
        if let Some(v) = v {
            self.num(key, v);
        }
        self
    }
    fn opt_obj(&mut self, key: &str, v: Option<Obj>) -> &mut Self {
        if let Some(o) = v {
            self.add(key, o.to_string());
        }
        self
    }
    fn render(&self) -> String {
        format!("{{{}}}", self.fields.join(","))
    }
}

impl std::fmt::Display for Obj {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.render())
    }
}

// ---------- JSON report ----------

fn file_report(path: &str, img: &LoadedImage) -> Obj {
    let mut o = Obj::new();
    o.str("file", path);
    o.str("format", &img.format.to_lowercase());
    o.uint("width", img.base.width() as u64);
    o.uint("height", img.base.height() as u64);
    o.opt_str("colorSpace", img.color_space.as_deref());
    o.opt_str("altColorSpace", img.alt_color_space.as_deref());
    o.uint("fileSizeBytes", img.file_bytes as u64);

    let a = analyze::analyze(img);

    // gain map block (optional)
    let gm_obj = img.gain_map.as_ref().map(|g| {
        let mut g_o = Obj::new();
        g_o.uint("nativeWidth", g.native_width as u64);
        g_o.uint("nativeHeight", g.native_height as u64);
        g_o.uint("width", g.width as u64);
        g_o.uint("height", g.height as u64);
        if let Some(m) = &img.metadata {
            g_o.boolean("multichannel", m.multichannel);
        }
        if let Some(n) = img.gain_map_bytes {
            g_o.uint("sizeBytes", n as u64);
        }
        if let Some(p) = img.gain_map_size_percent() {
            g_o.num("sizeIncreasePercent", p as f64);
        }
        g_o
    });
    o.boolean(
        "gainMapPresent",
        img.gain_map.is_some() || img.metadata.is_some(),
    );
    o.opt_obj("gainMap", gm_obj);

    // hdrgm metadata block (optional)
    let meta_obj = img.metadata.as_ref().map(|m| {
        let (cmin, cmax) = analyze::capacity_nits(m);
        let mut m_o = Obj::new();
        m_o.str("version", &m.version);
        m_o.num("gainMapMinLog2", m.gain_map_min as f64);
        m_o.num("gainMapMaxLog2", m.gain_map_max as f64);
        m_o.num("gamma", m.gamma as f64);
        m_o.num("offsetSDR", m.offset_sdr as f64);
        m_o.num("offsetHDR", m.offset_hdr as f64);
        m_o.num("hdrCapacityMinLog2", m.hdr_capacity_min as f64);
        m_o.num("hdrCapacityMaxLog2", m.hdr_capacity_max as f64);
        m_o.num("hdrCapacityMinNits", cmin as f64);
        m_o.num("hdrCapacityMaxNits", cmax as f64);
        m_o.boolean("baseRenditionIsHDR", m.base_rendition_is_hdr);
        match m.weight {
            Some(w) => {
                m_o.num("weight", w as f64);
            }
            None => {
                m_o.add("weight", "null".to_string());
            }
        }
        m_o
    });
    o.opt_obj("hdrgm", meta_obj);

    // analysis block (always present for a successfully loaded image)
    let mut a_o = Obj::new();
    a_o.uint("pixelCount", a.pixel_count as u64);
    a_o.uint("hdrPixelCount", a.hdr_pixel_count as u64);
    a_o.num("hdrPixelPercent", a.hdr_pixel_percent());
    a_o.uint("wideGamutPixelCount", a.wide_gamut_pixel_count as u64);
    a_o.num("wideGamutPixelPercent", a.wide_gamut_pixel_percent());
    a_o.uint(
        "hdrAndWideGamutPixelCount",
        a.hdr_and_wide_gamut_count as u64,
    );
    a_o.num("maxNits", a.max_nits() as f64);
    a_o.num("maxLog2Lum", a.max_hdr_log2_lum as f64);
    a_o.num("p99Nits", a.p99_nits() as f64);
    a_o.num("p999Nits", a.p999_nits() as f64);
    a_o.num("hdrAxisMinLog2", a.hdr_axis_min as f64);
    a_o.num("hdrAxisMaxLog2", a.hdr_axis_max as f64);
    a_o.num("gainMinLog2", a.min_log2_gain as f64);
    a_o.num("gainMeanLog2", a.mean_log2_gain());
    a_o.num("gainMaxLog2", a.max_log2_gain as f64);
    a_o.uint("gainSampleMin", a.gain_sample_min as u64);
    a_o.uint("gainSampleMax", a.gain_sample_max as u64);
    o.add("analysis", a_o.to_string());

    // optional raw facts from raw_meta
    for (k, v) in &img.raw_meta {
        match k.as_str() {
            "EXIF-Orientierung" => {
                if let Some(n) = v
                    .split([' ', '–', '-'])
                    .next()
                    .and_then(|s| s.parse::<u8>().ok())
                {
                    o.uint("exifOrientation", n as u64);
                    o.boolean("exifOrientationApplied", v.contains("angewendet"));
                }
            }
            "MPF-Einträge" => {
                if let Ok(n) = v.parse::<u64>() {
                    o.uint("mpfEntries", n);
                }
            }
            _ => {}
        }
    }
    o.opt_num(
        "iso21496App2Bytes",
        img.iso21496_raw.as_ref().map(|r| r.len() as f64),
    );
    o
}

fn error_report(path: &str, e: &str) -> Obj {
    let mut o = Obj::new();
    o.str("file", path);
    o.str("error", e);
    o
}

// ---------- text report (unchanged behavior) ----------

fn print_text(p: &std::path::Path, img: &LoadedImage) {
    println!("== {}", p.display());
    println!("  Format: {}", img.format);
    if let Some(cs) = &img.color_space {
        println!("  Farbraum: {cs}");
    }
    if let Some(acs) = &img.alt_color_space {
        if img.color_space.as_deref() != Some(acs.as_str()) {
            println!("  HDR-Farbraum: {acs}");
        }
    }
    println!("  Basisbild: {} x {}", img.base.width(), img.base.height());
    match (&img.metadata, &img.gain_map) {
        (Some(m), Some(g)) => {
            println!(
                "  Gain Map: vorhanden (nativ {} x {}, hochskaliert auf {} x {}, {})",
                g.native_width,
                g.native_height,
                g.width,
                g.height,
                if m.multichannel {
                    "3 Kanäle RGB"
                } else {
                    "1 Kanal Monochrom"
                }
            );
            if let Some(n) = img.gain_map_bytes {
                println!("  Gain Map (komprimiert): {n} Bytes");
            }
            if let Some(p) = img.gain_map_size_percent() {
                println!("  Datei grösser durch Gain-Map: +{p:.1} % (komprimiert)");
            }
            println!(
                "  hdrgm: Version={} GainMapMin={} GainMapMax={} Gamma={} OffsetSDR={} OffsetHDR={}",
                m.version, m.gain_map_min, m.gain_map_max, m.gamma, m.offset_sdr, m.offset_hdr
            );
            println!(
                "  hdrgm: HDRCapacityMin={} HDRCapacityMax={} BaseRenditionIsHDR={} Weight={:?}",
                m.hdr_capacity_min, m.hdr_capacity_max, m.base_rendition_is_hdr, m.weight
            );
            if let Some(chs) = &m.channels {
                println!(
                    "  Kanäle (R/G/B): Min=[{:.3}, {:.3}, {:.3}] Max=[{:.3}, {:.3}, {:.3}] EV (use_base_cs={})",
                    chs[0].gain_map_min,
                    chs[1].gain_map_min,
                    chs[2].gain_map_min,
                    chs[0].gain_map_max,
                    chs[1].gain_map_max,
                    chs[2].gain_map_max,
                    m.use_base_colour_space
                );
            }
            let (cmin, cmax) = analyze::capacity_nits(m);
            println!("  HDRCapacity: {:.0} .. {:.0} cd/m^2", cmin, cmax);
            print_analysis(&analyze::analyze(img));
            println!(
                "  ISO-21496-1 APP2: {}",
                if img.iso21496_raw.is_some() {
                    "vorhanden"
                } else {
                    "nein"
                }
            );
        }
        (Some(_), None) => {
            println!("  Gain Map: Metadaten vorhanden, Bild nicht gefunden")
        }
        _ => {
            println!("  Gain Map: nicht vorhanden (reines SDR)");
            let a = analyze::analyze(img);
            if a.wide_gamut_pixel_count > 0 {
                println!(
                    "  Wide-Gamut-Pixel (> sRGB): {:.1} % ({} / {} px)",
                    a.wide_gamut_pixel_percent(),
                    a.wide_gamut_pixel_count,
                    a.pixel_count
                );
            }
        }
    }
    for (k, v) in &img.raw_meta {
        println!("  meta {k} = {v}");
    }
}

fn print_analysis(a: &Analysis) {
    println!(
        "  HDR-Pixel (> SDR-Weiss): {:.1} % ({} / {} px)",
        a.hdr_pixel_percent(),
        a.hdr_pixel_count,
        a.pixel_count
    );
    if a.hdr_and_wide_gamut_count > 0 {
        println!(
            "  Wide-Gamut-Pixel (> sRGB): {:.1} % ({} / {} px, davon {} HDR)",
            a.wide_gamut_pixel_percent(),
            a.wide_gamut_pixel_count,
            a.pixel_count,
            a.hdr_and_wide_gamut_count
        );
    } else {
        println!(
            "  Wide-Gamut-Pixel (> sRGB): {:.1} % ({} / {} px)",
            a.wide_gamut_pixel_percent(),
            a.wide_gamut_pixel_count,
            a.pixel_count
        );
    }
    println!(
        "  Helligkeit im Bild: Max {:.1} cd/m^2 ({:+.3} EV) | P99.9 {:.1} | P99 {:.1} cd/m^2",
        a.max_nits(),
        a.max_hdr_log2_lum,
        a.p999_nits(),
        a.p99_nits()
    );
    let mean_g = a.mean_log2_gain() as f32;
    println!(
        "  Gain: Min {:+.3} (x{:.2}) | Mittel {:+.3} (x{:.2}) | Max {:+.3} (x{:.2}) EV (Samples {}..{})",
        a.min_log2_gain,
        2f32.powf(a.min_log2_gain),
        mean_g,
        2f32.powf(mean_g),
        a.max_log2_gain,
        2f32.powf(a.max_log2_gain),
        a.gain_sample_min,
        a.gain_sample_max
    );
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let json = args.iter().any(|a| a == "--json");
    let files: Vec<&String> = args.iter().filter(|a| *a != "--json").collect();
    if files.is_empty() {
        eprintln!("usage: hdrinfo [--json] <file>...");
        std::process::exit(2);
    }

    if json {
        let mut objs = Vec::new();
        for a in &files {
            let p = PathBuf::from(a);
            match model::load(&p) {
                Ok(img) => objs.push(file_report(a, &img).to_string()),
                Err(e) => objs.push(error_report(a, &e).to_string()),
            }
        }
        println!("[{}]", objs.join(","));
    } else {
        for a in &files {
            let p = PathBuf::from(a);
            match model::load(&p) {
                Ok(img) => print_text(p.as_path(), &img),
                Err(e) => println!("== {}: FEHLER: {e}", p.display()),
            }
        }
    }
}
