//! PNG backend (pure Rust via the `image` crate's `png` feature; chunk parsing
//! is done locally — PNG chunks are a trivial `length/type/data/CRC` layout).
//!
//! Gain map support follows the Android HDR-screenshot convention
//! (AOSP, source.android.com/docs/core/graphics/hdr-screenshots) and the W3C
//! proposal w3c/png#380:
//! - the outer PNG carries a `gmAP` chunk (ISO 21496-1 metadata version) and one
//!   or more `gdAT` chunks containing an embedded PNG (the gain map);
//! - the embedded PNG carries its own `gmAP` chunk with the full ISO 21496-1
//!   Annex C.2 metadata plus its pixels in `IDAT`.
//!
//! Additionally, XMP in an `iTXt` chunk (`hdrgm:*`) is honored as a metadata
//! fallback, `eXIf` for orientation, and `cICP`/`iCCP`/`sRGB` for color space.

use crate::colorspace;
use crate::exif;
use crate::gainmap::GainMapMetadata;
use crate::iso21496_meta;
use crate::model::{DecodedImage, FormatBackend, RawGainMap};
use crate::xmp;
use image::RgbImage;

pub const PNG_SIG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// One PNG chunk: 4-byte type + payload (CRC skipped).
pub struct PngChunk {
    pub ctype: [u8; 4],
    pub data: Vec<u8>,
}

/// Parse all chunks of a PNG datastream (signature must be present).
pub fn parse_chunks(data: &[u8]) -> Result<Vec<PngChunk>, String> {
    if data.len() < 8 || data[..8] != PNG_SIG {
        return Err("PNG: ungültige Signatur".into());
    }
    let mut out = Vec::new();
    let mut pos = 8usize;
    while pos + 8 <= data.len() {
        let len =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let ctype = [data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]];
        let data_start = pos + 8;
        let end = data_start
            .checked_add(len)
            .ok_or_else(|| "PNG: Chunk-Längenüberlauf".to_string())?;
        let next_pos = end
            .checked_add(4)
            .ok_or_else(|| "PNG: Chunk-Längenüberlauf".to_string())?;
        if next_pos > data.len() {
            return Err("PNG: Chunk ragt über Dateiende hinaus".into());
        }
        out.push(PngChunk {
            ctype,
            data: data[data_start..end].to_vec(),
        });
        pos = next_pos; // skip CRC
        if &ctype == b"IEND" {
            break;
        }
    }
    Ok(out)
}

fn find_chunk<'a>(chunks: &'a [PngChunk], ctype: &[u8; 4]) -> Option<&'a PngChunk> {
    chunks.iter().find(|c| &c.ctype == ctype)
}

/// Extract a human-readable color space description from PNG `cICP`, `iCCP`, or `sRGB` chunks.
fn extract_color_space(chunks: &[PngChunk]) -> Option<String> {
    if let Some(c) = find_chunk(chunks, b"cICP") {
        if c.data.len() >= 2 {
            let desc = colorspace::cicp_description(c.data[0] as u16, c.data[1] as u16);
            return Some(format!("{desc} (cICP)"));
        }
    }
    if let Some(c) = find_chunk(chunks, b"iCCP") {
        // iCCP layout: null-terminated Latin-1 profile name + 1-byte compression method + zlib data
        if let Some(nul) = c.data.iter().position(|&b| b == 0) {
            let name = String::from_utf8_lossy(&c.data[..nul]).trim().to_string();
            if !name.is_empty() {
                return Some(format!("{name} (ICC)"));
            }
        }
        return Some("ICC-Profil".to_string());
    }
    if find_chunk(chunks, b"sRGB").is_some() {
        return Some("sRGB (PNG)".to_string());
    }
    None
}

pub struct PngBackend;

impl FormatBackend for PngBackend {
    fn decode(data: &[u8]) -> Result<DecodedImage, String> {
        let chunks = parse_chunks(data)?;
        let base: RgbImage = image::load_from_memory_with_format(data, image::ImageFormat::Png)
            .map_err(|e| format!("PNG-Dekode fehlgeschlagen: {e}"))?
            .to_rgb8();

        // EXIF orientation from the eXIf chunk; applied centrally in finalize_decoded
        let orientation = find_chunk(&chunks, b"eXIf")
            .and_then(|c| exif::orientation_from_tiff(&c.data))
            .unwrap_or(1);

        // --- gain map: Android-style gmAP/gdAT chunks (concatenating multiple gdAT chunks if any) ---
        let mut metadata: Option<GainMapMetadata> = None;
        let mut meta_source: Option<&'static str> = None;
        let mut gain_map: Option<RawGainMap> = None;
        let mut gain_map_bytes: Option<usize> = None;
        let mut iso21496_raw: Option<Vec<u8>> = None;
        let mut alt_color_space: Option<String> = None;

        let mut gdat_buf: Vec<u8> = Vec::new();
        for c in chunks.iter().filter(|c| &c.ctype == b"gdAT") {
            gdat_buf.extend_from_slice(&c.data);
        }
        if !gdat_buf.is_empty() {
            gain_map_bytes = Some(gdat_buf.len());
            if let Ok(gm_chunks) = parse_chunks(&gdat_buf) {
                if let Some(gmap) = find_chunk(&gm_chunks, b"gmAP") {
                    iso21496_raw = Some(gmap.data.clone());
                    if let Ok((m, _)) = iso21496_meta::parse_annex_c2(&gmap.data) {
                        metadata = Some(m);
                        meta_source = Some("PNG gmAP (ISO 21496-1 Annex C.2)");
                    }
                }
                alt_color_space = extract_color_space(&gm_chunks);
                match image::load_from_memory_with_format(&gdat_buf, image::ImageFormat::Png) {
                    Ok(img) => {
                        let is_rgb = metadata.as_ref().is_some_and(|m| m.multichannel);
                        gain_map = Some(if is_rgb {
                            RawGainMap::Rgb(img.to_rgb8())
                        } else {
                            RawGainMap::Mono(img.to_luma8())
                        });
                    }
                    Err(e) => eprintln!("Warnung: PNG-Gain-Map-Dekode fehlgeschlagen: {e}"),
                }
            }
        }

        // XMP fallback (uncompressed iTXt chunk with the standard XMP keyword)
        if metadata.is_none() {
            if let Some(itxt) = chunks
                .iter()
                .find(|c| &c.ctype == b"iTXt" && c.data.starts_with(b"XML:com.adobe.xmp\x00"))
            {
                let rest = &itxt.data[b"XML:com.adobe.xmp\x00".len()..];
                // iTXt: keyword\0 compFlag compMethod lang\0 translated\0 text
                if rest.len() >= 2 && rest[0] == 0 {
                    let mut p = 2usize;
                    for _ in 0..2 {
                        if let Some(off) = rest[p..].iter().position(|&b| b == 0) {
                            p += off + 1;
                        }
                    }
                    let xml = String::from_utf8_lossy(&rest[p.min(rest.len())..]).into_owned();
                    let d = xmp::parse_xmp(&xml);
                    if let Some(m) = GainMapMetadata::from_hdrgm(&d.hdrgm) {
                        metadata = Some(m);
                        meta_source = Some("PNG iTXt (XMP hdrgm)");
                    }
                }
            }
        }

        let mut raw_meta: Vec<(String, String)> = vec![("Format".into(), "PNG".into())];
        if find_chunk(&chunks, b"gmAP").is_some() {
            raw_meta.push(("gmAP-Chunk".into(), "vorhanden".into()));
        }
        if !gdat_buf.is_empty() {
            raw_meta.push(("gdAT-Chunk".into(), "vorhanden".into()));
        }
        if let Some(m) = &metadata {
            raw_meta.push(("hdrgm:GainMapMax".into(), format!("{}", m.gain_map_max)));
            raw_meta.push((
                "hdrgm:HDRCapacityMax".into(),
                format!("{}", m.hdr_capacity_max),
            ));
            if let Some(src) = meta_source {
                raw_meta.push(("Metadaten-Quelle".into(), src.into()));
            }
        }

        let color_space = extract_color_space(&chunks);

        Ok(DecodedImage {
            format_name: "PNG",
            base,
            gain_map,
            gain_map_bytes,
            metadata,
            color_space,
            alt_color_space,
            raw_meta,
            iso21496_raw,
            orientation,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(ctype: [u8; 4], data: &[u8]) -> PngChunk {
        PngChunk {
            ctype,
            data: data.to_vec(),
        }
    }

    #[test]
    fn parse_chunks_rejects_bad_sig_and_overflow() {
        assert!(parse_chunks(b"not a png").is_err());
        // Valid signature + chunk with length = u32::MAX (must not panic/overflow on 32-bit)
        let mut crafted = PNG_SIG.to_vec();
        crafted.extend_from_slice(&u32::MAX.to_be_bytes());
        crafted.extend_from_slice(b"tEXt");
        assert!(parse_chunks(&crafted).is_err());
    }

    #[test]
    fn extract_color_space_handles_cicp_short_cicp_iccp_and_srgb() {
        // Short/corrupt cICP (< 2 bytes) must not panic and falls through cleanly.
        let short_cicp = vec![chunk(*b"cICP", &[12])];
        assert_eq!(extract_color_space(&short_cicp), None);

        // Valid Display P3 cICP -> recognized as Display P3.
        let p3_cicp = vec![chunk(*b"cICP", &[12, 13, 0, 1])];
        let desc = extract_color_space(&p3_cicp).unwrap();
        assert_eq!(desc, "Display P3 (cICP)");
        assert_eq!(
            colorspace::ColorPrimaries::from_description(Some(&desc)),
            colorspace::ColorPrimaries::DisplayP3
        );

        // iCCP profile name extraction.
        let iccp = vec![chunk(*b"iCCP", b"Adobe RGB (1998)\0\0dummy")];
        let desc = extract_color_space(&iccp).unwrap();
        assert_eq!(desc, "Adobe RGB (1998) (ICC)");
        assert_eq!(
            colorspace::ColorPrimaries::from_description(Some(&desc)),
            colorspace::ColorPrimaries::AdobeRgb
        );

        // sRGB chunk fallback.
        let srgb = vec![chunk(*b"sRGB", &[0])];
        assert_eq!(extract_color_space(&srgb).as_deref(), Some("sRGB (PNG)"));
    }
}
