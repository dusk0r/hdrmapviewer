//! AVIF backend: pure-Rust pixel decode via `avif-rust` on top of the shared
//! ISOBMFF container parser in [`crate::isobmff`]. Gain map per ISO 21496-1:
//! either an AVIF-1.2 `tmap` derived item or an `auxC` auxiliary item.

use crate::colorspace;
use crate::exif;
use crate::isobmff::{self, make_box};
use crate::model::{DecodedImage, FormatBackend, RawGainMap};
use image::{GrayImage, RgbImage};

pub struct AvifBackend;

impl FormatBackend for AvifBackend {
    fn decode(data: &[u8]) -> Result<DecodedImage, String> {
        decode_avif(data)
    }
}

/// Decode a whole AVIF file to RGB8 via the pure-Rust decoder.
fn decode_avif_rgb(data: &[u8]) -> Result<RgbImage, String> {
    let img = avif_rust::image_from_bytes(data)
        .map_err(|e| format!("AVIF-Dekode fehlgeschlagen: {e}"))?;
    let (w, h) = (img.width as u32, img.height as u32);
    let mut v = vec![0u8; (w * h * 3) as usize];
    for i in 0..(w * h) as usize {
        v[i * 3] = img.rgba[i * 4];
        v[i * 3 + 1] = img.rgba[i * 4 + 1];
        v[i * 3 + 2] = img.rgba[i * 4 + 2];
    }
    RgbImage::from_vec(w, h, v).ok_or_else(|| "AVIF: Puffergrösse passt nicht".to_string())
}

/// Wrap a raw AV1 codestream in a minimal single-item AVIF container so it can
/// be decoded with `avif-rust` (used for the gain map item).
fn wrap_av1_codestream(cs: &[u8], w: u32, h: u32, av1c: Option<&[u8]>) -> Vec<u8> {
    let ftyp = make_box(b"ftyp", &{
        let mut p = Vec::new();
        p.extend_from_slice(b"avis");
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"avis");
        p.extend_from_slice(b"avif");
        p
    });
    let hdlr = make_box(b"hdlr", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(b"pict");
        p.extend_from_slice(&[0; 12]);
        p
    });
    let pitm = make_box(b"pitm", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes());
        p
    });
    let infe = make_box(b"infe", &{
        let mut p = Vec::new();
        p.extend_from_slice(&[2, 0, 0, 0]); // infe version 2, flags 0
        p.extend_from_slice(&1u16.to_be_bytes()); // item_ID
        p.extend_from_slice(&0u16.to_be_bytes()); // protection
        p.extend_from_slice(b"av01");
        p.push(0); // name
        p
    });
    let iinf = make_box(b"iinf", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&1u16.to_be_bytes()); // 1 entry
        p.extend_from_slice(&infe);
        p
    });
    let ispe = make_box(b"ispe", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes());
        p.extend_from_slice(&w.to_be_bytes());
        p.extend_from_slice(&h.to_be_bytes());
        p
    });
    let pixi = make_box(b"pixi", &[0, 0, 0, 0, 3, 8, 8, 8]); // RGB 8bit
    let mut ipco_payload = ispe;
    ipco_payload.extend_from_slice(&pixi);
    let n_props = if let Some(av1c) = av1c {
        let av1c_box = make_box(b"av1C", av1c);
        ipco_payload.extend_from_slice(&av1c_box);
        3
    } else {
        2
    };
    let ipco = make_box(b"ipco", &ipco_payload);
    let ipma = make_box(b"ipma", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes()); // v0 flags 0
        p.extend_from_slice(&1u32.to_be_bytes()); // 1 entry
        p.extend_from_slice(&1u16.to_be_bytes()); // item_ID 1
        p.push(n_props as u8);
        p.push(1); // ispe
        p.push(2); // pixi
        if n_props == 3 {
            p.push(3); // av1C
        }
        p
    });
    let iprp = make_box(b"iprp", &{
        let mut p = ipco;
        p.extend_from_slice(&ipma);
        p
    });
    let mut iloc = make_box(b"iloc", &{
        let mut p = Vec::new();
        p.extend_from_slice(&0u32.to_be_bytes()); // v0
        p.push(0x44); // offset_size=4, length_size=4
        p.push(0x00); // base_offset_size=0
        p.extend_from_slice(&1u16.to_be_bytes()); // 1 item
        p.extend_from_slice(&1u16.to_be_bytes()); // item_ID 1
        p.extend_from_slice(&0u16.to_be_bytes()); // data_ref
        p.extend_from_slice(&1u16.to_be_bytes()); // 1 extent
        p.extend_from_slice(&0u32.to_be_bytes()); // extent offset, patched below
        p.extend_from_slice(&(cs.len() as u32).to_be_bytes());
        p
    });
    let mk_meta = |iloc_box: &[u8]| {
        make_box(b"meta", &{
            let mut p = Vec::new();
            p.extend_from_slice(&0u32.to_be_bytes());
            p.extend_from_slice(&hdlr);
            p.extend_from_slice(&pitm);
            p.extend_from_slice(&iinf);
            p.extend_from_slice(&iprp);
            p.extend_from_slice(iloc_box);
            p
        })
    };
    // construction_method 0 => absolute file offset of the mdat payload
    let mdat_data_start = (ftyp.len() + mk_meta(&iloc).len() + 8) as u32;
    let off_pos = iloc.len() - 8;
    iloc[off_pos..off_pos + 4].copy_from_slice(&mdat_data_start.to_be_bytes());
    let meta = mk_meta(&iloc);
    let mdat = make_box(b"mdat", cs);
    let mut out = ftyp;
    out.extend_from_slice(&meta);
    out.extend_from_slice(&mdat);
    out
}

fn decode_avif(data: &[u8]) -> Result<DecodedImage, String> {
    let c = isobmff::parse_container(data)?;
    let base = decode_avif_rgb(data)?;

    let orient = c
        .exif_tiff
        .as_deref()
        .and_then(exif::orientation_from_tiff)
        .unwrap_or(1);

    let gm_match = c.find_iso_gain_map(data, &[b"av01"]);
    let metadata = gm_match.metadata;
    let mut gain_map: Option<RawGainMap> = None;
    let mut gm_bytes_len: Option<usize> = None;

    if let (Some(meta), Some(gm_id)) = (&metadata, gm_match.gm_item) {
        if let Some(cs) = c.item_extent(data, gm_id) {
            gm_bytes_len = Some(cs.len());
            let (gw, gh) = c
                .prop_of(gm_id, b"ispe")
                .and_then(|p| Some((p.u32be(4)?, p.u32be(8)?)))
                .unwrap_or((0, 0));
            if gw > 0 && gh > 0 {
                let av1c = c.prop_of(gm_id, b"av1C").map(|p| p.payload.as_slice());
                let wrapped = wrap_av1_codestream(&cs, gw, gh, av1c);
                match decode_avif_rgb(&wrapped) {
                    Ok(rgb) => {
                        if meta.multichannel {
                            gain_map = Some(RawGainMap::Rgb(rgb));
                        } else {
                            let gray = GrayImage::from_fn(rgb.width(), rgb.height(), |x, y| {
                                let p = rgb.get_pixel(x, y).0;
                                image::Luma([((0.2126 * p[0] as f32
                                    + 0.7152 * p[1] as f32
                                    + 0.0722 * p[2] as f32)
                                    as u8)])
                            });
                            gain_map = Some(RawGainMap::Mono(gray));
                        }
                    }
                    Err(e) => {
                        eprintln!("Warnung: Gain-Map-Dekode fehlgeschlagen: {e}");
                    }
                }
            }
        }
    }

    let mut raw_meta: Vec<(String, String)> = vec![("Primär-Item".into(), c.base_id.to_string())];
    if let Some(m) = &metadata {
        raw_meta.push(("hdrgm:GainMapMax".into(), format!("{}", m.gain_map_max)));
        raw_meta.push((
            "hdrgm:HDRCapacityMax".into(),
            format!("{}", m.hdr_capacity_max),
        ));
        raw_meta.push(("hdrgm:Gamma".into(), format!("{}", m.gamma)));
        if let Some(src) = gm_match.meta_source {
            raw_meta.push(("Metadaten-Quelle".into(), src.into()));
        }
    }

    let color_space = c
        .prop_of(c.base_id, b"colr")
        .or_else(|| c.ipco.iter().find(|p| &p.boxtype == b"colr"))
        .and_then(|p| colorspace::from_isobmff_colr(&p.payload));

    Ok(DecodedImage {
        format_name: "AVIF",
        base,
        gain_map,
        gain_map_bytes: gm_bytes_len,
        metadata,
        color_space,
        alt_color_space: gm_match.alt_color_space,
        raw_meta,
        iso21496_raw: None,
        orientation: orient,
    })
}
