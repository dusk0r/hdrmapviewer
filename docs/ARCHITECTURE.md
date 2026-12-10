# Architektur – hdrmapviewer

Ultra-HDR-Bildbetrachter in Rust. Ziel: portabel (Windows/macOS/Linux),
möglichst 100 % Rust. Implementiert: **JPEG**, **AVIF**, **HEIF/HEIC**,
**JPEG XL** – alle Decoder sind reine Rust-Crates.

## 1. Gemeinsame Pipeline

```
Datei-Bytes
  → magic-byte sniffing (`model::sniff`: JPEG FF D8 FF | ISOBMFF ftyp | JXL-Signatur)
  → format backend (`trait FormatBackend` → `DecodedImage`: `jpeg.rs`, `avif.rs`, `heif.rs`, `jxl.rs`)
       ├─ base              SDR-Basisbild als RGB8
       ├─ gain_map          Option<RawGainMap> (Mono GrayImage | 3-Kanal RgbImage)
       ├─ metadata          Option<GainMapMetadata> (1-/3-Kanal, ISO 21496-1 / AppleLinear)
       └─ orientation       EXIF-Orientierung (zentral in `model::finalize_decoded` angewendet)
  → HdrEvaluator (`gainmap.rs`, LUT-beschleunigt, inkl. Alternate Display P3)
  → analyse (`analyze.rs`: SDR/HDR/Gain-Histogramme, Wide-Gamut-Anteil, CIE-1931-xy-Grid)
  → render  (`render.rs`: 9 Ansichten inkl. HDR-Leuchten, Wide-Gamut-Leuchten, HDR vs. Wide Gamut)
  → egui UI (`app.rs`, `hist_widget.rs`, `i18n.rs`: DE/EN/FR/IT, Desktop + WASM)
```

Zentrales, formatunabhängiges Datenmodell (`src/model.rs`, `src/gainmap.rs`):

```rust
pub enum RawGainMap { Mono(GrayImage), Rgb(RgbImage) }

pub trait FormatBackend {
    fn decode(data: &[u8]) -> Result<DecodedImage, String>;
}
```

Gain-Map-Mathe (ISO 21496-1), pro Pixel:
`w = sample^(1/gamma)` (bzw. gamma-Korrektur laut Spec),
`log2_gain = lerp(log2(min), log2(max), w)`,
`hdr_linear = (sdr_linear + offset_sdr) * 2^log2_gain - offset_hdr`.

## 2. Backend JPEG (erste Implementierung)

Container-Struktur der Beispieldateien in `samples/ultrahdr/`:

- **APP1 XMP** (`http://ns.adobe.com/hdr-gainmap/1.0/`, Präfix `hdrgm:`):
  `Version, GainMapMin, GainMapMax, Gamma, OffsetSDR, OffsetHDR,
  HDRCapacityMin, HDRCapacityMax, BaseRenditionIsHDR` sowie
  `Container:Directory` mit `Item:Semantic="Primary"` und
  `Item:Semantic="GainMap"` (`Item:Mime="image/jpeg"`, `Item:Length`).
- **APP2 mit `urn:iso:std:iso:ts:21496:-1`**: binäre ISO-21496-1-Metadaten.
- **APP2 `MPF\0`**: Multi-Picture-Format-Index (TIFF-Struktur) → Offset/Länge
  des Gain-Map-JPEGs (zweites Bild im selben File).

Module: `jpeg.rs` (`JpegBackend`), `jpeg_segments.rs` (Marker-Parser), `mpf.rs` (`locate_secondary_jpeg`), `xmp.rs` (quick-xml),
`iso21496.rs`, dann `gainmap.rs` (`HdrEvaluator`), `colorspace.rs`, `analyze.rs`,
`render.rs`, `hist_widget.rs`, `i18n.rs`, `app.rs`.

Crates: `eframe`/`egui`/`egui_extras`, `image` (Feature `jpeg`) oder direkt
`jpeg-decoder`, `quick-xml`. Alles pure Rust. Datei-Öffnen via Drag & Drop
(eframe `dropped_files`), optional `rfd`.

## 3. Backend AVIF (implementiert: `src/avif.rs`, `src/isobmff.rs`, `src/iso21496_meta.rs`)

AVIF = ISOBMFF-Container. Eigenes Box-Parsing-Modul (`isobmff.rs`, pure Rust):

- Boxen: `ftyp`, `meta` (`hdlr`, `pitm`, `iinf`/`infe`, `iref`, `iprp`
  (`ipco`: `ispe`, `pixi`, `auxC`, `av1C`, `colr`/CICP, …), `ipma`), `iloc`,
  `mdat`. Achtung: `iinf`-Einträge beginnen bei Payload-Offset 6 (v0), nicht 4;
  `iloc` v0 ohne `construction_method` (Altlayout) – Extent-Offsets sind dann
  absolute Datei-Offsets.
- **Gain Map erkennen**: AVIF-1.2-`tmap`-Item (`dimg`-iref vom tmap auf
  [Basis, Gain Map]) oder Auxiliary Image mit `auxC`-URN
  `urn:iso:std:iso:ts:21496:-1` + XMP-Item.
- **Metadaten**: `tmap`-Body = 1 Version-Byte + ISO 21496-1 **Annex C.2**
  (`iso21496_meta.rs`); bei auxC-Variante aus XMP (`hdrgm:*`).
- **Pixeldekodierung** (AV1): `avif-rust` (reines Rust). Der Gain-Map-Codestream
  eines tmap-Items wird in einen minimalen synthetischen Container gewrappt
  (`wrap_av1_codestream`: ftyp+meta(ispe/pixi/av1C)+mdat), damit derselbe
  Decoder ihn als Bild dekodieren kann.
- EXIF über `Exif`-Item (TIFF-Header ab 4-Byte-Offset).

## 3c. Backend HEIF/HEIC (implementiert: `src/heif.rs`)

- HEIF = derselbe ISOBMFF-Container wie AVIF, aber mit HEVC-Items (`hvc1` +
  `hvcC` statt `av01` + `av1C`). Der gemeinsame Container-Parser (`IsoContainer`,
  `parse_container`, `is_heif_brand`, `find_iso_gain_map`) lebt in `src/isobmff.rs`
  und wird von `avif.rs` und `heif.rs` unabhängig genutzt.
- **Dekodierung**: `heic-rs` (reines Rust, `MIT OR Apache-2.0`, zero `unsafe`,
  `no_std`-Kern → WASM-tauglich, unterstützt 4:0:0 Monochrome, 4:2:0/4:2:2/4:4:4,
  8/10-Bit und Grid-Tiles). `heic_rs::decode` dekodiert das Basisbild inkl.
  `clap`/`irot`/`imir`; Gain-Map-Items (`hvc1` oder `grid`) werden direkt aus
  dem Container per `heic_rs::hevc::decode_still` in die unverfälschte
  Full-Range-Luma-Plane dekodiert und mit `heic_rs::transform::apply_all`
  ausgerichtet.
- **Gain Map**:
  1. ISO 21496-1 `tmap`-Item (`dimg`-iref, Annex C.2, iOS 18+ / Android).
  2. ISO `auxC`-URN `urn:iso:std:iso:ts:21496:-1` + XMP `hdrgm:*`.
  3. Apple HDR Gain Map (`auxC`-URN `urn:com:apple:photo:2020:aux:hdrgainmap`)
     + Headroom aus XMP (`HDRGainMap:HDRGainMapHeadroom`) oder EXIF Apple
     MakerNote (Tags 33 & 48, `src/exif.rs`) mit linearer BT.709-Gain-Kurve
     (`GainCurve::AppleLinear` in `src/gainmap.rs`).
- Samples: `samples/heic/sample_sdr.heic`, `sample_ultrahdr_tmap.heic`
  (4:0:0 Monochrome `tmap`) und `sample_apple_gainmap.heic` (4:0:0 Monochrome
  Apple `auxC`), alle abgeleitet aus den eigenen Fotos via `prepare_samples`.

## 4b. Backend PNG (implementiert: `src/png.rs`)

- Dekode via `image`-Crate (Feature `png`, pure Rust); Chunk-Parsing lokal
  (`length/type/data/CRC`).
- **Gain Map** nach Android-HDR-Screenshot-Konvention (AOSP) / W3C-Vorschlag
  w3c/png#380: äußeres PNG mit `gmAP`-Chunk (ISO-21496-1-Versionsbyte) und
  `gdAT`-Chunk, der ein komplettes eingebettetes Gain-Map-PNG enthält; dessen
  eigenes `gmAP` trägt die vollen Annex-C.2-Metadaten. XMP in `iTXt`
  (`hdrgm:*`) als Fallback, `eXIf` für Orientierung, `cICP` für Farbraum.
- Reales Sample: `samples/png/sample_ultrahdr.png` (1280×590, Gain Map 640×294).

## 4. Backend JPEG XL (implementiert: `src/jxl.rs`)

- Container: JXL-Signaturbox (`00 00 00 0C 4A 58 4C 20 0D 0A 87 0A`), Boxen
  (ISOBMFF-Reihenfolge: Grösse(4) dann ID(4)) `jxlc` (Codestream), `jxlp`
  (partiell), **`jhgm`** = ISO-21496-1-Gain-Map (Annex-C.2-Metadaten,
  optional mit führendem Version-Byte, + eingebetteter Gain-Map-Codestream).
- **Dekodierung**: `jxl-oxide` (reines Rust; Features `moxcms` + `image`,
  `default-features = false` und ohne rayon, damit WASM buildt). Basisbild
  und Gain-Map-Codestream werden jeweils über `JxlDecoder` dekodiert.
- Raw-Codestream (`FF 0A`) ohne Container: Gain Map nicht embedded
  möglich → als „keine Gain Map" melden.

## 3b. Ableitung eigener Format-Samples

`tools/prepare_samples.rs` bereinigt die eigenen Fotos unter `samples/ultrahdr/`
verlustfrei von GPS und Zeitstempeln und erzeugt daraus (mit lokalem `ffmpeg`)
kompakte Format-Samples für AVIF (`tmap`), HEIC (`tmap` + Apple `auxC`, 4:0:0
Monochrome), JPEG XL (`jhgm`), SDR-JPEG sowie das eingebettete Beispielbild
`samples/embedded_sample.jpg`. Integrationstests in `tests/formats.rs` und
`tests/parse_samples.rs` verwenden ausschliesslich diese eigenen Dateien.

## 5. UI (egui) – für alle Formate gleich

- Datei per Drag & Drop (optional `rfd`-Dialog).
- Statuszeile: „Gain Map vorhanden: ja/nein“.
- Info-Panel: alle Roh-Metadaten + aufbereitete Werte (HDRCapacityMax in
  log2 und ca. Nits bei SDR-Weiss 203 cd/m²).
- Ansichts-Toggles: SDR | Gain-Map (Graustufen) | Overlay Pink
  (halbtransparentes Pink, Alpha ∝ Gain) | Overlay Farbskala | Overlay
  HDR-Leuchten (SDR-Anteil gedimmte Graustufen, HDR-Pixel > SDR-Weiss in
  Echtfarbe und hoher Helligkeit) | HDR-Vorschau (Tonemapping).
- Zwei Histogramme (SDR-Luminanz, HDR-Luminanz nach Gain Map), eigenes
  egui-Widget; max. im Bild vorkommende HDR-Helligkeit.
- Dekodierung/Analyse einmalig beim Laden cachen; nur Texturen neu malen.

## 6. Teststrategie

- `samples/ultrahdr/*.jpg` – echte Ultra-HDR-JPEGs (Positivfälle).
- `samples/sdr/*.jpg` – Negativfälle („keine Gain Map").
- `tools/make_sample.rs` – erzeugt synthetische Ultra-HDR-JPEGs
  (Basis-JPEG + MPF + XMP) inkl. Edge Cases (GainMapMin=Max, Gamma≠1).
- Unit-Tests für Segment-/MPF-/XMP-/Box-Parsing und die Gain-Map-Mathe.
