//! XMP extraction and parsing of the Ultra HDR gain-map metadata
//! (`hdrgm:` attributes, namespace `http://ns.adobe.com/hdr-gainmap/1.0/`)
//! plus the `Container:Directory` / `Item:*` entries (Adobe GContainer style).

use crate::jpeg_segments::{Segment, APP1};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::BTreeMap;

pub const XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

#[derive(Clone, Debug, Default)]
pub struct ContainerItem {
    pub semantic: String,
    pub mime: String,
    pub length: Option<u64>,
}

#[derive(Clone, Debug, Default)]
pub struct XmpData {
    /// `hdrgm:*` attributes, key without the `hdrgm:` prefix.
    pub hdrgm: BTreeMap<String, String>,
    /// Per-channel `[R, G, B]` values for `hdrgm:*` fields written as 3-element `<rdf:Seq>`.
    pub hdrgm_channels: BTreeMap<String, [f32; 3]>,
    /// True if any `hdrgm:*` parameter had a multi-element `<rdf:Seq>` (3-channel RGB gain map).
    pub hdrgm_multichannel: bool,
    /// Apple `HDRGainMap:*` fields (e.g. `HDRGainMapVersion`, `HDRGainMapHeadroom`).
    pub apple_hdrgm: BTreeMap<String, String>,
    /// `Container:Item` entries (Primary / GainMap / ...).
    pub items: Vec<ContainerItem>,
    /// All `hdrgm:*` / `HDRGainMap:*` attributes as raw key/value pairs (for the info panel).
    pub raw: Vec<(String, String)>,
}

/// Find the first APP1 segment carrying XMP and return its XML text.
pub fn extract_xmp(segments: &[Segment]) -> Option<String> {
    for s in segments {
        if s.marker == APP1 && s.payload.starts_with(XMP_HEADER) {
            return Some(String::from_utf8_lossy(&s.payload[XMP_HEADER.len()..]).into_owned());
        }
    }
    None
}

/// Parse the gain-map related bits out of an XMP packet (both XML attributes
/// and child elements / `<rdf:Seq><rdf:li>` lists as written by Adobe tools).
pub fn parse_xmp(xml: &str) -> XmpData {
    let mut out = XmpData::default();
    let mut reader = Reader::from_str(xml);
    let mut active_hdrgm: Option<String> = None;
    let mut active_apple: Option<String> = None;
    let mut active_values: Vec<String> = Vec::new();
    let mut in_seq = false;
    let mut in_li = false;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let tag = e.name().as_ref().to_string();
                if let Some(k) = tag.strip_prefix("hdrgm:") {
                    active_hdrgm = Some(k.to_string());
                    active_apple = None;
                    active_values.clear();
                    in_seq = false;
                    in_li = false;
                } else if let Some(k) = apple_hdrgm_key(&tag) {
                    active_apple = Some(k.to_string());
                    active_hdrgm = None;
                    active_values.clear();
                    in_seq = false;
                    in_li = false;
                } else if active_hdrgm.is_some() {
                    let local = tag.rsplit(':').next().unwrap_or(&tag);
                    if local == "Seq" {
                        in_seq = true;
                    } else if local == "li" {
                        in_li = true;
                    }
                }
                parse_element_attrs(&e, &mut out);
            }
            Ok(Event::Empty(e)) => {
                parse_element_attrs(&e, &mut out);
            }
            Ok(Event::Text(t)) => {
                if (active_hdrgm.is_some() && (!in_seq || in_li)) || active_apple.is_some() {
                    let text = t.as_ref().trim();
                    if !text.is_empty() {
                        active_values.push(text.to_string());
                    }
                }
            }
            Ok(Event::End(e)) => {
                let tag = e.name().as_ref().to_string();
                if let Some(k) = tag.strip_prefix("hdrgm:") {
                    if active_hdrgm.as_deref() == Some(k) {
                        if active_values.len() >= 3 {
                            out.hdrgm_multichannel = true;
                            if let (Ok(v0), Ok(v1), Ok(v2)) = (
                                active_values[0].parse::<f32>(),
                                active_values[1].parse::<f32>(),
                                active_values[2].parse::<f32>(),
                            ) {
                                out.hdrgm_channels
                                    .entry(k.to_string())
                                    .or_insert([v0, v1, v2]);
                            }
                        }
                        if let Some(first) = active_values.first() {
                            out.hdrgm
                                .entry(k.to_string())
                                .or_insert_with(|| first.clone());
                            let raw_val = active_values.join(", ");
                            let full_key = format!("hdrgm:{k}");
                            if !out.raw.iter().any(|(rk, _)| rk == &full_key) {
                                out.raw.push((full_key, raw_val));
                            }
                        }
                        active_hdrgm = None;
                        active_values.clear();
                        in_seq = false;
                        in_li = false;
                    }
                } else if let Some(k) = apple_hdrgm_key(&tag) {
                    if active_apple.as_deref() == Some(k) {
                        if let Some(first) = active_values.first() {
                            out.apple_hdrgm
                                .entry(k.to_string())
                                .or_insert_with(|| first.clone());
                            let full_key = format!("HDRGainMap:{k}");
                            if !out.raw.iter().any(|(rk, _)| rk == &full_key) {
                                out.raw.push((full_key, first.clone()));
                            }
                        }
                        active_apple = None;
                        active_values.clear();
                    }
                } else if active_hdrgm.is_some() {
                    let local = tag.rsplit(':').next().unwrap_or(&tag);
                    if local == "li" {
                        in_li = false;
                    } else if local == "Seq" {
                        in_seq = false;
                    }
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => break,
            _ => {}
        }
    }
    out
}

fn apple_hdrgm_key(name: &str) -> Option<&str> {
    if let Some(k) = name.strip_prefix("HDRGainMap:") {
        return Some(k);
    }
    let local = name.rsplit(':').next().unwrap_or(name);
    match local {
        "HDRGainMapVersion" | "HDRGainMapHeadroom" => Some(local),
        _ => None,
    }
}

fn parse_element_attrs(e: &quick_xml::events::BytesStart<'_>, out: &mut XmpData) {
    let mut item = ContainerItem::default();
    let mut is_item = false;
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_string();
        let val = attr.value.to_string();
        if let Some(k) = key.strip_prefix("hdrgm:") {
            out.hdrgm.insert(k.to_string(), val.clone());
            out.raw.push((key, val));
        } else if let Some(k) = apple_hdrgm_key(&key) {
            out.apple_hdrgm.insert(k.to_string(), val.clone());
            let full_key = format!("HDRGainMap:{k}");
            if !out.raw.iter().any(|(rk, _)| rk == &full_key) {
                out.raw.push((full_key, val));
            }
        } else {
            // match attributes by local name, e.g. `Item:Semantic`
            let local = key.rsplit(':').next().unwrap_or(&key);
            match local {
                "Semantic" => {
                    item.semantic = val;
                    is_item = true;
                }
                "Mime" => {
                    item.mime = val;
                    is_item = true;
                }
                "Length" => {
                    item.length = val.parse().ok();
                    is_item = true;
                }
                _ => {}
            }
        }
    }
    if is_item {
        out.items.push(item);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?>
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:hdrgm="http://ns.adobe.com/hdr-gainmap/1.0/"
    hdrgm:Version="1.0" hdrgm:GainMapMin="0.000000" hdrgm:GainMapMax="2.300000"
    hdrgm:Gamma="1.000000" hdrgm:OffsetSDR="0.000000" hdrgm:OffsetHDR="0.000000"
    hdrgm:HDRCapacityMin="0.000000" hdrgm:HDRCapacityMax="2.300000"
    hdrgm:BaseRenditionIsHDR="False">
   <Container:Directory>
    <rdf:Seq>
     <rdf:li rdf:parseType="Resource">
      <Container:Item Item:Semantic="Primary" Item:Mime="image/jpeg"/>
     </rdf:li>
     <rdf:li rdf:parseType="Resource">
      <Container:Item Item:Semantic="GainMap" Item:Mime="image/jpeg" Item:Length="28271"/>
     </rdf:li>
    </rdf:Seq>
   </Container:Directory>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
<?xpacket end="w"?>"#;

    #[test]
    fn parses_hdrgm_attributes() {
        let d = parse_xmp(SAMPLE);
        assert_eq!(d.hdrgm.get("Version").map(String::as_str), Some("1.0"));
        assert_eq!(
            d.hdrgm.get("GainMapMax").map(String::as_str),
            Some("2.300000")
        );
        assert_eq!(
            d.hdrgm.get("BaseRenditionIsHDR").map(String::as_str),
            Some("False")
        );
        assert_eq!(d.raw.len(), 9);
    }

    #[test]
    fn parses_container_items() {
        let d = parse_xmp(SAMPLE);
        assert_eq!(d.items.len(), 2);
        assert_eq!(d.items[0].semantic, "Primary");
        assert_eq!(d.items[1].semantic, "GainMap");
        assert_eq!(d.items[1].length, Some(28271));
    }

    #[test]
    fn parses_hdrgm_rdf_seq_elements() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:hdrgm="http://ns.adobe.com/hdr-gainmap/1.0/" hdrgm:Version="1.0">
   <hdrgm:GainMapMax>
    <rdf:Seq>
     <rdf:li>2.500000</rdf:li>
     <rdf:li>2.400000</rdf:li>
     <rdf:li>2.300000</rdf:li>
    </rdf:Seq>
   </hdrgm:GainMapMax>
   <hdrgm:HDRCapacityMax>2.500000</hdrgm:HDRCapacityMax>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        let d = parse_xmp(xml);
        assert_eq!(
            d.hdrgm.get("GainMapMax").map(String::as_str),
            Some("2.500000")
        );
        assert_eq!(
            d.hdrgm.get("HDRCapacityMax").map(String::as_str),
            Some("2.500000")
        );
        assert!(d.hdrgm_multichannel);
        assert!(d
            .raw
            .iter()
            .any(|(k, v)| k == "hdrgm:GainMapMax" && v == "2.500000, 2.400000, 2.300000"));
    }

    #[test]
    fn parses_apple_hdr_gain_map_xmp() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description xmlns:HDRGainMap="http://ns.apple.com/HDRGainMap/1.0/"
    HDRGainMap:HDRGainMapHeadroom="4.5">
   <HDRGainMap:HDRGainMapVersion>65536</HDRGainMap:HDRGainMapVersion>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>"#;
        let d = parse_xmp(xml);
        assert_eq!(
            d.apple_hdrgm.get("HDRGainMapVersion").map(String::as_str),
            Some("65536")
        );
        assert_eq!(
            d.apple_hdrgm.get("HDRGainMapHeadroom").map(String::as_str),
            Some("4.5")
        );
    }
}
