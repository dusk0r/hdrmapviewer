//! Ultra-HDR JPEG backend: APP1 XMP (`hdrgm:*` + `Container:Directory`),
//! APP2 MPF (secondary gain-map JPEG), and APP2 ISO 21496-1 binary metadata.

use crate::colorspace;
use crate::exif;
use crate::gainmap::GainMapMetadata;
use crate::iso21496;
use crate::iso21496_meta;
use crate::jpeg_segments;
use crate::model::{DecodedImage, FormatBackend, RawGainMap};
use crate::mpf;
use crate::xmp;

pub struct JpegBackend;

impl FormatBackend for JpegBackend {
    fn decode(data: &[u8]) -> Result<DecodedImage, String> {
        decode_jpeg(data)
    }
}

fn decode_jpeg(data: &[u8]) -> Result<DecodedImage, String> {
    let segments = jpeg_segments::parse_segments(data)?;

    let mut xmp = xmp::extract_xmp(&segments)
        .map(|x| xmp::parse_xmp(&x))
        .unwrap_or_default();
    let mut iso21496_raw = iso21496::find(&segments);

    // --- locate the gain-map JPEG bytes via MPF (primary) or XMP GContainer (fallback) ---
    let (mut gm_bytes, mpf_count) = mpf::locate_secondary_jpeg(data, &segments);
    if gm_bytes.is_none() {
        if let Some(len) = xmp
            .items
            .iter()
            .find(|i| i.semantic == "GainMap")
            .and_then(|i| i.length)
        {
            let len = len as usize;
            if len >= 4
                && len <= data.len()
                && &data[data.len() - len..data.len() - len + 2] == b"\xFF\xD8"
            {
                gm_bytes = Some(&data[data.len() - len..]);
            }
        }
    }

    // Ultra-HDR / ISO 21496-1 JPEGs store the full `hdrgm:*` XMP and binary
    // ISO 21496-1 APP2 payload inside the secondary (gain-map) JPEG, while the
    // primary JPEG typically carries only `hdrgm:Version` and the container
    // directory. Merge the gain-map metadata on top of the primary XMP.
    let mut alt_color_space: Option<String> = None;
    if let Some(bytes) = gm_bytes {
        if let Ok(gm_segments) = jpeg_segments::parse_segments(bytes) {
            alt_color_space = colorspace::from_jpeg_segments(&gm_segments);
            if let Some(gm_xml) = xmp::extract_xmp(&gm_segments) {
                let gm_xmp = xmp::parse_xmp(&gm_xml);
                xmp.hdrgm_multichannel |= gm_xmp.hdrgm_multichannel;
                for (k, v) in gm_xmp.hdrgm {
                    xmp.hdrgm.insert(k, v);
                }
                for (k, v) in gm_xmp.hdrgm_channels {
                    xmp.hdrgm_channels.insert(k, v);
                }
                for (k, v) in gm_xmp.raw {
                    if let Some(existing) = xmp.raw.iter_mut().find(|(ek, _)| ek == &k) {
                        existing.1 = v;
                    } else {
                        xmp.raw.push((k, v));
                    }
                }
            }
            if let Some(gm_iso) = iso21496::find(&gm_segments) {
                iso21496_raw = Some(gm_iso);
            }
        }
    }

    // Prefer XMP `hdrgm:*`; fall back to binary ISO 21496-1 Annex C.2 metadata
    // so ISO-21496-1-only JPEGs without Adobe XMP are still supported.
    let iso_meta = iso21496_raw
        .as_deref()
        .and_then(|raw| iso21496_meta::parse_annex_c2(raw).ok())
        .map(|(m, _)| m);
    let metadata = match GainMapMetadata::from_hdrgm_with_channels(&xmp.hdrgm, &xmp.hdrgm_channels)
    {
        Some(mut m) => {
            if let Some(im) = &iso_meta {
                m.use_base_colour_space = im.use_base_colour_space;
                if im.multichannel {
                    m.multichannel = true;
                    if m.channels.is_none() {
                        m.channels = im.channels;
                    }
                }
            }
            m.multichannel |= xmp.hdrgm_multichannel;
            Some(m)
        }
        None => iso_meta,
    };

    let color_space = colorspace::from_jpeg_segments(&segments)
        .or_else(|| exif::color_space_from_segments(&segments).map(str::to_string));

    let orient = exif::orientation(&segments).unwrap_or(1);

    let base = image::load_from_memory(data)
        .map_err(|e| format!("Basis-JPEG kann nicht dekodiert werden: {e}"))?
        .to_rgb8();

    let is_multichannel = metadata.as_ref().is_some_and(|m| m.multichannel);
    let gain_map = match gm_bytes {
        Some(bytes) => {
            let dyn_img = image::load_from_memory(bytes)
                .map_err(|e| format!("Gain-Map-JPEG kann nicht dekodiert werden: {e}"))?;
            if is_multichannel {
                Some(RawGainMap::Rgb(dyn_img.to_rgb8()))
            } else {
                Some(RawGainMap::Mono(dyn_img.to_luma8()))
            }
        }
        None => None,
    };

    let mut raw_meta: Vec<(String, String)> = Vec::new();
    raw_meta.push(("MPF-Einträge".into(), mpf_count.to_string()));
    raw_meta.push((
        "ISO-21496-1 APP2".into(),
        match &iso21496_raw {
            Some(r) => format!("vorhanden ({} Bytes)", r.len()),
            None => "nicht vorhanden".into(),
        },
    ));
    raw_meta.extend(xmp.raw.iter().cloned());
    for it in &xmp.items {
        raw_meta.push((
            format!("Container Item ({})", it.semantic),
            format!(
                "Mime={}, Length={}",
                it.mime,
                it.length
                    .map(|l| l.to_string())
                    .unwrap_or_else(|| "-".into())
            ),
        ));
    }

    Ok(DecodedImage {
        format_name: "JPEG",
        base,
        gain_map,
        gain_map_bytes: gm_bytes.map(|b| b.len()),
        metadata,
        color_space,
        alt_color_space,
        raw_meta,
        iso21496_raw,
        orientation: orient,
    })
}
