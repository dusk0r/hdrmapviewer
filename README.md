# hdrmapviewer

**English** | [Deutsch](README.de.md)

> [!TIP]
> **[Try it live in your browser →](https://dusk0r.github.io/hdrmapviewer/)** — no installation required.

**hdrmapviewer** is a desktop and web (WebAssembly) application for opening, **visualizing, and analyzing gain maps** in Ultra HDR images.

It reveals which regions of an image are boosted above SDR reference white (or attenuated) by an embedded gain map, how much of the available HDR headroom is utilized, and which metadata, luminance distributions, and color gamuts are encoded in the file. All formats are decoded locally using pure-Rust crates—in the web version, no images ever leave the browser.

![HDR glow view with analysis panel](docs/screenshots/overlay_hdrglow.png)
*Visualization of HDR regions above SDR white (HDR glow) alongside luminance analysis, histograms, and the CIE 1931 xy chromaticity diagram.*

## What Are Gain Maps?

A **gain map** (standardized in **ISO 21496-1**) enables backward-compatible HDR imagery within standard image containers:

- **SDR base image:** The file stores a conventional SDR rendition that displays accurately on any standard screen.
- **Embedded gain map:** An additional, typically compact auxiliary image is stored alongside the base image—either as a single-channel grayscale map (luminance gain) or a three-channel RGB map (per-channel adjustment, including wide color gamut expansion).
- **Metadata:** Parameters such as minimum/maximum gain (in stops / EV), gamma, SDR/HDR offsets, and capacity headroom mathematically define how each base pixel is combined with the gain map to reconstruct HDR luminance and color.

An HDR-capable display scales the gain map to match its available peak brightness (headroom), rendering specular highlights such as sunlight, reflections, or light sources with detail well above SDR white, while SDR devices simply ignore the gain map.

![Color-scale overlay above SDR white](docs/screenshots/overlay_colorscale.png)
*Color-scale visualization of HDR luminance overshoot above SDR white with a dynamic legend.*

## Supported Formats

| Format | Container / Gain Map Metadata | Decoder |
| --- | --- | --- |
| **JPEG** (Ultra HDR) | APP1 XMP (`hdrgm:*`), APP2 MPF, APP2 ISO 21496-1, XMP `Container:Directory` | `image` |
| **AVIF** | ISOBMFF (`tmap` + `auxC` ISO 21496-1) | `avif-rust` |
| **HEIF / HEIC** | ISOBMFF (`tmap`, `auxC` ISO 21496-1, Apple `hdrgainmap` + XMP / MakerNote) | `heic-rs` |
| **JPEG XL** | JXL container (`jhgm` ISO 21496-1 Annex C.2) & raw codestream | `jxl-oxide` |
| **PNG** | Android HDR screenshot / W3C (`gmAP` + `gdAT` ISO 21496-1 Annex C.2), XMP `iTXt` (`hdrgm:*`) | `image` |

## Further Documentation & Licenses

- Building, running, CLI & tests: [BUILD.md](BUILD.md)
- Architecture overview (German): [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- Project license: [MIT](LICENSE)
- Full third-party licenses: [licenses.txt](licenses.txt)

## AI Usage

This project was developed with AI assistance.
