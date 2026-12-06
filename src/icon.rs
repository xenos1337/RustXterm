//! Procedurally drawn application icon (a terminal prompt `>_`).
//!
//! The pixel renderer lives in `icon_render.rs` so `build.rs` can reuse it to
//! embed the same icon into the Windows executable.

#[path = "icon_render.rs"]
mod icon_render;

pub fn app_icon() -> egui::IconData {
    let size = 64;
    egui::IconData {
        rgba: icon_render::render(size),
        width: size,
        height: size,
    }
}
