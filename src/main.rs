//! Native desktop entry point (eframe/egui). The wasm web entry lives in lib.rs.

#[cfg(not(target_arch = "wasm32"))]
fn main() -> eframe::Result<()> {
    use eframe::egui;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native(
        "Ultra-HDR Viewer",
        options,
        Box::new(|_cc| Ok(Box::new(hdrmapviewer::app::HdrViewerApp::new()))),
    )
}

#[cfg(target_arch = "wasm32")]
fn main() {}
