//! Lightweight static internationalization (DE / EN / FR / IT, fallback EN)
//! with automatic OS/browser locale detection via `sys-locale`.
//!
//! German strings strictly follow Swiss Standard German orthography (no Eszett,
//! `Ctrl` instead of `Strg`).

/// Supported UI languages.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Lang {
    De,
    En,
    Fr,
    It,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::De, Lang::En, Lang::Fr, Lang::It];

    /// Compact ISO 639-1 uppercase code for the toolbar selector.
    pub fn code(self) -> &'static str {
        match self {
            Lang::De => "DE",
            Lang::En => "EN",
            Lang::Fr => "FR",
            Lang::It => "IT",
        }
    }

    /// Native language name shown in the language dropdown.
    pub fn native_name(self) -> &'static str {
        match self {
            Lang::De => "Deutsch",
            Lang::En => "English",
            Lang::Fr => "Français",
            Lang::It => "Italiano",
        }
    }

    /// Map a BCP-47 or POSIX locale tag (e.g. `de-CH`, `de_DE.UTF-8`, `gsw-CH`,
    /// `fr-FR`, `it_CH`, `en-US`) to a supported [`Lang`].
    pub fn from_locale_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .trim()
            .split(['-', '_', '.', '@'])
            .next()?
            .to_ascii_lowercase();
        match primary.as_str() {
            "de" | "gsw" => Some(Lang::De),
            "en" => Some(Lang::En),
            "fr" => Some(Lang::Fr),
            "it" => Some(Lang::It),
            _ => None,
        }
    }

    /// Pick the first supported language from a prioritized iterator of locale
    /// tags, falling back to [`Lang::En`].
    pub fn resolve_from_tags<'a, I>(tags: I) -> Self
    where
        I: IntoIterator<Item = &'a str>,
    {
        for tag in tags {
            if let Some(lang) = Self::from_locale_tag(tag) {
                return lang;
            }
        }
        Lang::En
    }

    /// Detect the preferred UI language from the OS (Windows / Linux / macOS)
    /// or web browser (`navigator.languages` / `navigator.language`), falling
    /// back to [`Lang::En`].
    pub fn detect() -> Self {
        let mut tags: Vec<String> = sys_locale::get_locales().collect();
        if tags.is_empty() {
            if let Some(single) = sys_locale::get_locale() {
                tags.push(single);
            }
        }
        Self::resolve_from_tags(tags.iter().map(String::as_str))
    }
}

/// Complete set of localized GUI strings. Every field is checked at compile
/// time across all four language tables.
pub struct Strings {
    // Top bar & dialogs
    pub open_file: &'static str,
    pub load_sample: &'static str,
    pub embedded_sample_name: &'static str,
    pub no_file_short: &'static str,
    pub no_file_status: &'static str,
    pub file_filter_images: &'static str,
    pub view_label: &'static str,
    pub ctrl_peek_tooltip: &'static str,
    pub zoom_label: &'static str,
    pub zoom_fit: &'static str,
    pub licenses_button: &'static str,
    pub lang_tooltip: &'static str,

    // Status & progress
    pub status_uhdr: &'static str,
    pub status_sdr: &'static str,
    pub error_prefix: &'static str,
    pub progress_loading_prefix: &'static str,
    pub progress_decoding: &'static str,
    pub progress_analyzing: &'static str,
    pub progress_done: &'static str,
    pub progress_computing_view: &'static str,
    pub progress_rendering: &'static str,

    // View modes
    pub mode_sdr: &'static str,
    pub mode_hdr_preview: &'static str,
    pub mode_gain_map: &'static str,
    pub mode_overlay_pink: &'static str,
    pub mode_overlay_colorscale: &'static str,
    pub mode_overlay_colorscale_all: &'static str,
    pub mode_overlay_hdr_highlight: &'static str,
    pub mode_overlay_wg_highlight: &'static str,
    pub mode_overlay_hdr_and_gamut: &'static str,

    // File / Gain Map & Details
    pub sec_file_gainmap: &'static str,
    pub gainmap_label: &'static str,
    pub gainmap_present: &'static str,
    pub gainmap_meta_only: &'static str,
    pub base_rendition_is_hdr_note: &'static str,
    pub gainmap_absent: &'static str,
    pub details_header: &'static str,
    pub detail_format: &'static str,
    pub detail_color_space: &'static str,
    pub detail_hdr_color_space: &'static str,
    pub detail_image_size: &'static str,
    pub detail_gm_channels: &'static str,
    pub gm_channels_3: &'static str,
    pub gm_channels_1: &'static str,
    pub detail_gm_native: &'static str,
    pub detail_gm_compressed: &'static str,
    pub detail_file_larger: &'static str,
    pub bytes_unit: &'static str,

    // Analysis
    pub sec_analysis: &'static str,
    pub hdr_pixels_label: &'static str,
    pub wg_pixels_label: &'static str,
    pub of_which_hdr: &'static str,
    pub max_brightness_label: &'static str,
    pub headroom_usage_label: &'static str,
    pub gain_mean_label: &'static str,
    pub gm_range_label: &'static str,
    pub of_255: &'static str,
    pub sdr_white_label: &'static str,
    pub ref_sdr_white_label: &'static str,

    // Histograms & CIE diagram
    pub sec_histograms: &'static str,
    pub hist_sdr_title: &'static str,
    pub hist_sdr_min: &'static str,
    pub hist_sdr_max: &'static str,
    pub hist_hdr_title: &'static str,
    pub hist_black: &'static str,
    pub hist_gm_title: &'static str,
    pub hist_no_data: &'static str,
    pub sec_cie: &'static str,
    pub cie_title: &'static str,

    // Hover readout & ISO raw
    pub sec_hover: &'static str,
    pub hover_pixel: &'static str,
    pub hover_gm_sample: &'static str,
    pub hover_gain_rgb: &'static str,
    pub hover_gain_mono: &'static str,
    pub hover_hdr_lum: &'static str,
    pub hover_delta_lum: &'static str,
    pub hover_wide_gamut: &'static str,
    pub hover_over_srgb: &'static str,
    pub hover_in_srgb: &'static str,
    pub iso_raw_prefix: &'static str,

    // Empty state, viewport overlays & licenses
    pub empty_panel_title: &'static str,
    pub empty_panel_hint: &'static str,
    pub empty_viewport_hint: &'static str,
    pub ctrl_peek_badge: &'static str,
    pub legend_cs_over_sdr_title: &'static str,
    pub legend_cs_over_sdr_min: &'static str,
    pub legend_cs_all_title: &'static str,
    pub legend_darker: &'static str,
    pub legend_unchanged: &'static str,
    pub legend_brighter: &'static str,
    pub legend_3class_hdr_only: &'static str,
    pub legend_3class_wg_generic: &'static str,
    pub legend_3class_wg_only_prefix: &'static str,
    pub legend_3class_both: &'static str,
    pub licenses_window_title: &'static str,
    pub filter_label: &'static str,

    // Usability additions: grouped view menu, shortcuts, status bar, pin, copy, plot tooltips
    pub group_base_views: &'static str,
    pub group_hdr_overlays: &'static str,
    pub group_gamut_overlays: &'static str,
    pub copy_report: &'static str,
    pub copied_ok: &'static str,
    pub copy_report_tooltip: &'static str,
    pub shortcuts_tooltip: &'static str,
    pub toggle_panel_tooltip: &'static str,
    pub prev_file_tooltip: &'static str,
    pub next_file_tooltip: &'static str,
    pub shortcuts_views: &'static str,
    pub shortcuts_ctrl_orig: &'static str,
    pub shortcuts_zoom_pan: &'static str,
    pub shortcuts_pin: &'static str,
    pub shortcuts_nav_panel: &'static str,
    pub pinned_badge: &'static str,
    pub unpin_button: &'static str,
    pub pin_hint: &'static str,
    pub hover_coord: &'static str,
    pub analysis_peak: &'static str,
    pub analysis_percentiles: &'static str,
    pub analysis_gain_stats: &'static str,
    pub status_ctrl_hint: &'static str,
    pub status_filter_nearest: &'static str,
    pub status_filter_linear: &'static str,
    pub cie_in_srgb: &'static str,
    pub cie_in_p3: &'static str,
    pub cie_in_bt2020: &'static str,
    pub cie_outside_gamut: &'static str,

    // Mobile / responsive UI & instant loading feedback
    pub mobile_info_button: &'static str,
    pub mobile_orig_peek: &'static str,
    pub mobile_orig_peek_tooltip: &'static str,
    pub mobile_menu_tooltip: &'static str,
    pub progress_reading_prefix: &'static str,
    pub empty_open_hint_touch: &'static str,
}

static DE: Strings = Strings {
    open_file: "Datei öffnen …",
    load_sample: "Beispiel laden",
    embedded_sample_name: "Beispielbild (eingebettet)",
    no_file_short: "keine Datei",
    no_file_status: "keine Datei geladen",
    file_filter_images: "Bilder",
    view_label: "Ansicht:",
    ctrl_peek_tooltip: "Tipp: Ctrl gedrückt halten, um in Overlays kurz das Originalbild einzublenden",
    zoom_label: "Zoom:",
    zoom_fit: "Anpassen",
    licenses_button: "Lizenzen",
    lang_tooltip: "Sprache der Benutzeroberfläche",

    status_uhdr: "Ultra HDR (Gain Map vorhanden)",
    status_sdr: "SDR (keine Gain Map)",
    error_prefix: "Fehler",
    progress_loading_prefix: "lade",
    progress_decoding: "dekodiere Bild …",
    progress_analyzing: "analysiere Histogramme …",
    progress_done: "fertig …",
    progress_computing_view: "berechne Ansicht",
    progress_rendering: "rendere Ansicht …",

    mode_sdr: "SDR-Bild",
    mode_hdr_preview: "HDR-Vorschau (Tonemapping)",
    mode_gain_map: "Gain-Map (Graustufen / RGB)",
    mode_overlay_pink: "Overlay: Pink (nur über SDR-Weiss)",
    mode_overlay_colorscale: "Overlay: Farbskala (nur über SDR-Weiss)",
    mode_overlay_colorscale_all: "Overlay: Farbskala (alle Pixel heller/dunkler)",
    mode_overlay_hdr_highlight: "Overlay: HDR-Leuchten (Echtfarbe über SDR-Weiss)",
    mode_overlay_wg_highlight: "Overlay: Wide-Gamut-Leuchten (Echtfarbe ausserhalb sRGB)",
    mode_overlay_hdr_and_gamut: "Overlay: HDR vs. Wide Gamut",

    sec_file_gainmap: "Datei / Gain Map",
    gainmap_label: "Gain Map:",
    gainmap_present: "VORHANDEN",
    gainmap_meta_only: "Metadaten vorhanden, aber Gain-Map-Bild nicht gefunden",
    base_rendition_is_hdr_note: "Hinweis: BaseRenditionIsHDR=true (Basisbild ist bereits HDR – Auswertung nimmt SDR-Basis an)",
    gainmap_absent: "nicht vorhanden (reines SDR)",
    details_header: "Details",
    detail_format: "Format",
    detail_color_space: "Farbraum",
    detail_hdr_color_space: "HDR-Farbraum",
    detail_image_size: "Bildgrösse",
    detail_gm_channels: "Gain-Map-Kanäle",
    gm_channels_3: "3 Kanäle (RGB)",
    gm_channels_1: "1 Kanal (Monochrom)",
    detail_gm_native: "Gain-Map (nativ)",
    detail_gm_compressed: "Gain-Map (komprimiert)",
    detail_file_larger: "Datei grösser durch Gain-Map",
    bytes_unit: "Bytes",

    sec_analysis: "Helligkeit & Gain-Map-Analyse",
    hdr_pixels_label: "HDR-Pixel (> SDR-Weiss)",
    wg_pixels_label: "Wide-Gamut-Pixel (> sRGB)",
    of_which_hdr: "davon",
    max_brightness_label: "Max. Helligkeit",
    headroom_usage_label: "Headroom-Nutzung",
    gain_mean_label: "Mittel",
    gm_range_label: "Gain-Map-Wertebereich",
    of_255: "von 0..255",
    sdr_white_label: "SDR-Weiss",
    ref_sdr_white_label: "Referenz SDR-Weiss",

    sec_histograms: "Histogramme",
    hist_sdr_title: "SDR (sRGB-Luminanz, 8 bit)",
    hist_sdr_min: "0 (schwarz)",
    hist_sdr_max: "255 (weiss)",
    hist_hdr_title: "HDR (log2-Luminanz rel. SDR-Weiss)",
    hist_black: "schwarz",
    hist_gm_title: "Gain-Map-Samples (0..255)",
    hist_no_data: "keine Daten",
    sec_cie: "CIE-Farbdiagramm (xy)",
    cie_title: "CIE 1931 xy (sRGB vs. Display P3)",

    sec_hover: "Mauszeiger",
    hover_pixel: "Pixel",
    hover_gm_sample: "Gain-Map-Sample",
    hover_gain_rgb: "Gain (R / G / B)",
    hover_gain_mono: "Gain (Gain Map)",
    hover_hdr_lum: "HDR-Luminanz",
    hover_delta_lum: "Δ Luminanz (effektiv)",
    hover_wide_gamut: "Wide Gamut",
    hover_over_srgb: "über sRGB",
    hover_in_srgb: "in sRGB",
    iso_raw_prefix: "ISO-21496-1 APP2 (Rohdaten",

    empty_panel_title: "Noch keine Datei geladen.",
    empty_panel_hint: "Ultra-HDR-Bild (JPEG / AVIF / HEIF / JPEG XL) per Drag & Drop laden oder „Datei öffnen …“ / „Beispiel laden“ klicken.",
    empty_viewport_hint: "Ultra-HDR-Bild (JPEG / AVIF / HEIF / JPEG XL) hierher ziehen oder „Beispiel laden“ klicken",
    ctrl_peek_badge: "Originalbild (Ctrl)",
    legend_cs_over_sdr_title: "Farbskala (über SDR-Weiss)",
    legend_cs_over_sdr_min: "0 (SDR-Weiss)",
    legend_cs_all_title: "Farbskala (Gain alle Pixel)",
    legend_darker: "dunkler",
    legend_unchanged: "unverändert",
    legend_brighter: "heller",
    legend_3class_hdr_only: "Nur HDR (> SDR-Weiss)",
    legend_3class_wg_generic: "Wide Gamut (> sRGB)",
    legend_3class_wg_only_prefix: "Nur Wide Gamut",
    legend_3class_both: "HDR + Wide Gamut",
    licenses_window_title: "Lizenzen & Copyright-Hinweise",
    filter_label: "Filter:",

    group_base_views: "Basisansichten",
    group_hdr_overlays: "HDR-Analyse (> SDR-Weiss)",
    group_gamut_overlays: "Farbraum-Analyse (> sRGB)",
    copy_report: "Kopieren",
    copied_ok: "Kopiert",
    copy_report_tooltip: "Technische Zusammenfassung in die Zwischenablage kopieren",
    shortcuts_tooltip: "Tastenkürzel anzeigen",
    toggle_panel_tooltip: "Info-Panel ein-/ausblenden (Tab)",
    prev_file_tooltip: "Vorheriges Bild im Ordner (←)",
    next_file_tooltip: "Nächstes Bild im Ordner (→)",
    shortcuts_views: "1–9: Ansicht",
    shortcuts_ctrl_orig: "Ctrl (halten): Originalbild",
    shortcuts_zoom_pan: "Mausrad / Ziehen: Zoom & Pan · 0/F: Fit · =: 1:1",
    shortcuts_pin: "Klick: Pixel pinnen · Rechtsklick/Esc: lösen",
    shortcuts_nav_panel: "←/→: Ordner · Tab: Panel",
    pinned_badge: "GEPINNT",
    unpin_button: "Lösen",
    pin_hint: "Klick ins Bild pinnt Pixel",
    hover_coord: "Koordinate",
    analysis_peak: "Spitzenhelligkeit",
    analysis_percentiles: "Perzentile P99.9 / P99",
    analysis_gain_stats: "Gain Min / Mittel / Max",
    status_ctrl_hint: "Ctrl = Original",
    status_filter_nearest: "NEAREST",
    status_filter_linear: "LINEAR",
    cie_in_srgb: "in sRGB",
    cie_in_p3: "Display P3 (> sRGB)",
    cie_in_bt2020: "BT.2020 (> P3)",
    cie_outside_gamut: "ausserhalb BT.2020",
    mobile_info_button: "Info",
    mobile_orig_peek: "Orig",
    mobile_orig_peek_tooltip: "Gedrückt halten für Originalbild (SDR)",
    mobile_menu_tooltip: "Zoom, Sprache & Lizenzen",
    progress_reading_prefix: "lese",
    empty_open_hint_touch: "Bild wählen oder Beispiel laden, um Gain Map, HDR-Helligkeit und Farbraum zu analysieren.",
};

static EN: Strings = Strings {
    open_file: "Open file …",
    load_sample: "Load sample",
    embedded_sample_name: "Sample image (embedded)",
    no_file_short: "no file",
    no_file_status: "no file loaded",
    file_filter_images: "Images",
    view_label: "View:",
    ctrl_peek_tooltip: "Tip: Hold Ctrl to briefly show the original image in overlays",
    zoom_label: "Zoom:",
    zoom_fit: "Fit",
    licenses_button: "Licenses",
    lang_tooltip: "User interface language",

    status_uhdr: "Ultra HDR (Gain Map present)",
    status_sdr: "SDR (no Gain Map)",
    error_prefix: "Error",
    progress_loading_prefix: "loading",
    progress_decoding: "decoding image …",
    progress_analyzing: "analyzing histograms …",
    progress_done: "done …",
    progress_computing_view: "computing view",
    progress_rendering: "rendering view …",

    mode_sdr: "SDR image",
    mode_hdr_preview: "HDR preview (tone-mapped)",
    mode_gain_map: "Gain Map (Grayscale / RGB)",
    mode_overlay_pink: "Overlay: Pink (above SDR white only)",
    mode_overlay_colorscale: "Overlay: Color scale (above SDR white only)",
    mode_overlay_colorscale_all: "Overlay: Color scale (all pixels brighter/darker)",
    mode_overlay_hdr_highlight: "Overlay: HDR glow (true color above SDR white)",
    mode_overlay_wg_highlight: "Overlay: Wide-gamut glow (true color outside sRGB)",
    mode_overlay_hdr_and_gamut: "Overlay: HDR vs. Wide Gamut",

    sec_file_gainmap: "File / Gain Map",
    gainmap_label: "Gain Map:",
    gainmap_present: "PRESENT",
    gainmap_meta_only: "Metadata present, but Gain Map image not found",
    base_rendition_is_hdr_note: "Note: BaseRenditionIsHDR=true (base image is already HDR – analysis assumes an SDR base)",
    gainmap_absent: "not present (SDR only)",
    details_header: "Details",
    detail_format: "Format",
    detail_color_space: "Color space",
    detail_hdr_color_space: "HDR color space",
    detail_image_size: "Image size",
    detail_gm_channels: "Gain Map channels",
    gm_channels_3: "3 channels (RGB)",
    gm_channels_1: "1 channel (Monochrome)",
    detail_gm_native: "Gain Map (native)",
    detail_gm_compressed: "Gain Map (compressed)",
    detail_file_larger: "File size increase (Gain Map)",
    bytes_unit: "bytes",

    sec_analysis: "Brightness & Gain Map Analysis",
    hdr_pixels_label: "HDR pixels (> SDR white)",
    wg_pixels_label: "Wide-gamut pixels (> sRGB)",
    of_which_hdr: "of which",
    max_brightness_label: "Max brightness",
    headroom_usage_label: "Headroom usage",
    gain_mean_label: "Mean",
    gm_range_label: "Gain Map range",
    of_255: "of 0..255",
    sdr_white_label: "SDR white",
    ref_sdr_white_label: "Reference SDR white",

    sec_histograms: "Histograms",
    hist_sdr_title: "SDR (sRGB luminance, 8-bit)",
    hist_sdr_min: "0 (black)",
    hist_sdr_max: "255 (white)",
    hist_hdr_title: "HDR (log2 luminance rel. SDR white)",
    hist_black: "black",
    hist_gm_title: "Gain Map samples (0..255)",
    hist_no_data: "no data",
    sec_cie: "CIE Chromaticity Diagram (xy)",
    cie_title: "CIE 1931 xy (sRGB vs. Display P3)",

    sec_hover: "Cursor",
    hover_pixel: "Pixel",
    hover_gm_sample: "Gain Map sample",
    hover_gain_rgb: "Gain (R / G / B)",
    hover_gain_mono: "Gain (Gain Map)",
    hover_hdr_lum: "HDR luminance",
    hover_delta_lum: "Δ Luminance (effective)",
    hover_wide_gamut: "Wide Gamut",
    hover_over_srgb: "beyond sRGB",
    hover_in_srgb: "in sRGB",
    iso_raw_prefix: "ISO-21496-1 APP2 (raw data",

    empty_panel_title: "No file loaded yet.",
    empty_panel_hint: "Drop an Ultra HDR image (JPEG / AVIF / HEIF / JPEG XL) here or click \"Open file …\" / \"Load sample\".",
    empty_viewport_hint: "Drag & drop an Ultra HDR image (JPEG / AVIF / HEIF / JPEG XL) here or click \"Load sample\"",
    ctrl_peek_badge: "Original image (Ctrl)",
    legend_cs_over_sdr_title: "Color scale (above SDR white)",
    legend_cs_over_sdr_min: "0 (SDR white)",
    legend_cs_all_title: "Color scale (gain all pixels)",
    legend_darker: "darker",
    legend_unchanged: "unchanged",
    legend_brighter: "brighter",
    legend_3class_hdr_only: "HDR only (> SDR white)",
    legend_3class_wg_generic: "Wide Gamut (> sRGB)",
    legend_3class_wg_only_prefix: "Wide Gamut only",
    legend_3class_both: "HDR + Wide Gamut",
    licenses_window_title: "Licenses & Copyright Notices",
    filter_label: "Filter:",

    group_base_views: "Base views",
    group_hdr_overlays: "HDR analysis (> SDR white)",
    group_gamut_overlays: "Gamut analysis (> sRGB)",
    copy_report: "Copy",
    copied_ok: "Copied",
    copy_report_tooltip: "Copy technical summary to clipboard",
    shortcuts_tooltip: "Show keyboard shortcuts",
    toggle_panel_tooltip: "Toggle info panel (Tab)",
    prev_file_tooltip: "Previous image in folder (←)",
    next_file_tooltip: "Next image in folder (→)",
    shortcuts_views: "1–9: View mode",
    shortcuts_ctrl_orig: "Ctrl (hold): Original image",
    shortcuts_zoom_pan: "Wheel / Drag: Zoom & pan · 0/F: Fit · =: 1:1",
    shortcuts_pin: "Click: Pin pixel · Right-click/Esc: unpin",
    shortcuts_nav_panel: "←/→: Folder · Tab: Panel",
    pinned_badge: "PINNED",
    unpin_button: "Unpin",
    pin_hint: "Click image to pin pixel",
    hover_coord: "Coordinates",
    analysis_peak: "Peak brightness",
    analysis_percentiles: "Percentiles P99.9 / P99",
    analysis_gain_stats: "Gain Min / Mean / Max",
    status_ctrl_hint: "Ctrl = Original",
    status_filter_nearest: "NEAREST",
    status_filter_linear: "LINEAR",
    cie_in_srgb: "in sRGB",
    cie_in_p3: "Display P3 (> sRGB)",
    cie_in_bt2020: "BT.2020 (> P3)",
    cie_outside_gamut: "outside BT.2020",
    mobile_info_button: "Info",
    mobile_orig_peek: "Orig",
    mobile_orig_peek_tooltip: "Hold to peek at original SDR image",
    mobile_menu_tooltip: "Zoom, language & licenses",
    progress_reading_prefix: "reading",
    empty_open_hint_touch: "Open an image or load the sample to inspect gain map, HDR luminance and gamut.",
};

static FR: Strings = Strings {
    open_file: "Ouvrir …",
    load_sample: "Charger l'exemple",
    embedded_sample_name: "Image d'exemple (intégrée)",
    no_file_short: "aucun fichier",
    no_file_status: "aucun fichier chargé",
    file_filter_images: "Images",
    view_label: "Affichage :",
    ctrl_peek_tooltip: "Astuce : maintenir Ctrl pour afficher brièvement l'image originale dans les superpositions",
    zoom_label: "Zoom :",
    zoom_fit: "Ajuster",
    licenses_button: "Licences",
    lang_tooltip: "Langue de l'interface",

    status_uhdr: "Ultra HDR (Gain Map présente)",
    status_sdr: "SDR (aucune Gain Map)",
    error_prefix: "Erreur",
    progress_loading_prefix: "chargement",
    progress_decoding: "décodage de l'image …",
    progress_analyzing: "analyse des histogrammes …",
    progress_done: "terminé …",
    progress_computing_view: "calcul de la vue",
    progress_rendering: "rendu de la vue …",

    mode_sdr: "Image SDR",
    mode_hdr_preview: "Aperçu HDR (tonemapping)",
    mode_gain_map: "Gain Map (Niveaux de gris / RGB)",
    mode_overlay_pink: "Superposition : Rose (> blanc SDR)",
    mode_overlay_colorscale: "Superposition : Échelle de couleurs (> blanc SDR)",
    mode_overlay_colorscale_all: "Superposition : Échelle de couleurs (tous les pixels)",
    mode_overlay_hdr_highlight: "Superposition : Éclat HDR (couleurs réelles > blanc SDR)",
    mode_overlay_wg_highlight: "Superposition : Éclat Wide Gamut (couleurs hors sRGB)",
    mode_overlay_hdr_and_gamut: "Superposition : HDR vs. Wide Gamut",

    sec_file_gainmap: "Fichier / Gain Map",
    gainmap_label: "Gain Map :",
    gainmap_present: "PRÉSENTE",
    gainmap_meta_only: "Métadonnées présentes, mais image Gain Map introuvable",
    base_rendition_is_hdr_note: "Remarque : BaseRenditionIsHDR=true (l'image de base est déjà HDR – l'analyse suppose une base SDR)",
    gainmap_absent: "absente (SDR uniquement)",
    details_header: "Détails",
    detail_format: "Format",
    detail_color_space: "Espace colorimétrique",
    detail_hdr_color_space: "Espace HDR",
    detail_image_size: "Dimensions",
    detail_gm_channels: "Canaux Gain Map",
    gm_channels_3: "3 canaux (RGB)",
    gm_channels_1: "1 canal (Monochrome)",
    detail_gm_native: "Gain Map (natif)",
    detail_gm_compressed: "Gain Map (compressée)",
    detail_file_larger: "Surcoût fichier (Gain Map)",
    bytes_unit: "octets",

    sec_analysis: "Analyse luminosité & Gain Map",
    hdr_pixels_label: "Pixels HDR (> blanc SDR)",
    wg_pixels_label: "Pixels Wide Gamut (> sRGB)",
    of_which_hdr: "dont",
    max_brightness_label: "Luminosité max.",
    headroom_usage_label: "Utilisation Headroom",
    gain_mean_label: "Moy.",
    gm_range_label: "Plage Gain Map",
    of_255: "sur 0..255",
    sdr_white_label: "Blanc SDR",
    ref_sdr_white_label: "Référence blanc SDR",

    sec_histograms: "Histogrammes",
    hist_sdr_title: "SDR (luminance sRGB, 8 bits)",
    hist_sdr_min: "0 (noir)",
    hist_sdr_max: "255 (blanc)",
    hist_hdr_title: "HDR (luminance log2 rel. blanc SDR)",
    hist_black: "noir",
    hist_gm_title: "Échantillons Gain Map (0..255)",
    hist_no_data: "aucune donnée",
    sec_cie: "Diagramme chromatique CIE (xy)",
    cie_title: "CIE 1931 xy (sRGB vs. Display P3)",

    sec_hover: "Curseur",
    hover_pixel: "Pixel",
    hover_gm_sample: "Échantillon Gain Map",
    hover_gain_rgb: "Gain (R / V / B)",
    hover_gain_mono: "Gain (Gain Map)",
    hover_hdr_lum: "Luminance HDR",
    hover_delta_lum: "Δ Luminance (effectif)",
    hover_wide_gamut: "Wide Gamut",
    hover_over_srgb: "hors sRGB",
    hover_in_srgb: "dans sRGB",
    iso_raw_prefix: "ISO-21496-1 APP2 (données brutes",

    empty_panel_title: "Aucun fichier chargé.",
    empty_panel_hint: "Déposez une image Ultra HDR (JPEG / AVIF / HEIF / JPEG XL) ou cliquez sur « Ouvrir … » / « Charger l'exemple ».",
    empty_viewport_hint: "Glissez-déposez une image Ultra HDR (JPEG / AVIF / HEIF / JPEG XL) ici ou cliquez sur « Charger l'exemple »",
    ctrl_peek_badge: "Image originale (Ctrl)",
    legend_cs_over_sdr_title: "Échelle de couleurs (> blanc SDR)",
    legend_cs_over_sdr_min: "0 (Blanc SDR)",
    legend_cs_all_title: "Échelle de couleurs (gain tous pixels)",
    legend_darker: "plus sombre",
    legend_unchanged: "inchangé",
    legend_brighter: "plus clair",
    legend_3class_hdr_only: "HDR seul (> blanc SDR)",
    legend_3class_wg_generic: "Wide Gamut (> sRGB)",
    legend_3class_wg_only_prefix: "Wide Gamut seul",
    legend_3class_both: "HDR + Wide Gamut",
    licenses_window_title: "Licences et mentions de droits d'auteur",
    filter_label: "Filtre :",

    group_base_views: "Vues de base",
    group_hdr_overlays: "Analyse HDR (> blanc SDR)",
    group_gamut_overlays: "Analyse Gamut (> sRGB)",
    copy_report: "Copier",
    copied_ok: "Copié",
    copy_report_tooltip: "Copier le résumé technique dans le presse-papiers",
    shortcuts_tooltip: "Afficher les raccourcis clavier",
    toggle_panel_tooltip: "Afficher/masquer le panneau d'infos (Tab)",
    prev_file_tooltip: "Image précédente dans le dossier (←)",
    next_file_tooltip: "Image suivante dans le dossier (→)",
    shortcuts_views: "1–9 : Vue",
    shortcuts_ctrl_orig: "Ctrl (maintenir) : Image originale",
    shortcuts_zoom_pan: "Molette / Glisser : Zoom & pan · 0/F : Ajuster · = : 1:1",
    shortcuts_pin: "Clic : Épingler pixel · Clic droit/Échap : libérer",
    shortcuts_nav_panel: "←/→ : Dossier · Tab : Panneau",
    pinned_badge: "ÉPINGLÉ",
    unpin_button: "Libérer",
    pin_hint: "Cliquer l'image pour épingler",
    hover_coord: "Coordonnées",
    analysis_peak: "Luminosité max.",
    analysis_percentiles: "Centiles P99.9 / P99",
    analysis_gain_stats: "Gain Min / Moy. / Max",
    status_ctrl_hint: "Ctrl = Original",
    status_filter_nearest: "NEAREST",
    status_filter_linear: "LINEAR",
    cie_in_srgb: "dans sRGB",
    cie_in_p3: "Display P3 (> sRGB)",
    cie_in_bt2020: "BT.2020 (> P3)",
    cie_outside_gamut: "hors BT.2020",
    mobile_info_button: "Infos",
    mobile_orig_peek: "Orig",
    mobile_orig_peek_tooltip: "Maintenir pour voir l'image SDR originale",
    mobile_menu_tooltip: "Zoom, langue et licences",
    progress_reading_prefix: "lecture",
    empty_open_hint_touch: "Ouvrez une image ou chargez l'exemple pour analyser la gain map, la luminance HDR et le gamut.",
};

static IT: Strings = Strings {
    open_file: "Apri file …",
    load_sample: "Carica esempio",
    embedded_sample_name: "Immagine di esempio (integrata)",
    no_file_short: "nessun file",
    no_file_status: "nessun file caricato",
    file_filter_images: "Immagini",
    view_label: "Vista:",
    ctrl_peek_tooltip: "Suggerimento: tieni premuto Ctrl per mostrare brevemente l'immagine originale negli overlay",
    zoom_label: "Zoom:",
    zoom_fit: "Adatta",
    licenses_button: "Licenze",
    lang_tooltip: "Lingua dell'interfaccia",

    status_uhdr: "Ultra HDR (Gain Map presente)",
    status_sdr: "SDR (nessuna Gain Map)",
    error_prefix: "Errore",
    progress_loading_prefix: "caricamento",
    progress_decoding: "decodifica immagine …",
    progress_analyzing: "analisi istogrammi …",
    progress_done: "completato …",
    progress_computing_view: "calcolo vista",
    progress_rendering: "rendering vista …",

    mode_sdr: "Immagine SDR",
    mode_hdr_preview: "Anteprima HDR (tonemapping)",
    mode_gain_map: "Gain Map (Scala di grigi / RGB)",
    mode_overlay_pink: "Overlay: Rosa (solo oltre il bianco SDR)",
    mode_overlay_colorscale: "Overlay: Scala cromatica (solo oltre bianco SDR)",
    mode_overlay_colorscale_all: "Overlay: Scala cromatica (tutti i pixel)",
    mode_overlay_hdr_highlight: "Overlay: Bagliore HDR (colore reale oltre bianco SDR)",
    mode_overlay_wg_highlight: "Overlay: Bagliore Wide Gamut (colore reale fuori sRGB)",
    mode_overlay_hdr_and_gamut: "Overlay: HDR vs. Wide Gamut",

    sec_file_gainmap: "File / Gain Map",
    gainmap_label: "Gain Map:",
    gainmap_present: "PRESENTE",
    gainmap_meta_only: "Metadati presenti, ma immagine Gain Map non trovata",
    base_rendition_is_hdr_note: "Nota: BaseRenditionIsHDR=true (l'immagine base è già HDR – l'analisi assume una base SDR)",
    gainmap_absent: "non presente (solo SDR)",
    details_header: "Dettagli",
    detail_format: "Formato",
    detail_color_space: "Spazio colore",
    detail_hdr_color_space: "Spazio colore HDR",
    detail_image_size: "Dimensioni",
    detail_gm_channels: "Canali Gain Map",
    gm_channels_3: "3 canali (RGB)",
    gm_channels_1: "1 canale (Monocromatico)",
    detail_gm_native: "Gain Map (nativo)",
    detail_gm_compressed: "Gain Map (compressa)",
    detail_file_larger: "Aumento file (Gain Map)",
    bytes_unit: "byte",

    sec_analysis: "Analisi luminosità & Gain Map",
    hdr_pixels_label: "Pixel HDR (> bianco SDR)",
    wg_pixels_label: "Pixel Wide Gamut (> sRGB)",
    of_which_hdr: "di cui",
    max_brightness_label: "Luminosità max.",
    headroom_usage_label: "Utilizzo Headroom",
    gain_mean_label: "Media",
    gm_range_label: "Intervallo Gain Map",
    of_255: "su 0..255",
    sdr_white_label: "Bianco SDR",
    ref_sdr_white_label: "Riferimento bianco SDR",

    sec_histograms: "Istogrammi",
    hist_sdr_title: "SDR (luminanza sRGB, 8 bit)",
    hist_sdr_min: "0 (nero)",
    hist_sdr_max: "255 (bianco)",
    hist_hdr_title: "HDR (luminanza log2 rel. bianco SDR)",
    hist_black: "nero",
    hist_gm_title: "Campioni Gain Map (0..255)",
    hist_no_data: "nessun dato",
    sec_cie: "Diagramma cromatico CIE (xy)",
    cie_title: "CIE 1931 xy (sRGB vs. Display P3)",

    sec_hover: "Cursore",
    hover_pixel: "Pixel",
    hover_gm_sample: "Campione Gain Map",
    hover_gain_rgb: "Gain (R / G / B)",
    hover_gain_mono: "Gain (Gain Map)",
    hover_hdr_lum: "Luminanza HDR",
    hover_delta_lum: "Δ Luminanza (effettiva)",
    hover_wide_gamut: "Wide Gamut",
    hover_over_srgb: "oltre sRGB",
    hover_in_srgb: "in sRGB",
    iso_raw_prefix: "ISO-21496-1 APP2 (dati grezzi",

    empty_panel_title: "Nessun file caricato.",
    empty_panel_hint: "Trascina qui un'immagine Ultra HDR (JPEG / AVIF / HEIF / JPEG XL) o clicca su «Apri file …» / «Carica esempio».",
    empty_viewport_hint: "Trascina qui un'immagine Ultra HDR (JPEG / AVIF / HEIF / JPEG XL) o clicca su «Carica esempio»",
    ctrl_peek_badge: "Immagine originale (Ctrl)",
    legend_cs_over_sdr_title: "Scala cromatica (> bianco SDR)",
    legend_cs_over_sdr_min: "0 (Bianco SDR)",
    legend_cs_all_title: "Scala cromatica (gain tutti i pixel)",
    legend_darker: "più scuro",
    legend_unchanged: "invariato",
    legend_brighter: "più chiaro",
    legend_3class_hdr_only: "Solo HDR (> bianco SDR)",
    legend_3class_wg_generic: "Wide Gamut (> sRGB)",
    legend_3class_wg_only_prefix: "Solo Wide Gamut",
    legend_3class_both: "HDR + Wide Gamut",
    licenses_window_title: "Licenze e note di copyright",
    filter_label: "Filtro:",

    group_base_views: "Viste di base",
    group_hdr_overlays: "Analisi HDR (> bianco SDR)",
    group_gamut_overlays: "Analisi Gamut (> sRGB)",
    copy_report: "Copia",
    copied_ok: "Copiato",
    copy_report_tooltip: "Copia il riepilogo tecnico negli appunti",
    shortcuts_tooltip: "Mostra scorciatoie da tastiera",
    toggle_panel_tooltip: "Mostra/nascondi pannello info (Tab)",
    prev_file_tooltip: "Immagine precedente nella cartella (←)",
    next_file_tooltip: "Immagine seguente nella cartella (→)",
    shortcuts_views: "1–9: Vista",
    shortcuts_ctrl_orig: "Ctrl (tieni): Immagine originale",
    shortcuts_zoom_pan: "Rotella / Trascina: Zoom & pan · 0/F: Adatta · =: 1:1",
    shortcuts_pin: "Clic: Fissa pixel · Tasto destro/Esc: sblocca",
    shortcuts_nav_panel: "←/→: Cartella · Tab: Pannello",
    pinned_badge: "FISSATO",
    unpin_button: "Sblocca",
    pin_hint: "Clic sull'immagine per fissare",
    hover_coord: "Coordinate",
    analysis_peak: "Luminosità di picco",
    analysis_percentiles: "Percentili P99.9 / P99",
    analysis_gain_stats: "Gain Min / Media / Max",
    status_ctrl_hint: "Ctrl = Originale",
    status_filter_nearest: "NEAREST",
    status_filter_linear: "LINEAR",
    cie_in_srgb: "in sRGB",
    cie_in_p3: "Display P3 (> sRGB)",
    cie_in_bt2020: "BT.2020 (> P3)",
    cie_outside_gamut: "fuori BT.2020",
    mobile_info_button: "Info",
    mobile_orig_peek: "Orig",
    mobile_orig_peek_tooltip: "Tieni premuto per vedere l'originale SDR",
    mobile_menu_tooltip: "Zoom, lingua e licenze",
    progress_reading_prefix: "lettura",
    empty_open_hint_touch: "Apri un'immagine o carica l'esempio per analizzare gain map, luminanza HDR e gamut.",
};

/// Return the static translation table for `lang`.
pub fn strings(lang: Lang) -> &'static Strings {
    match lang {
        Lang::De => &DE,
        Lang::En => &EN,
        Lang::Fr => &FR,
        Lang::It => &IT,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::render::ViewMode;

    #[test]
    fn parses_bcp47_and_posix_locale_tags() {
        assert_eq!(Lang::from_locale_tag("de-CH"), Some(Lang::De));
        assert_eq!(Lang::from_locale_tag("de_DE.UTF-8"), Some(Lang::De));
        assert_eq!(Lang::from_locale_tag("gsw-CH"), Some(Lang::De));
        assert_eq!(Lang::from_locale_tag("fr-CH"), Some(Lang::Fr));
        assert_eq!(Lang::from_locale_tag("fr_FR@euro"), Some(Lang::Fr));
        assert_eq!(Lang::from_locale_tag("it-IT"), Some(Lang::It));
        assert_eq!(Lang::from_locale_tag("en-US"), Some(Lang::En));
        assert_eq!(Lang::from_locale_tag("es-ES"), None);
        assert_eq!(Lang::from_locale_tag("C"), None);
        assert_eq!(Lang::from_locale_tag("POSIX"), None);
    }

    #[test]
    fn resolves_priority_list_with_english_fallback() {
        assert_eq!(
            Lang::resolve_from_tags(["rm-CH", "de-CH", "en-US"]),
            Lang::De
        );
        assert_eq!(Lang::resolve_from_tags(["es-ES", "fr-CH"]), Lang::Fr);
        assert_eq!(Lang::resolve_from_tags(["ja-JP", "it-CH"]), Lang::It);
        assert_eq!(Lang::resolve_from_tags(["ja-JP", "zh-CN"]), Lang::En);
        assert_eq!(
            Lang::resolve_from_tags(std::iter::empty::<&str>()),
            Lang::En
        );
    }

    #[test]
    fn all_languages_provide_view_mode_labels_and_swiss_german_has_no_eszett() {
        for lang in Lang::ALL {
            for mode in ViewMode::ALL {
                let lbl = mode.label_i18n(lang);
                assert!(!lbl.is_empty());
                if lang == Lang::De {
                    assert!(!lbl.contains('\u{00DF}'), "Eszett found in DE label: {lbl}");
                }
            }
        }
        let de = strings(Lang::De);
        for s in [
            de.open_file,
            de.ctrl_peek_tooltip,
            de.detail_image_size,
            de.detail_file_larger,
            de.hdr_pixels_label,
            de.legend_3class_hdr_only,
            de.empty_panel_hint,
        ] {
            assert!(!s.contains('\u{00DF}'), "Eszett found in DE string: {s}");
        }
    }
}
