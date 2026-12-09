//! Headless CLI: prints the Ultra-HDR analysis of image files.
//! Usage: hdrinfo <file>...

use hdrmapviewer::analyze;
use hdrmapviewer::model;
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: hdrinfo <file>...");
        std::process::exit(2);
    }
    for a in args {
        let p = PathBuf::from(&a);
        match model::load(&p) {
            Ok(img) => {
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
                        let a = analyze::analyze(&img);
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
                        let a = analyze::analyze(&img);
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
            Err(e) => println!("== {}: FEHLER: {e}", p.display()),
        }
    }
}
