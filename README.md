# hdrmapviewer

Desktop- und Web-Anwendung zum Öffnen, Visualisieren und Analysieren von **Ultra-HDR-Bildern** mit **ISO-21496-1-Gain-Map** (inkl. 1-Kanal- und 3-Kanal-RGB-Gain-Maps sowie Apple HDR Gain Maps).

Alle Bildformate werden mit **bestehenden, reinen Rust-Crates** ohne C-Toolchain dekodiert. In der Web-Version (WebAssembly) laufen Dekodierung und Analyse vollständig lokal im Browser – es werden keine Bilder hochgeladen.

## Unterstützte Formate

| Format | Container / Metadaten | Decoder (pure Rust) |
| --- | --- | --- |
| **JPEG** (Ultra HDR) | APP1 XMP (`hdrgm:*`), APP2 MPF, APP2 ISO 21496-1, XMP `Container:Directory` | `image` |
| **AVIF** | ISOBMFF (`tmap` + `auxC` ISO 21496-1) | `avif-rust` |
| **HEIF / HEIC** | ISOBMFF (`tmap`, `auxC` ISO 21496-1, Apple `hdrgainmap` + XMP / MakerNote) | `heic-rs` |
| **JPEG XL** | JXL-Container (`jhgm` ISO 21496-1 Annex C.2) & Raw Codestream | `jxl-oxide` |

## Funktionen

- **Ansichten & Overlays:** SDR-Basisbild, HDR-Vorschau, Gain-Map (Mono/RGB), Pink-Overlay, Farbskala (HDR-Overshoot & alle Pixel), HDR-Leuchten, Wide-Gamut-Leuchten sowie kombinierte HDR-vs.-Wide-Gamut-Ansicht.
- **Analyse & Messwerkzeuge:**
  - SDR-, HDR- (log2-EV / cd/m²) und Gain-Histogramme mit interaktiven Mess-Tooltips.
  - CIE-1931-xy-Farbdiagramm mit sRGB-, Display-P3- und BT.2020-Gamut-Dreiecken und Hover-Abfrage.
  - Pixel-Inspector mit Klick-zum-Pinnen (Fadenkreuz), Mauszeiger-Readout und Zwischenablage-Export.
- **Bedienung:** Stufenloser mauszentrierter Zoom (`10%–1600%`), Drag-Panning, automatische `NEAREST`-Pixel-Filterung ab `200%` Zoom, `Ctrl`-Taste für schnellen Original-Vergleich, Tastaturkürzel (`1`–`9`, `0`/`F`, `=`, `+`/`-`, `Tab`, `Esc`, `←`/`→`).
- **Mehrsprachig:** Deutsch, Englisch, Französisch und Italienisch (automatische Sprach-Erkennung + Umschalter).

## Lokal bauen & starten

### Desktop-App

```bash
cargo run --release
```

### Headless-CLI (`hdrinfo`)

```bash
cargo run --release --bin hdrinfo -- samples/ultrahdr/sample_01.jpg
```

### Web-Version (WASM)

Voraussetzung: `rustup target add wasm32-unknown-unknown` und [Trunk](https://trunkrs.dev/).

```bash
cd web
trunk serve
```

## Tests & Qualitätssicherung

```bash
cargo test
cargo clippy --all-targets -- -D warnings
cargo check --target wasm32-unknown-unknown
cargo check --manifest-path web/Cargo.toml --target wasm32-unknown-unknown
```

## Architektur & Lizenzen

- Architekturübersicht: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- Projektlizenz: [MIT](LICENSE)
- Vollständige Drittanbieter-Lizenzen: [licenses.txt](licenses.txt) (aktualisierbar via `cargo run --bin gen_licenses`)

## AI Verwendung
Dieses Projekt wurde mit KI-Unterstützung entwickelt.