//! egui application: technical viewer + inspector panel for Ultra-HDR images.
//! Runs natively (eframe run_native) and in the browser (wasm32, WebRunner).

use crate::analyze::{self, Analysis, PixelInfo, SDR_WHITE_NITS};
use crate::hist_widget::{self, HistKind};
use crate::i18n::{self, Lang};
use crate::model::{self, LoadedImage};
use crate::render::{self, ViewMode};
use eframe::egui;
use egui::{Color32, Pos2, Rect, Sense, TextureHandle, TextureOptions, Vec2};
use image::RgbaImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};

const MIN_ZOOM: f32 = 0.1;
const MAX_ZOOM: f32 = 16.0;
const NEAREST_ZOOM_THRESHOLD: f32 = 2.0;
/// Viewport width below which the UI switches to compact / mobile layout.
const COMPACT_WIDTH: f32 = 760.0;

const SUPPORTED_EXTS: &[&str] = &["jpg", "jpeg", "avif", "jxl", "heic", "heif", "hif", "png"];

/// Async file events from the web file picker or drag & drop.
#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
enum WebFileEvent {
    Reading(String),
    Ready(String, Result<Vec<u8>, String>),
}

/// Shared progress state, updated by background jobs.
#[derive(Clone)]
struct ProgressState {
    label: String,
    frac: f32,
}

/// Where the bytes for a load job come from.
enum LoadSrc {
    Bytes(Vec<u8>),
    #[cfg(not(target_arch = "wasm32"))]
    Path(PathBuf),
}

/// Result of a background job, delivered via channel (2-stage load: Decoded -> Analyzed).
enum JobResult {
    Decoded {
        gen_id: u64,
        name: String,
        result: Result<Arc<LoadedImage>, String>,
    },
    Analyzed {
        gen_id: u64,
        analysis: Box<Analysis>,
    },
    Rendered {
        gen_id: u64,
        mode: ViewMode,
        rgba: RgbaImage,
    },
}

fn set_progress(prog: &Arc<Mutex<ProgressState>>, ctx: &egui::Context, frac: f32, label: &str) {
    if let Ok(mut p) = prog.lock() {
        p.frac = frac.clamp(0.0, 1.0);
        p.label = label.to_string();
    }
    ctx.request_repaint();
}

/// Yield back to the browser event loop so pending loading UI / decoded frames
/// are actually painted before synchronous WASM CPU work starts.
#[cfg(target_arch = "wasm32")]
async fn yield_frame() {
    use wasm_bindgen::JsCast;
    let promise = web_sys::js_sys::Promise::new(&mut |resolve, _reject| {
        if let Some(win) = web_sys::window() {
            let _ = win
                .set_timeout_with_callback_and_timeout_and_arguments_0(resolve.unchecked_ref(), 25);
        } else {
            let _ = resolve.call0(&wasm_bindgen::JsValue::NULL);
        }
    });
    let _ = wasm_bindgen_futures::JsFuture::from(promise).await;
}

/// Structured status bar message so changing the UI language updates it immediately.
enum StatusMsg {
    NoFile,
    Loaded {
        name: String,
        w: u32,
        h: u32,
        has_gain_map: bool,
    },
    Error(String),
}

impl StatusMsg {
    fn format(&self, lang: Lang) -> String {
        let s = i18n::strings(lang);
        match self {
            StatusMsg::NoFile => s.no_file_status.to_string(),
            StatusMsg::Loaded {
                name,
                w,
                h,
                has_gain_map,
            } => {
                let gm = if *has_gain_map {
                    s.status_uhdr
                } else {
                    s.status_sdr
                };
                format!("{name} – {w}×{h} px – {gm}")
            }
            StatusMsg::Error(e) => format!("{}: {e}", s.error_prefix),
        }
    }
}

pub struct HdrViewerApp {
    lang: Lang,
    image: Option<Arc<LoadedImage>>,
    analysis: Option<Analysis>,
    mode: ViewMode,
    /// When true, scale automatically to fit the viewport (centered).
    zoom_fit: bool,
    /// Manual zoom factor (`1.0` = 100 % / 1:1 pixels).
    zoom_scale: f32,
    /// Pan offset relative to the viewport center, in screen points.
    pan: Vec2,
    /// Cached GPU textures keyed by `(mode, nearest_filter)`.
    textures: HashMap<(ViewMode, bool), TextureHandle>,
    /// Last rendered non-SDR image kept in CPU memory so toggling LINEAR <-> NEAREST
    /// when crossing 200 % zoom is instantaneous without re-running the pixel loop.
    last_rendered: Option<(ViewMode, egui::ColorImage)>,
    path: Option<PathBuf>,
    /// Sibling image files in the same folder (desktop only, for ← / → navigation).
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    siblings: Vec<PathBuf>,
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    sibling_idx: Option<usize>,
    status: StatusMsg,
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    web_file_tx: mpsc::Sender<WebFileEvent>,
    web_file_rx: mpsc::Receiver<WebFileEvent>,
    job_tx: mpsc::Sender<JobResult>,
    job_rx: mpsc::Receiver<JobResult>,
    progress: Option<Arc<Mutex<ProgressState>>>,
    load_pending: bool,
    analyze_pending: bool,
    pending_render: Option<ViewMode>,
    /// Monotonic generation incremented on every new image load to drop stale jobs.
    image_gen: u64,
    /// Pixel currently under the mouse cursor in base-image coordinates.
    hover: Option<(u32, u32)>,
    /// Pixel pinned by left-clicking/tapping the image (stays locked while switching views).
    pinned: Option<(u32, u32)>,
    /// Whether the inspector panel / mobile bottom sheet is visible (`Tab` toggles).
    show_panel: bool,
    /// Set after the first frame initializes `show_panel` based on viewport width.
    panel_initialized: bool,
    /// True while the mobile `Orig` hold-to-peek button is pressed.
    touch_peek_original: bool,
    /// Whether the compact keyboard-shortcut cheat-sheet bar is visible (`?` toggles).
    show_shortcuts: bool,
    /// Timestamp (`input.time`) until which the Copy button shows "Copied".
    copied_until: Option<f64>,
    /// Whether the license window is open.
    show_licenses: bool,
    /// Optional case-insensitive filter in the license window.
    license_filter: String,
}

impl Default for HdrViewerApp {
    fn default() -> Self {
        Self::new()
    }
}

impl HdrViewerApp {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        let (jtx, jrx) = mpsc::channel();
        Self {
            lang: Lang::detect(),
            image: None,
            analysis: None,
            mode: ViewMode::Sdr,
            zoom_fit: true,
            zoom_scale: 1.0,
            pan: Vec2::ZERO,
            textures: HashMap::new(),
            last_rendered: None,
            path: None,
            siblings: Vec::new(),
            sibling_idx: None,
            status: StatusMsg::NoFile,
            web_file_tx: tx,
            web_file_rx: rx,
            job_tx: jtx,
            job_rx: jrx,
            progress: None,
            load_pending: false,
            analyze_pending: false,
            pending_render: None,
            image_gen: 0,
            hover: None,
            pinned: None,
            show_panel: true,
            panel_initialized: false,
            touch_peek_original: false,
            show_shortcuts: false,
            copied_until: None,
            show_licenses: false,
            license_filter: String::new(),
        }
    }

    fn reset_view(&mut self) {
        self.zoom_fit = true;
        self.zoom_scale = 1.0;
        self.pan = Vec2::ZERO;
    }

    fn effective_zoom(&self, avail: Vec2, w: u32, h: u32) -> f32 {
        if self.zoom_fit {
            (avail.x / w.max(1) as f32)
                .min(avail.y / h.max(1) as f32)
                .clamp(MIN_ZOOM, 1.0)
        } else {
            self.zoom_scale.clamp(MIN_ZOOM, MAX_ZOOM)
        }
    }

    /// Start 2-stage loading in the background:
    /// Stage 1 decodes the image and displays it immediately;
    /// Stage 2 runs full-image histogram & gamut analysis.
    fn spawn_load(&mut self, ctx: &egui::Context, name: String, src: LoadSrc) {
        self.image_gen = self.image_gen.wrapping_add(1);
        let gen_id = self.image_gen;
        let s = i18n::strings(self.lang);
        let prog = Arc::new(Mutex::new(ProgressState {
            label: format!("{} {name} …", s.progress_loading_prefix),
            frac: 0.10,
        }));
        self.progress = Some(prog.clone());
        self.load_pending = true;
        self.analyze_pending = false;
        self.pending_render = None;
        ctx.request_repaint();

        let tx = self.job_tx.clone();
        let ctx2 = ctx.clone();

        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let data = match &src {
                LoadSrc::Bytes(b) => Ok(b.clone()),
                LoadSrc::Path(p) => std::fs::read(p).map_err(|e| e.to_string()),
            };
            let decoded = match data {
                Err(e) => Err(e),
                Ok(d) => {
                    set_progress(&prog, &ctx2, 0.25, s.progress_decoding);
                    model::load_from_bytes(&name, &d).map(Arc::new)
                }
            };
            match decoded {
                Err(e) => {
                    let _ = tx.send(JobResult::Decoded {
                        gen_id,
                        name,
                        result: Err(e),
                    });
                    ctx2.request_repaint();
                }
                Ok(img) => {
                    let _ = tx.send(JobResult::Decoded {
                        gen_id,
                        name,
                        result: Ok(img.clone()),
                    });
                    set_progress(&prog, &ctx2, 0.65, s.progress_analyzing);
                    let a = analyze::analyze(&img);
                    set_progress(&prog, &ctx2, 0.95, s.progress_done);
                    let _ = tx.send(JobResult::Analyzed {
                        gen_id,
                        analysis: Box::new(a),
                    });
                    ctx2.request_repaint();
                }
            }
        });

        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            set_progress(&prog, &ctx2, 0.20, s.progress_decoding);
            // Let the browser paint the loading overlay before synchronous decode starts.
            yield_frame().await;
            let LoadSrc::Bytes(d) = src;
            match model::load_from_bytes(&name, &d).map(Arc::new) {
                Err(e) => {
                    let _ = tx.send(JobResult::Decoded {
                        gen_id,
                        name,
                        result: Err(e),
                    });
                    ctx2.request_repaint();
                }
                Ok(img) => {
                    let _ = tx.send(JobResult::Decoded {
                        gen_id,
                        name,
                        result: Ok(img.clone()),
                    });
                    set_progress(&prog, &ctx2, 0.65, s.progress_analyzing);
                    // Let the browser paint the decoded image before running full analysis.
                    yield_frame().await;
                    let a = analyze::analyze(&img);
                    set_progress(&prog, &ctx2, 0.95, s.progress_done);
                    let _ = tx.send(JobResult::Analyzed {
                        gen_id,
                        analysis: Box::new(a),
                    });
                    ctx2.request_repaint();
                }
            }
        });
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn scan_siblings(&mut self, path: &std::path::Path) {
        self.siblings.clear();
        self.sibling_idx = None;
        let Some(parent) = path.parent() else {
            return;
        };
        let Ok(rd) = std::fs::read_dir(parent) else {
            return;
        };
        let mut list: Vec<PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                        SUPPORTED_EXTS.contains(&ext.to_ascii_lowercase().as_str())
                    })
            })
            .collect();
        list.sort_by(|a, b| {
            let na = a
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            let nb = b
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            na.cmp(&nb)
        });
        let target_name = path.file_name();
        self.sibling_idx = list.iter().position(|p| p.file_name() == target_name);
        self.siblings = list;
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_path(&mut self, ctx: &egui::Context, path: PathBuf) {
        self.scan_siblings(&path);
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.spawn_load(ctx, name, LoadSrc::Path(path));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn step_sibling(&mut self, ctx: &egui::Context, delta: isize) {
        if self.siblings.len() < 2 {
            return;
        }
        let cur = self.sibling_idx.unwrap_or(0) as isize;
        let len = self.siblings.len() as isize;
        let next = (cur + delta).rem_euclid(len) as usize;
        self.sibling_idx = Some(next);
        let path = self.siblings[next].clone();
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        self.spawn_load(ctx, name, LoadSrc::Path(path));
    }

    fn open_bytes(&mut self, ctx: &egui::Context, name: &str, data: Vec<u8>) {
        self.siblings.clear();
        self.sibling_idx = None;
        self.spawn_load(ctx, name.to_string(), LoadSrc::Bytes(data));
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn open_dialog(&mut self, ctx: &egui::Context) {
        let dlg = rfd::FileDialog::new()
            .add_filter(i18n::strings(self.lang).file_filter_images, SUPPORTED_EXTS);
        if let Some(p) = dlg.pick_file() {
            self.open_path(ctx, p);
        }
    }

    #[cfg(target_arch = "wasm32")]
    fn open_dialog(&mut self, ctx: &egui::Context) {
        let tx = self.web_file_tx.clone();
        let ctx2 = ctx.clone();
        let filter_name = i18n::strings(self.lang).file_filter_images;
        wasm_bindgen_futures::spawn_local(async move {
            let dlg = rfd::AsyncFileDialog::new().add_filter(filter_name, SUPPORTED_EXTS);
            if let Some(h) = dlg.pick_file().await {
                let name = h.file_name();
                let _ = tx.send(WebFileEvent::Reading(name.clone()));
                ctx2.request_repaint();
                yield_frame().await;
                let bytes = h.read().await;
                let _ = tx.send(WebFileEvent::Ready(name, Ok(bytes)));
                ctx2.request_repaint();
            }
        });
    }

    /// Return the cached texture for `(mode, nearest)`. Uploads `Sdr` or the
    /// last-rendered CPU buffer immediately on filter switches; otherwise kicks
    /// off a background render job.
    fn ensure_texture(
        &mut self,
        ctx: &egui::Context,
        mode: ViewMode,
        nearest: bool,
    ) -> Option<TextureHandle> {
        if let Some(t) = self.textures.get(&(mode, nearest)) {
            return Some(t.clone());
        }
        let opts = if nearest {
            TextureOptions::NEAREST
        } else {
            TextureOptions::LINEAR
        };
        let img = self.image.clone()?;
        if mode == ViewMode::Sdr && img.base_primaries() == crate::colorspace::ColorPrimaries::Srgb
        {
            let (w, h) = img.base.dimensions();
            let ci = egui::ColorImage::from_rgb([w as usize, h as usize], img.base.as_raw());
            let tex = ctx.load_texture(format!("view-Sdr-{nearest}"), ci, opts);
            self.textures.insert((ViewMode::Sdr, nearest), tex.clone());
            return Some(tex);
        }
        if let Some((cached_mode, ci)) = &self.last_rendered {
            if *cached_mode == mode {
                let tex = ctx.load_texture(format!("view-{mode:?}-{nearest}"), ci.clone(), opts);
                self.textures.insert((mode, nearest), tex.clone());
                return Some(tex);
            }
        }
        if self.pending_render.is_some() {
            return None;
        }
        let axis_max = self
            .analysis
            .as_ref()
            .map(|a| a.hdr_axis_max)
            .unwrap_or(1.0);
        let s = i18n::strings(self.lang);
        let prog = Arc::new(Mutex::new(ProgressState {
            label: format!(
                "{} „{}“ …",
                s.progress_computing_view,
                mode.label_i18n(self.lang)
            ),
            frac: 0.0,
        }));
        self.progress = Some(prog.clone());
        self.pending_render = Some(mode);
        ctx.request_repaint();
        let gen_id = self.image_gen;
        let tx = self.job_tx.clone();
        let ctx2 = ctx.clone();

        #[cfg(not(target_arch = "wasm32"))]
        std::thread::spawn(move || {
            let rgba = render::render_with_progress(&img, mode, axis_max, &|f| {
                set_progress(&prog, &ctx2, f, s.progress_rendering)
            });
            let _ = tx.send(JobResult::Rendered { gen_id, mode, rgba });
            ctx2.request_repaint();
        });

        #[cfg(target_arch = "wasm32")]
        wasm_bindgen_futures::spawn_local(async move {
            yield_frame().await;
            let rgba = render::render_with_progress(&img, mode, axis_max, &|f| {
                set_progress(&prog, &ctx2, f, s.progress_rendering)
            });
            let _ = tx.send(JobResult::Rendered { gen_id, mode, rgba });
            ctx2.request_repaint();
        });
        None
    }

    /// Build a plain-text technical summary (similar to `hdrinfo`) for clipboard export.
    fn format_clipboard_report(
        img: &LoadedImage,
        a: &Analysis,
        pinned_pi: Option<&PixelInfo>,
    ) -> String {
        let mut out = String::new();
        let (w, h) = img.base.dimensions();
        out.push_str(&format!(
            "File: {}\nFormat: {} ({w}x{h} px, {} bytes)\n",
            img.path.display(),
            img.format,
            img.file_bytes
        ));
        if let Some(cs) = &img.color_space {
            out.push_str(&format!("Color space: {cs}\n"));
        }
        if let Some(acs) = &img.alt_color_space {
            if img.color_space.as_deref() != Some(acs.as_str()) {
                out.push_str(&format!("HDR color space: {acs}\n"));
            }
        }
        if let Some(m) = &img.metadata {
            out.push_str(&format!(
                "Gain Map: {} ({})\n",
                if m.multichannel {
                    "3ch RGB"
                } else {
                    "1ch Mono"
                },
                if img.gain_map.is_some() {
                    "present"
                } else {
                    "metadata only"
                }
            ));
            if let Some(n) = img.gain_map_bytes {
                if let Some(p) = img.gain_map_size_percent() {
                    out.push_str(&format!("Gain Map size: {n} bytes (+{p:.1} %)\n"));
                } else {
                    out.push_str(&format!("Gain Map size: {n} bytes\n"));
                }
            }
        } else {
            out.push_str("Gain Map: none (SDR)\n");
        }
        out.push_str(&format!(
            "HDR pixels (> SDR white): {:.1} % ({} px)\n",
            a.hdr_pixel_percent(),
            a.hdr_pixel_count
        ));
        out.push_str(&format!(
            "Wide-gamut pixels (> sRGB): {:.1} % ({} px, {} also HDR)\n",
            a.wide_gamut_pixel_percent(),
            a.wide_gamut_pixel_count,
            a.hdr_and_wide_gamut_count
        ));
        let mean_g = a.mean_log2_gain() as f32;
        out.push_str(&format!(
            "Brightness: Max {:.1} cd/m^2 ({:+.2} EV) | P99.9 {:.1} | P99 {:.1} cd/m^2\n",
            a.max_nits(),
            a.max_hdr_log2_lum,
            a.p999_nits(),
            a.p99_nits()
        ));
        out.push_str(&format!(
            "Gain (EV): Min {:+.2} | Mean {:+.2} | Max {:+.2}\n",
            a.min_log2_gain, mean_g, a.max_log2_gain
        ));
        if let Some(pi) = pinned_pi {
            out.push_str(&format!(
                "Pinned pixel ({}, {}): SDR RGB({}, {}, {}) {:.0} cd/m^2 | Gain {:+.3} EV | HDR {:.0} cd/m^2 ({:+.3} EV) | Gamut {}\n",
                pi.x,
                pi.y,
                pi.sdr_rgb[0],
                pi.sdr_rgb[1],
                pi.sdr_rgb[2],
                pi.sdr_nits,
                pi.log2_gain,
                pi.hdr_nits,
                pi.hdr_log2_lum,
                if pi.is_wide_gamut {
                    format!(
                        "{}: {:.0}%",
                        pi.gamut_primaries.short_label(),
                        pi.wide_gamut_excess * 100.0
                    )
                } else {
                    "sRGB".to_string()
                }
            ));
        }
        out
    }

    /// Handle global keyboard shortcuts when no text input is focused.
    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        use egui::Key;
        let (digit, fit, one_to_one, zoom_in, zoom_out, toggle_panel, esc, prev_file, next_file) =
            ctx.input(|i| {
                let no_mods = !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.command;
                let digit = if no_mods {
                    [
                        Key::Num1,
                        Key::Num2,
                        Key::Num3,
                        Key::Num4,
                        Key::Num5,
                        Key::Num6,
                        Key::Num7,
                        Key::Num8,
                        Key::Num9,
                    ]
                    .iter()
                    .position(|&k| i.key_pressed(k))
                } else {
                    None
                };
                (
                    digit,
                    no_mods && (i.key_pressed(Key::Num0) || i.key_pressed(Key::F)),
                    no_mods && i.key_pressed(Key::Equals),
                    no_mods && i.key_pressed(Key::Plus),
                    no_mods && i.key_pressed(Key::Minus),
                    no_mods && i.key_pressed(Key::Tab),
                    i.key_pressed(Key::Escape),
                    no_mods && i.key_pressed(Key::ArrowLeft),
                    no_mods && i.key_pressed(Key::ArrowRight),
                )
            });

        if let Some(idx) = digit {
            if let Some(&m) = ViewMode::ALL.get(idx) {
                self.mode = m;
            }
        }
        if fit {
            self.reset_view();
        }
        if one_to_one {
            self.zoom_fit = false;
            self.zoom_scale = 1.0;
            self.pan = Vec2::ZERO;
        }
        if zoom_in {
            self.zoom_fit = false;
            self.zoom_scale = (self.zoom_scale * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        if zoom_out {
            self.zoom_fit = false;
            self.zoom_scale = (self.zoom_scale / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
        }
        if toggle_panel {
            self.show_panel = !self.show_panel;
        }
        if esc {
            if self.pinned.is_some() {
                self.pinned = None;
            } else if self.show_shortcuts {
                self.show_shortcuts = false;
            } else if self.show_licenses {
                self.show_licenses = false;
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if prev_file {
                self.step_sibling(ctx, -1);
            } else if next_file {
                self.step_sibling(ctx, 1);
            }
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (prev_file, next_file);
    }

    /// Grouped view-mode ComboBox (shared between desktop and compact mobile toolbars).
    fn render_view_mode_combo(&mut self, ui: &mut egui::Ui, width: f32) {
        let lang = self.lang;
        let s = i18n::strings(lang);
        let cur_idx = ViewMode::ALL
            .iter()
            .position(|&m| m == self.mode)
            .unwrap_or(0)
            + 1;
        egui::ComboBox::from_id_salt("view_mode")
            .width(width)
            .selected_text(format!("{cur_idx} · {}", self.mode.label_i18n(lang)))
            .show_ui(ui, |ui| {
                let groups: [(&str, &[ViewMode]); 3] = [
                    (
                        s.group_base_views,
                        &[ViewMode::Sdr, ViewMode::HdrPreview, ViewMode::GainMapGray],
                    ),
                    (
                        s.group_hdr_overlays,
                        &[
                            ViewMode::OverlayPink,
                            ViewMode::OverlayColorScale,
                            ViewMode::OverlayColorScaleAll,
                            ViewMode::OverlayHdrHighlight,
                        ],
                    ),
                    (
                        s.group_gamut_overlays,
                        &[
                            ViewMode::OverlayWideGamutHighlight,
                            ViewMode::OverlayHdrAndGamut,
                        ],
                    ),
                ];
                let mut num = 1usize;
                for (gi, (heading, modes)) in groups.iter().enumerate() {
                    if gi > 0 {
                        ui.separator();
                    }
                    ui.label(egui::RichText::new(*heading).small().weak());
                    for &m in *modes {
                        ui.selectable_value(
                            &mut self.mode,
                            m,
                            format!("{num} · {}", m.label_i18n(lang)),
                        );
                        num += 1;
                    }
                }
            })
            .response
            .on_hover_text(s.ctrl_peek_tooltip);
    }

    /// Paint a calm centered loading card over `panel_rect` while reading, decoding, or rendering.
    fn paint_loading_overlay(&self, ctx: &egui::Context, panel_rect: Rect) {
        let Some(prog) = &self.progress else {
            return;
        };
        let (label, frac) = prog
            .lock()
            .map(|p| (p.label.clone(), p.frac))
            .unwrap_or_else(|_| (String::new(), 0.0));
        let card_w = (panel_rect.width() - 32.0).clamp(180.0, 290.0);
        let card_h = 68.0;
        let card = Rect::from_center_size(panel_rect.center(), Vec2::new(card_w, card_h));
        let layer = egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("viewport_loading_overlay"),
        );
        let p = ctx.layer_painter(layer).with_clip_rect(panel_rect);
        p.rect(
            card,
            egui::CornerRadius::same(8),
            Color32::from_rgba_unmultiplied(20, 20, 24, 232),
            egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 50)),
            egui::StrokeKind::Inside,
        );
        let text_pos = Pos2::new(card.center().x, card.top() + 18.0);
        p.text(
            text_pos,
            egui::Align2::CENTER_CENTER,
            label,
            egui::FontId::proportional(12.5),
            Color32::from_gray(235),
        );
        let bar_rect = Rect::from_min_max(
            Pos2::new(card.left() + 14.0, card.bottom() - 22.0),
            Pos2::new(card.right() - 14.0, card.bottom() - 12.0),
        );
        p.rect_filled(
            bar_rect,
            egui::CornerRadius::same(4),
            Color32::from_gray(46),
        );
        let fill_w = (bar_rect.width() * frac.clamp(0.05, 1.0)).max(6.0);
        let fill_rect =
            Rect::from_min_size(bar_rect.left_top(), Vec2::new(fill_w, bar_rect.height()));
        p.rect_filled(
            fill_rect,
            egui::CornerRadius::same(4),
            Color32::from_rgb(110, 175, 255),
        );
    }
}

impl eframe::App for HdrViewerApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx0 = ui.ctx().clone();
        let screen_rect = ctx0.content_rect();
        let is_compact = screen_rect.width() < COMPACT_WIDTH;
        if !self.panel_initialized {
            self.show_panel = !is_compact;
            self.panel_initialized = true;
        }
        // Reset per-frame touch peek flag before toolbar renders.
        self.touch_peek_original = false;

        // results from background jobs (2-stage decode -> analyze, view rendering)
        while let Ok(job) = self.job_rx.try_recv() {
            match job {
                JobResult::Decoded {
                    gen_id,
                    name,
                    result,
                } => {
                    if gen_id != self.image_gen {
                        continue; // stale load superseded by a newer one
                    }
                    self.load_pending = false;
                    match result {
                        Ok(img) => {
                            let (w, h) = img.base.dimensions();
                            self.status = StatusMsg::Loaded {
                                name: name.clone(),
                                w,
                                h,
                                has_gain_map: img.metadata.is_some(),
                            };
                            self.path = Some(PathBuf::from(name));
                            self.image = Some(img.clone());
                            self.analysis = None;
                            self.analyze_pending = true;
                            self.textures.clear();
                            self.last_rendered = None;
                            // Pre-upload raw SDR base texture only for sRGB images
                            // (non-sRGB primaries render color-managed via render_with_progress).
                            if img.base_primaries() == crate::colorspace::ColorPrimaries::Srgb {
                                let ci = egui::ColorImage::from_rgb(
                                    [w as usize, h as usize],
                                    img.base.as_raw(),
                                );
                                let sdr_tex = ui.ctx().load_texture(
                                    "view-Sdr-false",
                                    ci,
                                    TextureOptions::LINEAR,
                                );
                                self.textures.insert((ViewMode::Sdr, false), sdr_tex);
                            }
                            self.pending_render = None;
                            self.hover = None;
                            self.pinned = None;
                            self.reset_view();
                        }
                        Err(e) => {
                            self.progress = None;
                            self.analyze_pending = false;
                            self.status = StatusMsg::Error(e);
                        }
                    }
                }
                JobResult::Analyzed { gen_id, analysis } => {
                    if gen_id != self.image_gen {
                        continue;
                    }
                    self.analyze_pending = false;
                    self.analysis = Some(*analysis);
                    if !self.load_pending && self.pending_render.is_none() {
                        self.progress = None;
                    }
                }
                JobResult::Rendered { gen_id, mode, rgba } => {
                    if gen_id != self.image_gen {
                        continue; // stale render from a previous image
                    }
                    self.pending_render = None;
                    if !self.load_pending && !self.analyze_pending {
                        self.progress = None;
                    }
                    let (w, h) = rgba.dimensions();
                    let ci = egui::ColorImage::from_rgba_unmultiplied(
                        [w as usize, h as usize],
                        rgba.as_raw(),
                    );
                    let nearest = !self.zoom_fit && self.zoom_scale >= NEAREST_ZOOM_THRESHOLD;
                    let opts = if nearest {
                        TextureOptions::NEAREST
                    } else {
                        TextureOptions::LINEAR
                    };
                    let tex =
                        ui.ctx()
                            .load_texture(format!("view-{mode:?}-{nearest}"), ci.clone(), opts);
                    self.textures.insert((mode, nearest), tex);
                    self.last_rendered = Some((mode, ci));
                }
            }
        }

        // async file events from the web (file picker / drag & drop)
        while let Ok(ev) = self.web_file_rx.try_recv() {
            match ev {
                WebFileEvent::Reading(name) => {
                    let s = i18n::strings(self.lang);
                    self.progress = Some(Arc::new(Mutex::new(ProgressState {
                        label: format!("{} {name} …", s.progress_reading_prefix),
                        frac: 0.08,
                    })));
                    self.load_pending = true;
                    ctx0.request_repaint();
                }
                WebFileEvent::Ready(name, res) => match res {
                    Ok(bytes) => self.open_bytes(&ctx0, &name, bytes),
                    Err(e) => {
                        self.load_pending = false;
                        self.progress = None;
                        self.status = StatusMsg::Error(e);
                    }
                },
            }
        }

        // drag & drop
        let dropped = ui.ctx().input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let name = f
                .path()
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| f.path().to_string_lossy().into_owned());
            #[cfg(not(target_arch = "wasm32"))]
            if f.path().is_file() {
                self.open_path(&ctx0, f.path().to_path_buf());
            } else {
                match f.bytes() {
                    Ok(bytes) => self.open_bytes(&ctx0, &name, bytes),
                    Err(e) => self.status = StatusMsg::Error(e),
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let tx = self.web_file_tx.clone();
                let ctx2 = ctx0.clone();
                wasm_bindgen_futures::spawn_local(async move {
                    let _ = tx.send(WebFileEvent::Reading(name.clone()));
                    ctx2.request_repaint();
                    yield_frame().await;
                    let res = f.bytes_async().await;
                    let _ = tx.send(WebFileEvent::Ready(name, res));
                    ctx2.request_repaint();
                });
            }
        }

        self.handle_shortcuts(&ctx0);

        let lang = self.lang;
        let s = i18n::strings(lang);

        // Compute the active inspected pixel once (pinned takes precedence over hover).
        let active_coord = self.pinned.or(self.hover);
        let active_pi = self
            .image
            .as_ref()
            .and_then(|img| active_coord.and_then(|(x, y)| analyze::pixel_info(img, x, y)));

        // === TOP BAR (Desktop: 3-zone single row | Mobile/Compact: clean 2-row touch bar) ===
        egui::Panel::top("top").show(ui, |ui| {
            if is_compact {
                ui.spacing_mut().interact_size.y = 32.0;
                ui.spacing_mut().button_padding = Vec2::new(8.0, 5.0);
                // Row 1: Primary file actions + Info sheet toggle + Overflow menu (⋯)
                ui.horizontal(|ui| {
                    let ctx = ui.ctx().clone();
                    if ui.button(s.open_file).clicked() {
                        self.open_dialog(&ctx);
                    }
                    if ui.button(s.load_sample).clicked() {
                        self.open_bytes(
                            &ctx,
                            s.embedded_sample_name,
                            include_bytes!("../samples/embedded_sample.jpg").to_vec(),
                        );
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button("⋯", |ui| {
                            ui.set_min_width(190.0);
                            ui.horizontal(|ui| {
                                if ui.selectable_label(self.zoom_fit, s.zoom_fit).clicked() {
                                    self.reset_view();
                                }
                                if ui
                                    .selectable_label(
                                        !self.zoom_fit && (self.zoom_scale - 1.0).abs() < 1e-3,
                                        "1:1",
                                    )
                                    .clicked()
                                {
                                    self.zoom_fit = false;
                                    self.zoom_scale = 1.0;
                                    self.pan = Vec2::ZERO;
                                }
                                if ui.button("−").clicked() {
                                    self.zoom_fit = false;
                                    self.zoom_scale =
                                        (self.zoom_scale / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
                                }
                                if ui.button("+").clicked() {
                                    self.zoom_fit = false;
                                    self.zoom_scale =
                                        (self.zoom_scale * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
                                }
                            });
                            ui.separator();
                            ui.horizontal(|ui| {
                                for l in Lang::ALL {
                                    ui.selectable_value(&mut self.lang, l, l.code());
                                }
                            });
                            ui.separator();
                            if ui.button(s.licenses_button).clicked() {
                                self.show_licenses = !self.show_licenses;
                                ui.close();
                            }
                        })
                        .response
                        .on_hover_text(s.mobile_menu_tooltip);

                        if ui
                            .selectable_label(self.show_panel, s.mobile_info_button)
                            .clicked()
                        {
                            self.show_panel = !self.show_panel;
                        }
                    });
                });

                // Row 2: Full-width view-mode selector + Hold-to-Peek Orig button
                ui.horizontal(|ui| {
                    let avail = ui.available_width();
                    let combo_w = (avail - 64.0).max(120.0);
                    self.render_view_mode_combo(ui, combo_w);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let can_peek = self.image.is_some() && self.mode != ViewMode::Sdr;
                        let resp = ui
                            .add_enabled(can_peek, egui::Button::new(s.mobile_orig_peek))
                            .on_hover_text(s.mobile_orig_peek_tooltip);
                        self.touch_peek_original = can_peek && resp.is_pointer_button_down_on();
                    });
                });

                // Row 3 (only while loading / analyzing / rendering): full-width sleek progress bar
                if let Some(prog) = &self.progress {
                    let (label, frac) = prog
                        .lock()
                        .map(|p| (p.label.clone(), p.frac))
                        .unwrap_or_else(|_| (String::new(), 0.0));
                    ui.add(
                        egui::ProgressBar::new(frac)
                            .desired_width(ui.available_width())
                            .text(label),
                    );
                }
            } else {
                ui.horizontal(|ui| {
                    let ctx = ui.ctx().clone();
                    if ui.button(s.open_file).clicked() {
                        self.open_dialog(&ctx);
                    }
                    if ui.button(s.load_sample).clicked() {
                        self.open_bytes(
                            &ctx,
                            s.embedded_sample_name,
                            include_bytes!("../samples/embedded_sample.jpg").to_vec(),
                        );
                    }

                    // Desktop sibling navigation (‹ file (2/6) ›) when opened from a folder.
                    #[cfg(not(target_arch = "wasm32"))]
                    if self.siblings.len() > 1 {
                        if ui
                            .small_button("‹")
                            .on_hover_text(s.prev_file_tooltip)
                            .clicked()
                        {
                            self.step_sibling(&ctx, -1);
                        }
                        if let Some(idx) = self.sibling_idx {
                            ui.label(
                                egui::RichText::new(format!("{}/{}", idx + 1, self.siblings.len()))
                                    .monospace()
                                    .weak(),
                            );
                        }
                        if ui
                            .small_button("›")
                            .on_hover_text(s.next_file_tooltip)
                            .clicked()
                        {
                            self.step_sibling(&ctx, 1);
                        }
                    }

                    ui.separator();

                    // Grouped view-mode selector with 1..9 shortcut indices.
                    ui.label(s.view_label);
                    self.render_view_mode_combo(ui, 235.0);

                    // Compact direct Zoom controls: [Fit] [1:1] [-] 100% [+]
                    if ui.selectable_label(self.zoom_fit, s.zoom_fit).clicked() {
                        self.reset_view();
                    }
                    if ui
                        .selectable_label(
                            !self.zoom_fit && (self.zoom_scale - 1.0).abs() < 1e-3,
                            "1:1",
                        )
                        .clicked()
                    {
                        self.zoom_fit = false;
                        self.zoom_scale = 1.0;
                        self.pan = Vec2::ZERO;
                    }
                    if ui.small_button("−").clicked() {
                        self.zoom_fit = false;
                        self.zoom_scale = (self.zoom_scale / 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
                    }
                    let pct_text = if self.zoom_fit {
                        s.zoom_fit.to_string()
                    } else {
                        format!("{:.0}%", self.zoom_scale * 100.0)
                    };
                    ui.label(egui::RichText::new(pct_text).monospace());
                    if ui.small_button("+").clicked() {
                        self.zoom_fit = false;
                        self.zoom_scale = (self.zoom_scale * 1.25).clamp(MIN_ZOOM, MAX_ZOOM);
                    }

                    // Right-aligned utilities: Panel toggle, Licenses, Language, Shortcuts, Progress.
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let toggle_lbl = if self.show_panel { "⇥" } else { "⇤" };
                        if ui
                            .button(toggle_lbl)
                            .on_hover_text(s.toggle_panel_tooltip)
                            .clicked()
                        {
                            self.show_panel = !self.show_panel;
                        }
                        if ui.button(s.licenses_button).clicked() {
                            self.show_licenses = !self.show_licenses;
                        }
                        egui::ComboBox::from_id_salt("lang")
                            .width(46.0)
                            .selected_text(self.lang.code())
                            .show_ui(ui, |ui| {
                                for l in Lang::ALL {
                                    ui.selectable_value(
                                        &mut self.lang,
                                        l,
                                        format!("{} – {}", l.code(), l.native_name()),
                                    );
                                }
                            })
                            .response
                            .on_hover_text(s.lang_tooltip);
                        if ui
                            .selectable_label(self.show_shortcuts, "?")
                            .on_hover_text(s.shortcuts_tooltip)
                            .clicked()
                        {
                            self.show_shortcuts = !self.show_shortcuts;
                        }
                        if let Some(prog) = &self.progress {
                            let (label, frac) = prog
                                .lock()
                                .map(|p| (p.label.clone(), p.frac))
                                .unwrap_or_else(|_| (String::new(), 0.0));
                            ui.add(
                                egui::ProgressBar::new(frac)
                                    .desired_width(150.0)
                                    .text(label),
                            );
                        }
                    });
                });

                if self.show_shortcuts {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        for item in [
                            s.shortcuts_views,
                            s.shortcuts_ctrl_orig,
                            s.shortcuts_zoom_pan,
                            s.shortcuts_pin,
                            s.shortcuts_nav_panel,
                        ] {
                            ui.label(egui::RichText::new(item).small().monospace().weak());
                            ui.separator();
                        }
                    });
                }
            }
        });

        // === BOTTOM TECHNICAL STATUS BAR (always visible, monospace) ===
        egui::Panel::bottom("status").show(ui, |ui| {
            if is_compact {
                ui.horizontal(|ui| {
                    if let (Some(_), Some(pi)) = (self.pinned, &active_pi) {
                        let gamut_tag = if pi.is_wide_gamut {
                            format!(
                                "{}: {:.0}%",
                                pi.gamut_primaries.short_label(),
                                pi.wide_gamut_excess * 100.0
                            )
                        } else {
                            "sRGB".to_string()
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "● ({},{}) · {:.0} cd/m² ({:+.1} EV) · {gamut_tag}",
                                pi.x, pi.y, pi.hdr_nits, pi.hdr_log2_lum
                            ))
                            .small()
                            .monospace(),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("×").clicked() {
                                self.pinned = None;
                            }
                        });
                    } else if let Some(img) = &self.image {
                        let (w, h) = img.base.dimensions();
                        let summary = if let Some(a) = &self.analysis {
                            format!(
                                "{} · {w}×{h} · HDR {:.0}% · WG {:.0}%",
                                img.format,
                                a.hdr_pixel_percent(),
                                a.wide_gamut_pixel_percent()
                            )
                        } else if self.analyze_pending {
                            format!("{} · {w}×{h} · {}", img.format, s.progress_analyzing)
                        } else {
                            format!("{} · {w}×{h}", img.format)
                        };
                        if ui
                            .add(
                                egui::Label::new(egui::RichText::new(summary).small().monospace())
                                    .sense(Sense::click()),
                            )
                            .clicked()
                        {
                            self.show_panel = !self.show_panel;
                        }
                    } else {
                        ui.label(
                            egui::RichText::new(self.status.format(lang))
                                .small()
                                .monospace(),
                        );
                    }
                });
            } else {
                ui.horizontal(|ui| {
                    let left_text = match &self.image {
                        Some(img) => {
                            let name = self
                                .path
                                .as_ref()
                                .and_then(|p| p.file_name())
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_else(|| s.no_file_short.to_string());
                            let kb = img.file_bytes as f64 / 1024.0;
                            if let Some(pct) = img.gain_map_size_percent() {
                                format!("{name} · {kb:.1} KB (Gain Map +{pct:.1} %)")
                            } else {
                                format!("{name} · {kb:.1} KB")
                            }
                        }
                        None => self.status.format(lang),
                    };
                    ui.label(egui::RichText::new(left_text).small().monospace());

                    if let Some(pi) = &active_pi {
                        ui.separator();
                        let pin_mark = if self.pinned.is_some() { "● " } else { "" };
                        let gamut_tag = if pi.is_wide_gamut {
                            format!(
                                "{}: {:.0}%",
                                pi.gamut_primaries.short_label(),
                                pi.wide_gamut_excess * 100.0
                            )
                        } else {
                            "sRGB".to_string()
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "{pin_mark}XY ({}, {}) · HDR {:.0} cd/m² ({:+.2} EV) · {gamut_tag}",
                                pi.x, pi.y, pi.hdr_nits, pi.hdr_log2_lum
                            ))
                            .small()
                            .monospace(),
                        );
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let filter_name =
                            if !self.zoom_fit && self.zoom_scale >= NEAREST_ZOOM_THRESHOLD {
                                s.status_filter_nearest
                            } else {
                                s.status_filter_linear
                            };
                        ui.label(
                            egui::RichText::new(format!("{filter_name} · {}", s.status_ctrl_hint))
                                .small()
                                .monospace()
                                .weak(),
                        );
                    });
                });
            }
        });

        // === INSPECTOR PANEL (Desktop: right side panel | Mobile: resizable bottom sheet) ===
        if self.show_panel {
            let mut close_sheet = false;
            let show_inspector = |ui: &mut egui::Ui| {
                if is_compact {
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new(s.mobile_info_button).strong());
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button("✕").clicked() {
                                close_sheet = true;
                            }
                        });
                    });
                    ui.separator();
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(4.0);
                        if let Some(img) = &self.image {
                            let (w, h) = img.base.dimensions();
                            // Compact technical summary tags + Copy Report button.
                            ui.horizontal_wrapped(|ui| {
                                ui.label(egui::RichText::new(&img.format).monospace().strong());
                                ui.label(egui::RichText::new(format!("· {w}×{h}")).monospace());
                                if img.metadata.is_some() {
                                    let ch =
                                        if img.metadata.as_ref().is_some_and(|m| m.multichannel) {
                                            "3ch"
                                        } else {
                                            "1ch"
                                        };
                                    ui.colored_label(
                                        Color32::from_rgb(90, 220, 110),
                                        egui::RichText::new(format!("· Gain Map {ch}")).monospace(),
                                    );
                                } else {
                                    ui.colored_label(
                                        Color32::from_rgb(230, 100, 90),
                                        egui::RichText::new("· SDR").monospace(),
                                    );
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let now = ui.ctx().input(|i| i.time);
                                        let is_copied = self.copied_until.is_some_and(|t| now < t);
                                        let btn_lbl = if is_copied {
                                            s.copied_ok
                                        } else {
                                            s.copy_report
                                        };
                                        if let Some(a) = &self.analysis {
                                            if ui
                                                .small_button(btn_lbl)
                                                .on_hover_text(s.copy_report_tooltip)
                                                .clicked()
                                            {
                                                let report = Self::format_clipboard_report(
                                                    img,
                                                    a,
                                                    active_pi.as_ref(),
                                                );
                                                ui.ctx().copy_text(report);
                                                self.copied_until = Some(now + 1.5);
                                            }
                                        }
                                    },
                                );
                            });
                            if img.color_space.is_some() || img.alt_color_space.is_some() {
                                let base_name = img.base_primaries().display_name();
                                let hdr_name = img.hdr_primaries().display_name();
                                let cs_line = if hdr_name != base_name {
                                    format!("{base_name}  →  {hdr_name}")
                                } else {
                                    base_name.to_string()
                                };
                                ui.label(egui::RichText::new(cs_line).small().weak());
                            }
                            if let Some(m) = &img.metadata {
                                if img.gain_map.is_none() {
                                    ui.colored_label(
                                        Color32::from_rgb(230, 180, 60),
                                        s.gainmap_meta_only,
                                    );
                                }
                                if m.base_rendition_is_hdr {
                                    ui.colored_label(
                                        Color32::from_rgb(230, 180, 60),
                                        s.base_rendition_is_hdr_note,
                                    );
                                }
                            }

                            ui.add_space(2.0);
                            egui::CollapsingHeader::new(s.details_header)
                                .id_salt("sec_details")
                                .default_open(false)
                                .show(ui, |ui| {
                                    egui::Grid::new("meta")
                                        .num_columns(2)
                                        .spacing([12.0, 4.0])
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label(s.detail_format);
                                            ui.label(egui::RichText::new(&img.format).monospace());
                                            ui.end_row();
                                            if let Some(cs) = &img.color_space {
                                                ui.label(s.detail_color_space);
                                                ui.label(cs);
                                                ui.end_row();
                                            }
                                            if let Some(acs) = &img.alt_color_space {
                                                if img.color_space.as_deref() != Some(acs.as_str())
                                                {
                                                    ui.label(s.detail_hdr_color_space);
                                                    ui.label(acs);
                                                    ui.end_row();
                                                }
                                            }
                                            ui.label(s.detail_image_size);
                                            ui.label(
                                                egui::RichText::new(format!("{w} × {h} px"))
                                                    .monospace(),
                                            );
                                            ui.end_row();
                                            if let Some(m) = &img.metadata {
                                                ui.label(s.detail_gm_channels);
                                                ui.label(if m.multichannel {
                                                    s.gm_channels_3
                                                } else {
                                                    s.gm_channels_1
                                                });
                                                ui.end_row();
                                            }
                                            if let Some(g) = &img.gain_map {
                                                ui.label(s.detail_gm_native);
                                                let ratio = if g.native_width > 0 {
                                                    w as f32 / g.native_width as f32
                                                } else {
                                                    1.0
                                                };
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{} × {} px (1:{:.2})",
                                                        g.native_width, g.native_height, ratio
                                                    ))
                                                    .monospace(),
                                                );
                                                ui.end_row();
                                            }
                                            if let Some(n) = img.gain_map_bytes {
                                                ui.label(s.detail_gm_compressed);
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{n} {} ({:.1} KB)",
                                                        s.bytes_unit,
                                                        n as f64 / 1024.0
                                                    ))
                                                    .monospace(),
                                                );
                                                ui.end_row();
                                            }
                                            if let Some(p) = img.gain_map_size_percent() {
                                                ui.label(s.detail_file_larger);
                                                ui.label(
                                                    egui::RichText::new(format!("+{p:.1} %"))
                                                        .monospace(),
                                                );
                                                ui.end_row();
                                            }
                                            for (k, v) in &img.raw_meta {
                                                if k == "hdrgm:HDRCapacityMax"
                                                    || k == "hdrgm:HDRCapacityMin"
                                                {
                                                    continue;
                                                }
                                                ui.label(k);
                                                ui.label(egui::RichText::new(v).monospace());
                                                ui.end_row();
                                            }
                                            if let Some(m) = &img.metadata {
                                                let (cmin, cmax) = analyze::capacity_nits(m);
                                                ui.label("HDRCapacityMax");
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{:.3} log2 ≈ {:.0} cd/m²",
                                                        m.hdr_capacity_max, cmax
                                                    ))
                                                    .monospace(),
                                                );
                                                ui.end_row();
                                                ui.label("HDRCapacityMin");
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{:.3} log2 ≈ {:.0} cd/m²",
                                                        m.hdr_capacity_min, cmin
                                                    ))
                                                    .monospace(),
                                                );
                                                ui.end_row();
                                            }
                                        });
                                });

                            if let Some(a) = &self.analysis {
                                ui.add_space(4.0);
                                ui.separator();
                                egui::CollapsingHeader::new(
                                    egui::RichText::new(s.sec_analysis).heading(),
                                )
                                .id_salt("sec_analysis")
                                .default_open(true)
                                .show(ui, |ui| {
                                    egui::Grid::new("analysis_grid")
                                        .num_columns(2)
                                        .spacing([12.0, 4.0])
                                        .striped(true)
                                        .show(ui, |ui| {
                                            ui.label(s.hdr_pixels_label);
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{:.1} % ({} px)",
                                                    a.hdr_pixel_percent(),
                                                    a.hdr_pixel_count
                                                ))
                                                .monospace(),
                                            );
                                            ui.end_row();

                                            ui.label(s.wg_pixels_label);
                                            let wg_val = if a.hdr_and_wide_gamut_count > 0 {
                                                format!(
                                                    "{:.1} % ({} px, {} {} HDR)",
                                                    a.wide_gamut_pixel_percent(),
                                                    a.wide_gamut_pixel_count,
                                                    s.of_which_hdr,
                                                    a.hdr_and_wide_gamut_count
                                                )
                                            } else {
                                                format!(
                                                    "{:.1} % ({} px)",
                                                    a.wide_gamut_pixel_percent(),
                                                    a.wide_gamut_pixel_count
                                                )
                                            };
                                            ui.label(egui::RichText::new(wg_val).monospace());
                                            ui.end_row();

                                            ui.label(s.analysis_peak);
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{:.0} cd/m² ({:+.2} EV)",
                                                    a.max_nits(),
                                                    a.max_hdr_log2_lum
                                                ))
                                                .monospace(),
                                            );
                                            ui.end_row();

                                            ui.label(s.analysis_percentiles);
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{:.0} / {:.0} cd/m²",
                                                    a.p999_nits(),
                                                    a.p99_nits()
                                                ))
                                                .monospace(),
                                            );
                                            ui.end_row();

                                            if let Some(m) = &img.metadata {
                                                if m.hdr_capacity_max > 0.01 {
                                                    let used = (a.max_hdr_log2_lum.max(0.0)
                                                        / m.hdr_capacity_max
                                                        * 100.0)
                                                        .clamp(0.0, 999.0);
                                                    ui.label(s.headroom_usage_label);
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{:.0} % ({:+.2} / {:+.2} EV)",
                                                            used,
                                                            a.max_hdr_log2_lum.max(0.0),
                                                            m.hdr_capacity_max
                                                        ))
                                                        .monospace(),
                                                    );
                                                    ui.end_row();
                                                }
                                            }

                                            let mean_g = a.mean_log2_gain() as f32;
                                            ui.label(s.analysis_gain_stats);
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "{:+.2} / {:+.2} / {:+.2} EV",
                                                    a.min_log2_gain, mean_g, a.max_log2_gain
                                                ))
                                                .monospace(),
                                            );
                                            ui.end_row();

                                            if img.gain_map.is_some() {
                                                ui.label(s.gm_range_label);
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{}..{} ({}) · {SDR_WHITE_NITS:.0} cd/m²",
                                                        a.gain_sample_min,
                                                        a.gain_sample_max,
                                                        s.of_255
                                                    ))
                                                    .monospace(),
                                                );
                                                ui.end_row();
                                            } else {
                                                ui.label(s.ref_sdr_white_label);
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "{SDR_WHITE_NITS:.0} cd/m²"
                                                    ))
                                                    .monospace(),
                                                );
                                                ui.end_row();
                                            }
                                        });
                                });

                                ui.add_space(4.0);
                                ui.separator();
                                egui::CollapsingHeader::new(
                                    egui::RichText::new(s.sec_histograms).heading(),
                                )
                                .id_salt("sec_histograms")
                                .default_open(true)
                                .show(ui, |ui| {
                                    hist_widget::histogram(
                                        ui,
                                        s.hist_sdr_title,
                                        &a.sdr_hist,
                                        0.0,
                                        255.0,
                                        s.hist_sdr_min,
                                        s.hist_sdr_max,
                                        Color32::from_rgb(120, 170, 255),
                                        None,
                                        active_pi.as_ref().map(|p| p.sdr_luma8 as f32),
                                        HistKind::SdrLuma,
                                        lang,
                                    );
                                    ui.add_space(4.0);
                                    hist_widget::histogram(
                                        ui,
                                        s.hist_hdr_title,
                                        &a.hdr_hist,
                                        a.hdr_axis_min,
                                        a.hdr_axis_max,
                                        s.hist_black,
                                        &format!("{:+.2} log2", a.hdr_axis_max),
                                        Color32::from_rgb(255, 170, 60),
                                        Some(0.0),
                                        active_pi.as_ref().map(|p| p.hdr_log2_lum),
                                        HistKind::HdrLog2,
                                        lang,
                                    );
                                    if img.gain_map.is_some() {
                                        let (gmin, gmax) = img
                                            .metadata
                                            .as_ref()
                                            .map(|m| m.gain_range_all())
                                            .unwrap_or((0.0, 0.0));
                                        ui.add_space(4.0);
                                        hist_widget::histogram(
                                            ui,
                                            s.hist_gm_title,
                                            &a.gain_hist,
                                            0.0,
                                            255.0,
                                            &format!("0 ({gmin:+.2} EV)"),
                                            &format!("255 ({gmax:+.2} EV)"),
                                            Color32::from_rgb(120, 220, 150),
                                            None,
                                            active_pi
                                                .as_ref()
                                                .and_then(|p| p.gain_sample.map(|gs| gs as f32)),
                                            HistKind::GainSample { gmin, gmax },
                                            lang,
                                        );
                                    }
                                });

                                ui.add_space(4.0);
                                ui.separator();
                                egui::CollapsingHeader::new(
                                    egui::RichText::new(s.sec_cie).heading(),
                                )
                                .id_salt("sec_cie")
                                .default_open(true)
                                .show(ui, |ui| {
                                    hist_widget::cie_chromaticity_diagram(
                                        ui,
                                        &a.cie_grid,
                                        a.gamut_primaries,
                                        active_pi.as_ref().and_then(|p| p.base_cie_xy),
                                        active_pi.as_ref().and_then(|p| p.hdr_cie_xy),
                                        lang,
                                    );
                                });
                            } else if self.analyze_pending {
                                ui.add_space(6.0);
                                ui.separator();
                                ui.horizontal(|ui| {
                                    ui.add(egui::Spinner::new().size(14.0));
                                    ui.label(egui::RichText::new(s.progress_analyzing).weak());
                                });
                            }

                            // Fixed-height Monospace Pixel Inspector (never jumps on mouse-leave).
                            ui.add_space(4.0);
                            ui.separator();
                            egui::CollapsingHeader::new(egui::RichText::new(s.sec_hover).heading())
                                .id_salt("sec_hover")
                                .default_open(true)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if self.pinned.is_some() {
                                            ui.colored_label(
                                                Color32::from_rgb(255, 220, 80),
                                                egui::RichText::new(s.pinned_badge)
                                                    .small()
                                                    .monospace()
                                                    .strong(),
                                            );
                                            if ui.small_button(s.unpin_button).clicked() {
                                                self.pinned = None;
                                            }
                                        } else {
                                            ui.label(
                                                egui::RichText::new(s.pin_hint).small().weak(),
                                            );
                                        }
                                    });
                                    egui::Grid::new("hover")
                                        .num_columns(2)
                                        .spacing([12.0, 4.0])
                                        .striped(true)
                                        .show(ui, |ui| {
                                            let dash =
                                                || egui::RichText::new("—").monospace().weak();
                                            ui.label(s.hover_coord);
                                            match &active_pi {
                                                Some(pi) => ui.label(
                                                    egui::RichText::new(format!(
                                                        "({}, {})",
                                                        pi.x, pi.y
                                                    ))
                                                    .monospace(),
                                                ),
                                                None => ui.label(dash()),
                                            };
                                            ui.end_row();

                                            ui.label("SDR");
                                            match &active_pi {
                                                Some(pi) => ui.label(
                                                    egui::RichText::new(format!(
                                                        "RGB({}, {}, {}) · Y {} · {:.0} cd/m²",
                                                        pi.sdr_rgb[0],
                                                        pi.sdr_rgb[1],
                                                        pi.sdr_rgb[2],
                                                        pi.sdr_luma8,
                                                        pi.sdr_nits
                                                    ))
                                                    .monospace(),
                                                ),
                                                None => ui.label(dash()),
                                            };
                                            ui.end_row();

                                            if img.gain_map.is_some() {
                                                ui.label(s.hover_gm_sample);
                                                match &active_pi {
                                                    Some(pi) => {
                                                        if let Some([sr, sg, sb]) =
                                                            pi.gain_sample_rgb
                                                        {
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "RGB({sr}, {sg}, {sb}) / 255"
                                                                ))
                                                                .monospace(),
                                                            );
                                                        } else if let Some(gs) = pi.gain_sample {
                                                            ui.label(
                                                                egui::RichText::new(format!(
                                                                    "{gs} / 255"
                                                                ))
                                                                .monospace(),
                                                            );
                                                        } else {
                                                            ui.label(dash());
                                                        }
                                                    }
                                                    None => {
                                                        ui.label(dash());
                                                    }
                                                }
                                                ui.end_row();
                                            }

                                            let is_3ch = img
                                                .metadata
                                                .as_ref()
                                                .is_some_and(|m| m.multichannel);
                                            ui.label(if is_3ch {
                                                s.hover_gain_rgb
                                            } else {
                                                s.hover_gain_mono
                                            });
                                            match &active_pi {
                                                Some(pi) => {
                                                    if let Some([gr, gg, gb]) = pi.log2_gain_rgb {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{gr:+.2} / {gg:+.2} / {gb:+.2} EV"
                                                            ))
                                                            .monospace(),
                                                        );
                                                    } else {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{:+.3} EV (×{:.2})",
                                                                pi.log2_gain,
                                                                2f32.powf(pi.log2_gain)
                                                            ))
                                                            .monospace(),
                                                        );
                                                    }
                                                }
                                                None => {
                                                    ui.label(dash());
                                                }
                                            }
                                            ui.end_row();

                                            ui.label(s.hover_hdr_lum);
                                            match &active_pi {
                                                Some(pi) => {
                                                    ui.horizontal(|ui| {
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{:+.3} EV ≈ {:.0} cd/m²",
                                                                pi.hdr_log2_lum, pi.hdr_nits
                                                            ))
                                                            .monospace(),
                                                        );
                                                        if pi.is_over_sdr {
                                                            ui.colored_label(
                                                                Color32::from_rgb(255, 170, 60),
                                                                egui::RichText::new("HDR")
                                                                    .monospace()
                                                                    .strong(),
                                                            );
                                                        }
                                                    });
                                                }
                                                None => {
                                                    ui.label(dash());
                                                }
                                            }
                                            ui.end_row();

                                            ui.label(s.hover_delta_lum);
                                            match &active_pi {
                                                Some(pi) => {
                                                    let delta = pi.hdr_log2_lum - pi.sdr_log2_lum;
                                                    ui.label(
                                                        egui::RichText::new(format!(
                                                            "{:+.3} EV (×{:.2})",
                                                            delta,
                                                            2f32.powf(delta)
                                                        ))
                                                        .monospace(),
                                                    );
                                                }
                                                None => {
                                                    ui.label(dash());
                                                }
                                            }
                                            ui.end_row();

                                            ui.label(s.hover_wide_gamut);
                                            match &active_pi {
                                                Some(pi) if pi.is_wide_gamut => {
                                                    ui.horizontal(|ui| {
                                                        ui.colored_label(
                                                            Color32::from_rgb(0, 215, 225),
                                                            egui::RichText::new(format!(
                                                                "{}:",
                                                                pi.gamut_primaries.short_label(),
                                                            ))
                                                            .monospace()
                                                            .strong(),
                                                        );
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "{:.0} %",
                                                                pi.wide_gamut_excess * 100.0,
                                                            ))
                                                            .monospace(),
                                                        );
                                                    });
                                                }
                                                Some(_) => {
                                                    ui.label(
                                                        egui::RichText::new(s.hover_in_srgb)
                                                            .monospace(),
                                                    );
                                                }
                                                None => {
                                                    ui.label(dash());
                                                }
                                            }
                                            ui.end_row();
                                        });
                                });

                            if let Some(raw) = &img.iso21496_raw {
                                ui.add_space(4.0);
                                ui.separator();
                                egui::CollapsingHeader::new(format!(
                                    "{}, {} {})",
                                    s.iso_raw_prefix,
                                    raw.len(),
                                    s.bytes_unit
                                ))
                                .id_salt("sec_iso_raw")
                                .default_open(false)
                                .show(ui, |ui| {
                                    let hex: String = raw
                                        .iter()
                                        .take(64)
                                        .map(|b| format!("{b:02x}"))
                                        .collect::<Vec<_>>()
                                        .join(" ");
                                    ui.label(
                                        egui::RichText::new(if raw.len() > 64 {
                                            format!("{hex} …")
                                        } else {
                                            hex
                                        })
                                        .monospace()
                                        .small(),
                                    );
                                });
                            }
                        } else {
                            ui.label(s.empty_panel_title);
                            ui.label(s.empty_panel_hint);
                        }
                    });
            };
            if is_compact {
                let sheet_max = (screen_rect.height() * 0.78).max(200.0);
                let sheet_def = (screen_rect.height() * 0.46).clamp(180.0, sheet_max);
                egui::Panel::bottom("info_sheet")
                    .default_size(sheet_def)
                    .size_range(180.0..=sheet_max)
                    .show(ui, show_inspector);
            } else {
                egui::Panel::right("info")
                    .default_size(400.0)
                    .size_range(340.0..=560.0)
                    .show(ui, show_inspector);
            }
            if close_sheet {
                self.show_panel = false;
            }
        }

        // === CENTRAL IMAGE VIEWPORT (wheel & pinch zoom, pan, double-tap, click/tap-to-pin) ===
        egui::CentralPanel::default().show(ui, |ui| {
            let panel_rect = ui.max_rect();
            let dims = self.image.as_ref().map(|i| i.base.dimensions());
            if let Some((w, h)) = dims {
                let ctx = ui.ctx().clone();
                let eff_scale = self.effective_zoom(panel_rect.size(), w, h);
                let want_nearest = eff_scale >= NEAREST_ZOOM_THRESHOLD;

                // Hold Ctrl (desktop) or the Orig button (mobile) to peek at the original image.
                let peek_original = self.mode != ViewMode::Sdr
                    && (self.touch_peek_original
                        || (!ctx.egui_wants_keyboard_input() && ctx.input(|i| i.modifiers.ctrl)));
                let display_mode = if peek_original {
                    ViewMode::Sdr
                } else {
                    self.mode
                };

                if let Some(tex) = self.ensure_texture(&ctx, display_mode, want_nearest) {
                    let resp = ui.allocate_rect(panel_rect, Sense::click_and_drag());

                    // Multi-touch pinch-to-zoom & two-finger pan (takes priority over single drag).
                    let multi = ctx.input(|i| i.multi_touch());
                    if let Some(mt) = multi {
                        if mt.num_touches >= 2 && panel_rect.contains(mt.center_pos) {
                            let new_scale = (eff_scale * mt.zoom_delta).clamp(MIN_ZOOM, MAX_ZOOM);
                            let center = panel_rect.center();
                            let img_rel = (mt.center_pos - (center + self.pan)) / eff_scale;
                            self.pan = (mt.center_pos - center) - img_rel * new_scale
                                + mt.translation_delta;
                            self.zoom_fit = false;
                            self.zoom_scale = new_scale;
                        }
                    } else {
                        // Cursor-centered mouse-wheel zoom.
                        if resp.hovered() {
                            let scroll_y = ctx.input(|i| i.smooth_scroll_delta.y);
                            if scroll_y.abs() > 0.1 {
                                let factor = (1.0022f32).powf(scroll_y);
                                let new_scale = (eff_scale * factor).clamp(MIN_ZOOM, MAX_ZOOM);
                                if let Some(pointer) = resp.hover_pos() {
                                    let center = panel_rect.center();
                                    let img_rel = (pointer - (center + self.pan)) / eff_scale;
                                    self.pan = (pointer - center) - img_rel * new_scale;
                                }
                                self.zoom_fit = false;
                                self.zoom_scale = new_scale;
                            }
                        }

                        // Single-finger / mouse drag-panning.
                        if resp.dragged_by(egui::PointerButton::Primary)
                            || resp.dragged_by(egui::PointerButton::Middle)
                        {
                            if self.zoom_fit {
                                self.zoom_scale = eff_scale;
                                self.zoom_fit = false;
                            }
                            self.pan += resp.drag_delta();
                        }

                        // Double-click / double-tap toggles Fit <-> 200 % centered at pointer.
                        if resp.double_clicked_by(egui::PointerButton::Primary) {
                            if self.zoom_fit || eff_scale < 1.8 {
                                let new_scale = 2.0f32;
                                if let Some(pointer) = resp.interact_pointer_pos() {
                                    let center = panel_rect.center();
                                    let img_rel = (pointer - (center + self.pan)) / eff_scale;
                                    self.pan = (pointer - center) - img_rel * new_scale;
                                }
                                self.zoom_fit = false;
                                self.zoom_scale = new_scale;
                            } else {
                                self.reset_view();
                            }
                        }
                    }

                    let scale = self.effective_zoom(panel_rect.size(), w, h);
                    let img_size = Vec2::new(w as f32 * scale, h as f32 * scale);
                    let img_rect = Rect::from_center_size(panel_rect.center() + self.pan, img_size);

                    // Paint image clipped cleanly to the viewport.
                    let painter = ui.painter_at(panel_rect);
                    painter.image(
                        tex.id(),
                        img_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );

                    // Map pointer to pixel coordinate.
                    let map_pos = |pos: Pos2| -> Option<(u32, u32)> {
                        let fx = (pos.x - img_rect.left()) / img_rect.width().max(1.0) * w as f32;
                        let fy = (pos.y - img_rect.top()) / img_rect.height().max(1.0) * h as f32;
                        if fx >= 0.0 && fy >= 0.0 && (fx as u32) < w && (fy as u32) < h {
                            Some((fx as u32, fy as u32))
                        } else {
                            None
                        }
                    };
                    self.hover = resp.hover_pos().and_then(map_pos);

                    // Clean click pins/moves the measurement crosshair; right-click unpins.
                    if resp.clicked_by(egui::PointerButton::Primary) {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            self.pinned = map_pos(pos);
                        }
                    } else if resp.clicked_by(egui::PointerButton::Secondary) {
                        self.pinned = None;
                    }

                    // Draw subtle crosshair at the pinned pixel.
                    if let Some((px, py)) = self.pinned {
                        let cx = img_rect.left() + (px as f32 + 0.5) / w as f32 * img_rect.width();
                        let cy = img_rect.top() + (py as f32 + 0.5) / h as f32 * img_rect.height();
                        let cp = Pos2::new(cx, cy);
                        let dark =
                            egui::Stroke::new(2.4, Color32::from_rgba_unmultiplied(0, 0, 0, 180));
                        let light = egui::Stroke::new(1.2, Color32::from_rgb(255, 235, 90));
                        for stroke in [dark, light] {
                            painter.circle_stroke(cp, 6.5, stroke);
                            painter.line_segment(
                                [Pos2::new(cx - 12.0, cy), Pos2::new(cx - 4.0, cy)],
                                stroke,
                            );
                            painter.line_segment(
                                [Pos2::new(cx + 4.0, cy), Pos2::new(cx + 12.0, cy)],
                                stroke,
                            );
                            painter.line_segment(
                                [Pos2::new(cx, cy - 12.0), Pos2::new(cx, cy - 4.0)],
                                stroke,
                            );
                            painter.line_segment(
                                [Pos2::new(cx, cy + 4.0), Pos2::new(cx, cy + 12.0)],
                                stroke,
                            );
                        }
                    }
                } else if self.pending_render.is_some() {
                    ui.centered_and_justified(|ui| {
                        ui.add(egui::Spinner::new().size(40.0));
                    });
                }

                // Subtle badge while holding Ctrl to peek at the original image.
                if peek_original {
                    let layer = egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("ctrl_original_badge"),
                    );
                    let p = ctx.layer_painter(layer).with_clip_rect(panel_rect);
                    let galley = p.layout_no_wrap(
                        s.ctrl_peek_badge.to_string(),
                        egui::FontId::proportional(11.5),
                        Color32::from_gray(235),
                    );
                    let pill = egui::Rect::from_min_size(
                        panel_rect.left_top() + Vec2::new(14.0, 14.0),
                        galley.size() + Vec2::new(20.0, 10.0),
                    );
                    p.rect(
                        pill,
                        egui::CornerRadius::same(6),
                        Color32::from_rgba_unmultiplied(20, 20, 24, 215),
                        egui::Stroke::new(1.0, Color32::from_rgba_unmultiplied(255, 255, 255, 55)),
                        egui::StrokeKind::Inside,
                    );
                    p.galley(
                        pill.center() - galley.size() * 0.5,
                        galley,
                        Color32::from_gray(235),
                    );
                }

                // Floating color-scale / 3-class legend in the bottom-right corner
                // (hidden on compact screens while the bottom sheet is open so the image stays clear).
                let show_legend = !(is_compact && self.show_panel);
                if show_legend
                    && matches!(
                        display_mode,
                        ViewMode::OverlayColorScale | ViewMode::OverlayColorScaleAll
                    )
                {
                    if let Some(img) = &self.image {
                        let (title, min_l, max_l, diverging) = match display_mode {
                            ViewMode::OverlayColorScale => {
                                let amax = self
                                    .analysis
                                    .as_ref()
                                    .map(|a| a.hdr_axis_max)
                                    .unwrap_or(1.0);
                                (
                                    s.legend_cs_over_sdr_title,
                                    s.legend_cs_over_sdr_min.to_string(),
                                    format!(
                                        "{:+.2} log2 ({:.0} cd/m²)",
                                        amax,
                                        crate::gainmap::nits(amax)
                                    ),
                                    false,
                                )
                            }
                            _ => {
                                let m = img.metadata.clone().unwrap_or_default();
                                let (gmin, gmax) = m.gain_range_all();
                                let is_div = gmin < -0.015 && gmax > 0.015;
                                let left = if gmin < -1e-4 {
                                    format!(
                                        "{:+.2} EV (×{:.2}, {})",
                                        gmin,
                                        2f32.powf(gmin),
                                        s.legend_darker
                                    )
                                } else if gmin.abs() <= 1e-4 {
                                    format!("0.00 EV ({})", s.legend_unchanged)
                                } else {
                                    format!("{:+.2} EV (×{:.2}, min)", gmin, 2f32.powf(gmin))
                                };
                                let right = format!(
                                    "{:+.2} EV (×{:.2}, {})",
                                    gmax,
                                    2f32.powf(gmax),
                                    s.legend_brighter
                                );
                                (s.legend_cs_all_title, left, right, is_div)
                            }
                        };
                        hist_widget::color_scale_overlay(
                            &ctx, panel_rect, title, &min_l, &max_l, diverging,
                        );
                    }
                } else if show_legend && display_mode == ViewMode::OverlayHdrAndGamut {
                    if let Some(img) = &self.image {
                        hist_widget::hdr_gamut_legend_overlay(
                            &ctx,
                            panel_rect,
                            img.hdr_primaries(),
                            lang,
                        );
                    }
                }

                // Centered loading overlay while reading/decoding a replacement image or rendering.
                if self.load_pending || self.pending_render.is_some() {
                    self.paint_loading_overlay(&ctx, panel_rect);
                }
            } else if self.load_pending {
                self.paint_loading_overlay(&ctx0, panel_rect);
            } else {
                // Touch-friendly centered empty state with direct Open / Load Sample buttons.
                ui.vertical_centered(|ui| {
                    let top_pad = (panel_rect.height() * 0.34).max(24.0);
                    ui.add_space(top_pad);
                    ui.label(
                        egui::RichText::new(if is_compact {
                            s.empty_open_hint_touch
                        } else {
                            s.empty_viewport_hint
                        })
                        .weak(),
                    );
                    ui.add_space(12.0);
                    ui.spacing_mut().interact_size.y = 34.0;
                    ui.spacing_mut().button_padding = Vec2::new(14.0, 7.0);
                    ui.horizontal(|ui| {
                        let btn_w = 240.0f32.min(ui.available_width());
                        let pad = ((ui.available_width() - btn_w) * 0.5).max(0.0);
                        ui.add_space(pad);
                        let ctx = ui.ctx().clone();
                        if ui.button(s.open_file).clicked() {
                            self.open_dialog(&ctx);
                        }
                        if ui.button(s.load_sample).clicked() {
                            self.open_bytes(
                                &ctx,
                                s.embedded_sample_name,
                                include_bytes!("../samples/embedded_sample.jpg").to_vec(),
                            );
                        }
                    });
                });
            }
        });

        // License window (clamped to screen bounds for mobile viewports)
        if self.show_licenses {
            static LICENSE_LINES: std::sync::OnceLock<Vec<&'static str>> =
                std::sync::OnceLock::new();
            let all_lines =
                LICENSE_LINES.get_or_init(|| include_str!("../licenses.txt").lines().collect());

            let max_w = (screen_rect.width() - 16.0).max(260.0);
            let max_h = (screen_rect.height() - 24.0).max(220.0);
            egui::Window::new(s.licenses_window_title)
                .id(egui::Id::unique("licenses_window"))
                .open(&mut self.show_licenses)
                .default_size([720.0f32.min(max_w), 520.0f32.min(max_h)])
                .max_size([max_w, max_h])
                .show(ui.ctx(), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(s.filter_label);
                        ui.text_edit_singleline(&mut self.license_filter);
                        if !self.license_filter.is_empty() && ui.button("×").clicked() {
                            self.license_filter.clear();
                        }
                    });
                    ui.separator();

                    let needle = self.license_filter.trim().to_ascii_lowercase();
                    let filtered: Vec<&'static str>;
                    let lines: &[&'static str] = if needle.is_empty() {
                        all_lines.as_slice()
                    } else {
                        filtered = all_lines
                            .iter()
                            .copied()
                            .filter(|l| l.to_ascii_lowercase().contains(&needle))
                            .collect();
                        filtered.as_slice()
                    };

                    let row_h = ui.text_style_height(&egui::TextStyle::Monospace) + 2.0;
                    egui::ScrollArea::both()
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, lines.len(), |ui, range| {
                            for line in &lines[range] {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(*line).monospace().size(11.5),
                                    )
                                    .wrap_mode(egui::TextWrapMode::Extend),
                                );
                            }
                        });
                });
        }
    }
}
