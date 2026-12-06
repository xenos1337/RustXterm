//! Embeds the application icon, manifest and version info into the Windows
//! executable. The icon is rendered by the same code as the window icon.

#[path = "src/icon_render.rs"]
mod icon_render;

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

const ICON_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=src/icon_render.rs");
    println!("cargo:rerun-if-changed=assets/rustxterm.manifest");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    // A missing resource compiler should not break the build; the app still
    // runs without an embedded icon/manifest (winit sets DPI awareness itself).
    if let Err(err) = embed_windows_resources() {
        println!(
            "cargo:warning=failed to embed Windows resources (icon, manifest, version info): {err}"
        );
    }
}

fn embed_windows_resources() -> io::Result<()> {
    let out_dir =
        PathBuf::from(env::var_os("OUT_DIR").ok_or_else(|| io::Error::other("OUT_DIR not set"))?);
    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR")
            .ok_or_else(|| io::Error::other("CARGO_MANIFEST_DIR not set"))?,
    );

    let icon = out_dir.join("rustxterm.ico");
    write_ico(&icon)?;
    let manifest = manifest_dir.join("assets").join("rustxterm.manifest");

    let mut res = winresource::WindowsResource::new();
    res.set_language(0x0409) // English (US)
        .set_icon(path_str(&icon)?)
        .set_manifest_file(path_str(&manifest)?)
        .set("ProductName", "RustXterm")
        .set("FileDescription", "RustXterm terminal")
        .set("InternalName", "rustxterm")
        .set("OriginalFilename", "rustxterm.exe");
    res.compile()
}

/// Writes a multi-resolution `.ico`: 32-bit BMP entries for the small sizes
/// (best compatibility) and a PNG entry for 256 px (keeps the file small).
fn write_ico(path: &Path) -> io::Result<()> {
    let mut dir = ico::IconDir::new(ico::ResourceType::Icon);
    for size in ICON_SIZES {
        let image = ico::IconImage::from_rgba_data(size, size, icon_render::render(size));
        let entry = if size >= 256 {
            ico::IconDirEntry::encode_as_png(&image)?
        } else {
            ico::IconDirEntry::encode_as_bmp(&image)?
        };
        dir.add_entry(entry);
    }
    let mut bytes = Vec::new();
    dir.write(&mut bytes)?;
    fs::write(path, bytes)
}

fn path_str(path: &Path) -> io::Result<&str> {
    path.to_str()
        .ok_or_else(|| io::Error::other(format!("non-UTF-8 path: {}", path.display())))
}
