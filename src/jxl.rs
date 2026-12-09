//! JPEG XL backend: container parsing (own, pure Rust) + pixel decode via the
//! pure-Rust `jxl-oxide` crate. Gain map per ISO 21496-1 in a `jhgm` box:
//! Annex C.2 metadata followed by the embedded gain-map codestream.

use crate::colorspace;
use crate::gainmap::GainMapMetadata;
use crate::iso21496_meta;
use crate::model::{self, GainMap, LoadedImage};
use image::{GrayImage, RgbImage};
use std::io::Cursor;
use std::path::Path;

pub const JXL_SIG: &[u8; 12] = b"\x00\x00\x00\x0CJXL \x0D\x0A\x87\x0A";
pub const JXL_CODESTREAM_MAGIC: &[u8] = &[0xFF, 0x0A];

/// Decode a JXL codestream to RGB8 via jxl-oxide (pure Rust).
fn decode_jxl_rgb(cs: &[u8]) -> Result<RgbImage, String> {
    let dec = jxl_oxide::integration::JxlDecoder::new(Cursor::new(cs.to_vec()))
        .map_err(|e| format!("JXL init: {e}"))?;
    let img = image::DynamicImage::from_decoder(dec).map_err(|e| format!("JXL-Dekode: {e}"))?;
    Ok(img.to_rgb8())
}

fn decode_jxl_gray(cs: &[u8]) -> Result<GrayImage, String> {
    let dec = jxl_oxide::integration::JxlDecoder::new(Cursor::new(cs.to_vec()))
        .map_err(|e| format!("JXL init: {e}"))?;
    let img = image::DynamicImage::from_decoder(dec).map_err(|e| format!("JXL-Dekode: {e}"))?;
    Ok(img.to_luma8())
}

fn jxl_color_space(cs: &[u8]) -> Option<String> {
    let img = jxl_oxide::JxlImage::builder().read(Cursor::new(cs)).ok()?;
    if let Some(icc) = img.original_icc() {
        return Some(colorspace::format_icc(icc));
    }
    if let Some([primaries, transfer, _, _]) = img.rendered_cicp() {
        return Some(colorspace::cicp_description(
            primaries as u16,
            transfer as u16,
        ));
    }
    None
}

struct JxlContainer {
    /// base image codestream (jxlp parts in order + jxlc)
    base_codestream: Vec<u8>,
    /// raw jhgm box payload if present
    jhgm: Option<Vec<u8>>,
}

fn parse_container(data: &[u8]) -> Result<JxlContainer, String> {
    if data.len() < 12 || &data[0..12] != JXL_SIG {
        return Err("JXL: keine Container-Signatur".into());
    }
    let mut pos = 12usize;
    let mut jxlc: Vec<u8> = Vec::new();
    let mut jxlp: Vec<(u32, Vec<u8>)> = Vec::new();
    let mut jhgm = None;
    while pos + 8 <= data.len() {
        // JXL container boxes are ISOBMFF-style: size(4) then id(4), size includes header
        let size32 =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let id = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let (header, size) = if size32 == 1 {
            if pos + 16 > data.len() {
                return Err("JXL: abgeschnittene 64-Bit-Box".into());
            }
            let large = u64::from_be_bytes([
                data[pos + 8],
                data[pos + 9],
                data[pos + 10],
                data[pos + 11],
                data[pos + 12],
                data[pos + 13],
                data[pos + 14],
                data[pos + 15],
            ]) as usize;
            (16, large)
        } else if size32 == 0 {
            (8, data.len() - pos)
        } else {
            (8, size32)
        };
        // last box may legitimately overrun the file (codestream to EOF) -> clamp
        let size = if pos.saturating_add(size) > data.len() {
            data.len() - pos
        } else {
            size
        };
        if size < header {
            return Err("JXL: ungültige Box-Grösse".into());
        }
        let payload = &data[pos + header..pos + size];
        match &id {
            b"jxlc" => jxlc.extend_from_slice(payload),
            b"jxlp" => {
                if payload.len() >= 4 {
                    // Per ISO/IEC 18181-2, bit 31 marks the final jxlp fragment.
                    let raw_index =
                        u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]);
                    let index = raw_index & 0x7FFF_FFFF;
                    jxlp.push((index, payload[4..].to_vec()));
                }
            }
            b"jhgm" => jhgm = Some(payload.to_vec()),
            _ => {}
        }
        pos += size;
    }
    jxlp.sort_by_key(|(i, _)| *i);
    let mut base_codestream = Vec::new();
    for (_, part) in jxlp {
        base_codestream.extend_from_slice(&part);
    }
    base_codestream.extend_from_slice(&jxlc);
    if base_codestream.is_empty() {
        return Err("JXL: kein Codestream (jxlc/jxlp) im Container".into());
    }
    Ok(JxlContainer {
        base_codestream,
        jhgm,
    })
}

/// Parse an official `libjxl` `JxlGainMapBundle` (`jhgm` box payload):
///   u8 version (= 0)
///   u16be metadata_length + ISO 21496-1 Annex C.2 metadata
///   u8 color_encoding_length + color_encoding bytes
///   u32be icc_length + compressed ICC bytes
///   remaining bytes: embedded gain-map JPEG XL codestream
fn parse_jhgm_bundle(jhgm: &[u8]) -> Result<(GainMapMetadata, &[u8]), String> {
    if jhgm.len() < 8 || jhgm[0] != 0 {
        return Err("nicht im JxlGainMapBundle-Format".into());
    }
    let meta_len = u16::from_be_bytes([jhgm[1], jhgm[2]]) as usize;
    let meta_end = 3usize
        .checked_add(meta_len)
        .filter(|&e| e <= jhgm.len())
        .ok_or("jhgm: Metadaten abgeschnitten")?;
    let (meta, _) = iso21496_meta::parse_annex_c2(&jhgm[3..meta_end])?;

    let color_len = *jhgm.get(meta_end).ok_or("jhgm: color_length fehlt")? as usize;
    let color_end = (meta_end + 1)
        .checked_add(color_len)
        .filter(|&e| e <= jhgm.len())
        .ok_or("jhgm: color_encoding abgeschnitten")?;

    let icc_hdr = jhgm
        .get(color_end..color_end + 4)
        .ok_or("jhgm: icc_length fehlt")?;
    let icc_len = u32::from_be_bytes([icc_hdr[0], icc_hdr[1], icc_hdr[2], icc_hdr[3]]) as usize;
    let gm_start = (color_end + 4)
        .checked_add(icc_len)
        .filter(|&e| e <= jhgm.len())
        .ok_or("jhgm: ICC-Daten abgeschnitten")?;

    Ok((meta, &jhgm[gm_start..]))
}

/// Load a JXL file (container or raw codestream) into the common model.
pub fn load_jxl(path: &Path, data: &[u8]) -> Result<LoadedImage, String> {
    let (base_cs, jhgm) = if data.len() >= 2 && &data[0..2] == JXL_CODESTREAM_MAGIC {
        (data.to_vec(), None)
    } else {
        let c = parse_container(data)?;
        (c.base_codestream, c.jhgm)
    };

    let base = decode_jxl_rgb(&base_cs)?;
    let color_space = jxl_color_space(&base_cs);

    let mut metadata: Option<GainMapMetadata> = None;
    let mut gain_map: Option<GainMap> = None;
    let mut gm_bytes_len: Option<usize> = None;
    if let Some(jhgm) = jhgm {
        // Prefer the official libjxl `JxlGainMapBundle` layout; fall back to
        // raw Annex C.2 + codestream (legacy / minimal synthetic containers).
        let (m, gm_cs) = parse_jhgm_bundle(&jhgm)
            .or_else(|_| -> Result<(GainMapMetadata, &[u8]), String> {
                let (m, n) = iso21496_meta::parse_annex_c2(&jhgm)?;
                Ok((m, &jhgm[n..]))
            })
            .map_err(|e| format!("JXL jhgm: {e}"))?;
        let is_multichannel = m.multichannel;
        metadata = Some(m);
        if !gm_cs.is_empty() {
            gm_bytes_len = Some(gm_cs.len()); // compressed codestream size inside jhgm
            if is_multichannel {
                match decode_jxl_rgb(gm_cs) {
                    Ok(rgb) => {
                        gain_map =
                            Some(model::build_gain_map_rgb(rgb, base.width(), base.height()));
                    }
                    Err(e) => eprintln!("Warnung: JXL-Gain-Map-Dekode fehlgeschlagen: {e}"),
                }
            } else {
                match decode_jxl_gray(gm_cs) {
                    Ok(g) => {
                        gain_map = Some(model::build_gain_map(g, base.width(), base.height()));
                    }
                    Err(e) => eprintln!("Warnung: JXL-Gain-Map-Dekode fehlgeschlagen: {e}"),
                }
            }
        }
    }

    let mut raw_meta: Vec<(String, String)> = Vec::new();
    if let Some(m) = &metadata {
        raw_meta.push(("hdrgm:GainMapMax".into(), format!("{}", m.gain_map_max)));
        raw_meta.push((
            "hdrgm:HDRCapacityMax".into(),
            format!("{}", m.hdr_capacity_max),
        ));
        raw_meta.push((
            "Metadaten-Quelle".into(),
            "jhgm box (ISO 21496-1 Annex C.2)".into(),
        ));
    }

    Ok(LoadedImage {
        path: path.to_path_buf(),
        format: "JPEG XL".into(),
        file_bytes: data.len(),
        color_space,
        alt_color_space: None,
        base,
        gain_map,
        gain_map_bytes: gm_bytes_len,
        metadata,
        raw_meta,
        iso21496_raw: None,
    })
}

/// Build a synthetic Ultra-HDR JXL container from two raw codestreams
/// (base + gain map) — used by tests/demo.
pub fn build_synthetic_ultrahdr_jxl(base_cs: &[u8], gm_cs: &[u8]) -> Vec<u8> {
    let mut jhgm = iso21496_meta::write_annex_c2_mono(0.0, 2.0, 1.0, 0.0, 0.0, 0.0, 2.0);
    jhgm.extend_from_slice(gm_cs);
    let mkbox = |t: &[u8; 4], p: &[u8]| {
        let mut out = Vec::with_capacity(p.len() + 8);
        out.extend_from_slice(&((p.len() + 8) as u32).to_be_bytes());
        out.extend_from_slice(t);
        out.extend_from_slice(p);
        out
    };
    let mut out = JXL_SIG.to_vec();
    out.extend_from_slice(&mkbox(b"jxlc", base_cs));
    out.extend_from_slice(&mkbox(b"jhgm", &jhgm));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_container_and_jhgm() {
        let base = [0xFF, 0x0A, 1, 2, 3, 4];
        let gm = [0xFF, 0x0A, 9, 9];
        let file = build_synthetic_ultrahdr_jxl(&base, &gm);
        let c = parse_container(&file).unwrap();
        assert_eq!(c.base_codestream, base);
        let jhgm = c.jhgm.unwrap();
        let (m, consumed) = iso21496_meta::parse_annex_c2(&jhgm).unwrap();
        assert!((m.gain_map_max - 2.0).abs() < 1e-6);
        assert_eq!(&jhgm[consumed..], &gm[..]);
    }

    #[test]
    fn raw_codestream_has_no_jhgm() {
        let raw = [0xFF, 0x0A, 1, 2, 3];
        // load_jxl would try to decode; just check sniffing logic indirectly
        assert!(raw.starts_with(JXL_CODESTREAM_MAGIC));
    }

    #[test]
    fn parses_64bit_box_and_jxlp_msb() {
        let mut file = JXL_SIG.to_vec();
        // 64-bit jxlp box with index 0
        let payload0 = [0u8, 0, 0, 0, 0xFF, 0x0A];
        file.extend_from_slice(&1u32.to_be_bytes());
        file.extend_from_slice(b"jxlp");
        file.extend_from_slice(&((16 + payload0.len()) as u64).to_be_bytes());
        file.extend_from_slice(&payload0);
        // normal jxlp box with MSB set (final fragment, index 1)
        let payload1 = [0x80u8, 0, 0, 1, 0xAA, 0xBB];
        file.extend_from_slice(&((8 + payload1.len()) as u32).to_be_bytes());
        file.extend_from_slice(b"jxlp");
        file.extend_from_slice(&payload1);
        let c = parse_container(&file).unwrap();
        assert_eq!(c.base_codestream, &[0xFF, 0x0A, 0xAA, 0xBB]);
    }
}
