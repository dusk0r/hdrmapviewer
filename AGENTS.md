# AGENTS.md – hdrmapviewer (Ultra-HDR-Bildbetrachter)

## Projektziel
Rust-Desktop-App zum Öffnen, Anzeigen und Analysieren von Ultra-HDR-Bildern
(ISO 21496-1 Gain Map). Unterstützte Formate: **Ultra-HDR-JPEG**, **AVIF**,
**HEIF/HEIC**, **JPEG XL** und **PNG** (mit Gain Map) – alle mit reinen Rust-Crates dekodiert
(Architektur siehe `docs/ARCHITECTURE.md`).

## Sprache & Konventionen
- Gespräch, Doku und UI-Texte auf **Schweizer Hochdeutsch** (konsequent ohne Eszett, immer „ss“ – z. B. Weiss, Grösse, ausserhalb; Tastaturbegriffe wie „Ctrl“ statt „Strg“).
- Code, Kommentare, Identifikatoren, Commit-Messages auf **Englisch**.
- **Reine Rust-Crates bevorzugen** – Portabilität Windows/macOS/Linux ohne
  C-Toolchain. Nicht-Rust-Bibliotheken nur falls unvermeidlich; dann gekapselt
  hinter einem Cargo-Feature-Flag (Default = pure Rust).
- Kleine, testbare Module: Container-Parsing, Gain-Map-Mathe und Analyse
  strikt getrennt von der UI (egui).

## Projektlayout
- `src/` – App-Code (eframe/egui)
- `tools/` – Hilfstools, z. B. synthetische Ultra-HDR-Test-JPEGs erzeugen
- `samples/ultrahdr/` – eigene, anonymisierte Ultra-HDR-JPEGs (`sample_01.jpg`–`sample_06.jpg`, ohne GPS/Zeitstempel; XMP `hdrgm` + APP2-MPF + APP2 `urn:iso:std:iso:ts:21496:-1`)
- `samples/embedded_sample.jpg` – kompaktes (max. 1280 px) Ultra-HDR-JPEG für „Beispiel laden“ (Desktop & WASM)
- `samples/{sdr,avif,heic,jxl}/` – daraus abgeleitete eigene Testdateien für alle Formate (erzeugt via `cargo run --bin prepare_samples` + lokalem `ffmpeg`)
- `samples_archive/` – lokal archivierte Alt-/Fremddateien (über `.gitignore` von Git und Tests ausgeschlossen)
- `docs/` – Architektur- und Design-Dokumente (`ARCHITECTURE.md`) sowie Screenshots (`docs/screenshots/`)
- `BUILD.md` – englische Build-, Test- und Tooling-Anleitung

## Format-Erkennung (Sniffing der Magic Bytes)
- JPEG: `FF D8 FF`
- PNG: Signatur `89 50 4E 47 0D 0A 1A 0A`
- AVIF/HEIF (ISOBMFF): Box `ftyp` an Offset 4; Marke ab Offset 8 entscheidet:
  `heic`/`heif`/`mif1`/… → HEIF, sonst AVIF
- JPEG XL: Signatur `0C 4A 58 4C 20 0D 0A 87 0A` (JXL-Container) bzw. `FF 0A`
  (Raw Codestream)

## Format-Backends (Details in docs/ARCHITECTURE.md)
Alle fünf Formate implementieren `model::FormatBackend` (`decode(&[u8]) -> Result<DecodedImage, String>`); EXIF-Orientierung (`rotate::orient_owned`) und Gain-Map-Resampling (`Mono`/`Rgb`) laufen zentral in `model::finalize_decoded`.
- **jpeg** (`src/jpeg.rs`): APP1-XMP (`hdrgm:*`) + APP2-MPF (`mpf::locate_secondary_jpeg`) +
  APP2 ISO-21496-1-Binärmetadaten + XMP `Container:Directory`
  (`Item:Semantic="GainMap"`, `Item:Length`)
- **avif** (`src/avif.rs`, `src/isobmff.rs`, `src/iso21496_meta.rs`): gemeinsamer ISOBMFF-Parser
  `isobmff::IsoContainer` (`find_iso_gain_map` für `tmap` + `auxC`); Dekodierung
  mit `avif-rust` (reines Rust); Gain-Map-Codestream wird dafür in einen
  minimalen Container gewrappt (`wrap_av1_codestream`).
- **jxl** (`src/jxl.rs`): JXL-Container-Boxen (`jxlc`/`jxlp`/`jhgm`) oder Raw
  Codestream; `jhgm` = ISO 21496-1 Annex C.2 + Gain-Map-Codestream. Dekodierung
  mit `jxl-oxide` (reines Rust, Features `moxcms`+`image`, ohne rayon für WASM).
- **png** (`src/png.rs`): PNG über `image`-Crate (Feature `png`, reines Rust);
  eigene Chunk-Parsing (length/type/data/CRC). Gain Map nach Android-HDR-Screenshot-Konvention
  (`gmAP`-Versionschunk + `gdAT`-Chunk mit eingebettetem Gain-Map-PNG, dessen `gmAP` die
  ISO-21496-1-Annex-C.2-Metadaten trägt) bzw. XMP in `iTXt` (`hdrgm:*`); `eXIf` für
  Orientierung, `cICP` für Farbraum. Sample: `samples/png/sample_ultrahdr.png`.
- **heif** (`src/heif.rs`): HEIF/HEIC über `heic-rs` (reines Rust, `MIT OR
  Apache-2.0`, zero `unsafe`, 4:0:0 Monochrome + 4:2:0/4:2:2/4:4:4, 8/10-Bit,
  Grid-Tiles, WASM-tauglich ohne rayon). Nutzt `isobmff::IsoContainer` direkt
  (keine Abhängigkeit zu `avif.rs`); Gain Map als ISO-`tmap`, ISO-`auxC` oder Apple HDR Gain Map
  (`urn:com:apple:photo:2020:aux:hdrgainmap` + XMP `HDRGainMapHeadroom` bzw.
  EXIF Apple MakerNote Tags 33/48 + BT.709-Linearkurve). Gain-Map-Items
  (`hvc1`/`grid`) werden über das gemeinsame `decode_heif_gain_frame` dekodiert und mit
  `clap`/`irot`/`imir` ausgerichtet.

## Features & UI-Entscheidungen
- **Ansichten & Overlays (9 Modi in `render::ViewMode`):** SDR-Basisbild, HDR-Vorschau, Gain-Map (Mono/RGB), Pink-Overlay, Farbskala (HDR-Overshoot), Farbskala (alle Pixel), HDR-Leuchten, Wide-Gamut-Leuchten sowie kombinierte HDR-vs.-Wide-Gamut-Ansicht.
- **Bedienung & Viewport-UX:** Stufenloser mauszentrierter Zoom (`10%–1600%`), Drag-Panning, automatische `NEAREST`-Pixel-Filterung ab `200%` Zoom, `Ctrl`-Taste gedrückt halten für schnellen Original-SDR-Vergleich, Tastaturkürzel (`1`–`9`, `0`/`F`, `=`, `+`/`-`, `Tab`, `Esc`, `←`/`→`), kompaktes/mobiles Layout unterhalb von `760 px` Viewport-Breite.
- EXIF-Orientierung (Tag 0x0112) wird auf Basisbild **und** Gain Map angewendet
  (`src/exif.rs`, `src/rotate.rs`), Overlays bleiben dadurch deckungsgleich.
- Komprimierte Gain-Map-Grösse wird angezeigt (`LoadedImage::gain_map_bytes`):
  JPEG = MPF-Item-Length / XMP `Item:Length`, AVIF = `iloc`-Extent des
  Gain-Map-Items, JXL = Codestream-Länge in der `jhgm`-Box, PNG = Grösse des eingebetteten Gain-Map-PNGs im `gdAT`-Chunk. Zusätzlich
  `LoadedImage::gain_map_size_percent()`: um wie viel % die Gain Map die Datei
  vergrössert (komprimiert, relativ zum Rest der Datei: `gm / (file - gm)`).
- Histogramme (SDR, HDR in log2-EV / cd/m², Gain) mit interaktiven Mess-Tooltips. HDR-Histogramm: Achse läuft von komplett schwarz (log2 ≈ -15) bis zur
  hellsten HDR-Farbe im Bild (`Analysis::hdr_axis_max`); darunter markiert ein
  schmaler Streifen den SDR-Bereich (bis SDR-Weiss, log2 = 0), die Skala steht
  unterhalb des Streifens.
- Pink-/Farbskalen-Overlays markieren **immer nur Pixel über SDR-Weiss**
  (HDR-Luminanz log2 > 0 nach Gain Map); Stärke skaliert mit dem Overshoot
  (log2-Luminanz / HDR-Achsenmaximum). SDR-Pixel bleiben unmarkiert.
  Basisbild der Overlays (Pink, beide Farbskalen) ist **Graustufen** (gedimmt),
  damit die Overlay-Farbe klar hervortritt.
- Schwebende Legenden im Bild-Viewport (`hist_widget::color_scale_overlay`,
  `hist_widget::hdr_gamut_legend_overlay`) sowie CIE-1931-xy-Farbdiagramm
  (`hist_widget::cie_chromaticity_diagram`) mit sRGB-, Display-P3- und
  BT.2020-Gamut-Dreiecken und Hover-Abfrage im Info-Panel.
- Mehrsprachige GUI (`src/i18n.rs`: DE/EN/FR/IT, Fallback EN, automatische
  Locale-Erkennung via `sys-locale` + manueller Umschalter in der Top-Leiste).
- Zusatz-Overlay „Farbskala (alle Pixel)“ (`ViewMode::OverlayColorScaleAll`):
  wendet den Gain auf **jeden** Pixel an (heller/dunkler um 2^log2-Gain) und
  färbt mit der Farbskala nach signiertem Gain (Metadaten-Bereich auf [0,1]).
- Pixel-Inspector & Mauszeiger-Readout im Info-Panel (`analyze::pixel_info`):
  Klick-zum-Pinnen (Fadenkreuz), Zwischenablage-Export, Pixel-Koords, SDR
  (RGB/Luma/cd/m²), Gain 2^log2, HDR-Luminanz und absolute Änderung (Δ log2).
  Zusätzlich markiert eine gelbe Marker-Linie im SDR- und HDR-Histogramm
  (`hist_widget::histogram(..., marker)`) die Position des überfahrenen Pixels.

## Ladebalken / Hintergrund-Jobs
- Laden+Dekodieren+Analyse und das Rendern jeder Ansicht laufen asynchron
  (`src/app.rs`: `spawn_job` = `std::thread` nativ, `spawn_local` auf WASM;
  Ergebnisse über `mpsc`-Channel). Fortschritt als `ProgressBar` im Top-Panel
  plus `Spinner` im Zentralbereich; `render::render_with_progress` meldet
  Pixel-Fortschritt.

## Gemeinsame Pipeline (formatunabhängig)
Datei-Bytes → Sniffing (`model::sniff`) → Backend-Trait `FormatBackend` (`jpeg`, `avif`, `heif`, `jxl`, `png`) →
`model::finalize_decoded` (EXIF-Orientierung + Gain-Map-Resampling) → `gainmap::HdrEvaluator` →
Analyse (SDR/HDR/Gain-Histogramme, Wide-Gamut-Anteil, CIE-xy-Grid) →
Render-Modi (SDR, HDR-Vorschau, Gain-Map, Pink, Farbskalen, HDR-Leuchten, Wide-Gamut-Leuchten, HDR vs. Wide Gamut).

## Build & Test
- `cargo run --release` – GUI-App starten (egui/eframe; Release wegen 4000-px-Analyse)
- `cargo run --release --bin hdrinfo -- <datei>...` – Headless-Analyse ohne GUI
- `cargo run --release --bin hdrinfo -- --json <datei>...` – JSON-Array (ein kompaktes
  Objekt pro Datei, englische Property-Namen wie `gainMapPresent`, `gainMap.sizeBytes`,
  `gainMap.sizeIncreasePercent`, `analysis.hdrPixelPercent`; optionale Properties fehlen,
  wenn nicht zutreffend; Fehler als `{"file":...,"error":...}`)
- `cargo run --release --bin make_sample -- <out.jpg> [w] [h] [exif-orientation]` – synthetisches Ultra-HDR-JPEG erzeugen
- `cargo run --bin prepare_samples` – eigene Ultra-HDR-JPEGs anonymisieren und `embedded_sample.jpg` sowie `samples/{sdr,avif,heic,jxl}/` neu erzeugen
- `cargo run --bin gen_licenses` – vollständige `licenses.txt` (Projektlizenz, Copyright-Vermerke, NOTICE-Dateien, Font-Lizenzen & deduplizierte Volltexte) neu generieren
- `cargo test` – Unit-Tests + Integrationstests gegen `samples/ultrahdr/` und `samples/sdr/`
- `cargo clippy --all-targets -- -D warnings` und `cargo fmt` vor jedem Commit

## Web-Version (WASM)
- Separates Crate `web/` (cdylib, Entry `web/src/lib.rs` → eframe `WebRunner` auf `<canvas id="canvas">` in `web/index.html`)
- Dev: `cd web && trunk serve` (http://localhost:8080)
- Build: `cd web && trunk build --release` → `web/dist/` (statisch hostbar)
- WASM-Check: `cargo check --target wasm32-unknown-unknown` (Root und `web/`)
- In WASM: Drag & Drop liefert Bytes (`bytes_async`), Datei-Dialog via `rfd::AsyncFileDialog`, „Beispiel laden“ via `include_bytes!`

## Arbeitsweise
- Vor neuen Bildformaten zuerst Parser + Tests gegen Beispieldateien, dann UI.
- Keine destruktiven Git-Operationen; Branches klein halten.
- `licenses.txt` (vollständige Drittanbieter-Lizenzdokumentation inkl.
  Projektlizenz, Copyright-Vermerken, `NOTICE`-Dateien, eingebetteten
  Font-Lizenzen und deduplizierten Volltexten) wird im Menüpunkt „Lizenzen“
  angezeigt; nach Dependency-Änderungen neu generieren mit:
  `cargo run --bin gen_licenses`
