//! Web entry point (wasm32): starts the egui app on the HTML canvas `#canvas`.

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

#[wasm_bindgen(start)]
pub async fn start() -> Result<(), JsValue> {
    console_error_panic_hook::set_once();
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("no window"))?;
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("no document"))?;
    let canvas = document
        .get_element_by_id("canvas")
        .ok_or_else(|| JsValue::from_str("no #canvas element"))?
        .dyn_into::<web_sys::HtmlCanvasElement>()
        .map_err(|_| JsValue::from_str("#canvas is not a canvas"))?;

    let result = eframe::WebRunner::new()
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(|_cc| Ok(Box::new(hdrmapviewer::app::HdrViewerApp::new()))),
        )
        .await;

    match result {
        Ok(()) => {
            if let Some(loading) = document.get_element_by_id("loading") {
                loading.remove();
            }
            Ok(())
        }
        Err(e) => {
            if let Some(el) = document.get_element_by_id("loading-text") {
                el.set_text_content(Some(&format!("Startup error: {e:?}")));
            }
            Err(e)
        }
    }
}
