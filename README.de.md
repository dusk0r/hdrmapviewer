# hdrmapviewer

[English](README.md) | **Deutsch**

**hdrmapviewer** ist eine Desktop- und Web-Anwendung (WebAssembly) zum Öffnen, **Visualisieren und Analysieren von Gain Maps** in Ultra-HDR-Bildern.

Die Anwendung macht sichtbar, welche Bildbereiche durch eine eingebettete Gain Map über normales SDR-Weiss hinaus angehoben (oder abgedunkelt) werden, wie stark der verfügbare HDR-Headroom genutzt wird und welche Metadaten, Helligkeitsverteilungen und Farbräume in einer Bilddatei stecken. Alle Formate werden vollständig lokal mit reinen Rust-Crates dekodiert – in der Web-Version verlassen keine Bilder den Browser.

![HDR-Leuchten-Ansicht mit Analyse-Panel](docs/screenshots/overlay_hdrglow.png)
*Visualisierung der HDR-Bereiche über SDR-Weiss (HDR-Leuchten) zusammen mit Helligkeitsanalyse, Histogrammen und CIE-1931-Farbdiagramm.*

## Was sind Gain Maps?

Eine **Gain Map** (standardisiert in **ISO 21496-1**) ermöglicht rückwärtskompatible HDR-Bilder in regulären Bilddateien:

- **SDR-Basisbild:** Die Datei enthält zunächst ein gewöhnliches SDR-Bild, das auf jedem Standard-Bildschirm korrekt dargestellt wird.
- **Eingebettete Gain Map:** Zusätzlich wird ein zweites, meist kompaktes Hilfsbild gespeichert – als 1-Kanal-Graustufenbild (Luminanz-Verstärkung) oder als 3-Kanal-RGB-Bild (kanalweise Anpassung inklusive erweitertem Farbumfang).
- **Metadaten:** Parameter wie minimaler/maximaler Gain (in Blendenstufen / EV), Gamma, Offsets und Headroom beschreiben mathematisch, wie jeder Pixel des Basisbildes mit der Gain Map zu einem HDR-Pixel verrechnet wird.

Ein HDR-fähiges Display skaliert die Gain Map passend zu seiner eigenen Spitzenhelligkeit (Headroom), sodass Spitzlichter wie Sonnenlicht, Reflexionen oder Leuchtquellen detailreich und deutlich heller als SDR-Weiss erscheinen, während SDR-Geräte die Gain Map einfach ignorieren.

![Farbskalen-Overlay über SDR-Weiss](docs/screenshots/overlay_colorscale.png)
*Farbskalen-Visualisierung des HDR-Overshoots über SDR-Weiss mit dynamischer Legende.*

## Unterstützte Formate

Alle unterstützten Bildformate werden ohne C-Toolchain mit bestehenden, reinen Rust-Crates dekodiert:

| Format | Container / Gain-Map-Metadaten | Decoder (pure Rust) |
| --- | --- | --- |
| **JPEG** (Ultra HDR) | APP1 XMP (`hdrgm:*`), APP2 MPF, APP2 ISO 21496-1, XMP `Container:Directory` | `image` |
| **AVIF** | ISOBMFF (`tmap` + `auxC` ISO 21496-1) | `avif-rust` |
| **HEIF / HEIC** | ISOBMFF (`tmap`, `auxC` ISO 21496-1, Apple `hdrgainmap` + XMP / MakerNote) | `heic-rs` |
| **JPEG XL** | JXL-Container (`jhgm` ISO 21496-1 Annex C.2) & Raw Codestream | `jxl-oxide` |
| **PNG** | Android-HDR-Screenshot / W3C (`gmAP` + `gdAT` ISO 21496-1 Annex C.2), XMP `iTXt` (`hdrgm:*`) | `image` |

## Weitere Dokumentation & Lizenzen

- Erstellen, Starten, CLI & Tests (Englisch): [BUILD.md](BUILD.md)
- Architekturübersicht: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md)
- Projektlizenz: [MIT](LICENSE)
- Vollständige Drittanbieter-Lizenzen: [licenses.txt](licenses.txt)

## AI Verwendung

Dieses Projekt wurde mit KI-Unterstützung entwickelt.
