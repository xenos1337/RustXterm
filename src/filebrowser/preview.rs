//! Read-only image preview. The gallery follows the visible list at the time
//! it opens. Only the current image is fetched, with no local edit copy.

use std::io::{self, Cursor};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::task::{Context, Poll};

use egui::{Align, Align2, ColorImage, FontId, Key, Layout, Modifiers, Rect, RichText, Sense, TextureHandle, Ui, vec2};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, Limits};
use tokio::io::AsyncWrite;
use tokio::sync::{Semaphore, oneshot};

use crate::dialogs::{modal, widgets};
use crate::fs::{self, Entry, Progress, RemoteFs};
use crate::util::{format_size, runtime};
use crate::theme;

const MAX_BYTES: usize = 32 * 1024 * 1024;
const MAX_PIXELS: u64 = 32_000_000;
const MAX_DECODE_BYTES: u64 = 128 * 1024 * 1024;
const TOO_LARGE: &str = "Preview unavailable for files over 32 MiB.";
const INVALID: &str = "Could not decode this image.";

pub(super) fn is_image(entry: &Entry) -> bool {
    !entry.is_dir && image_name(&entry.name)
}

fn image_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else { return false };
    matches!(
        ImageFormat::from_extension(ext),
        Some(ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP | ImageFormat::Gif | ImageFormat::Bmp | ImageFormat::Ico)
    )
}

/// Listings may report an unknown or outdated size. Enforce the limit on
/// incoming bytes too, before extending the buffer.
#[derive(Default)]
struct Buffer(Vec<u8>);

impl AsyncWrite for Buffer {
    fn poll_write(mut self: Pin<&mut Self>, _: &mut Context<'_>, bytes: &[u8]) -> Poll<io::Result<usize>> {
        if bytes.len() > MAX_BYTES - self.0.len() {
            return Poll::Ready(Err(io::Error::other(TOO_LARGE)));
        }
        self.0.extend_from_slice(bytes);
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct Decoded {
    pixels: ColorImage,
    dimensions: (u32, u32),
}

fn decode(bytes: Vec<u8>, side: u32) -> anyhow::Result<Decoded> {
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(MAX_DECODE_BYTES);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let (w, h) = decoder.dimensions();
    anyhow::ensure!(w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PIXELS, "Invalid image dimensions");
    anyhow::ensure!(decoder.total_bytes() <= MAX_DECODE_BYTES, "Image too large to decode");
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let dimensions = (image.width(), image.height());
    if w.max(h) > side {
        image = image.thumbnail(side, side);
    }
    let rgba = image.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    Ok(Decoded { pixels: ColorImage::from_rgba_unmultiplied(size, &rgba), dimensions })
}

struct Pending {
    progress: Progress,
    result: oneshot::Receiver<anyhow::Result<Decoded>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        self.progress.cancel.store(true, Ordering::Relaxed);
    }
}

enum State {
    Loading(Pending),
    Ready(TextureHandle, (u32, u32)),
    Failed(String),
}

impl State {
    fn load(fs: Arc<dyn RemoteFs>, path: String, size: u64, ctx: &egui::Context) -> Self {
        if size > MAX_BYTES as u64 {
            return Self::Failed(TOO_LARGE.into());
        }
        let progress = Progress::default();
        let (tx, result) = oneshot::channel();
        let pending = Pending { progress: progress.clone(), result };
        let ctx = ctx.clone();
        let side = ctx.input(|i| i.max_texture_side.min(4096)) as u32;
        runtime().spawn(async move {
            // Bound memory even when holding an arrow key. An already-running
            // decode can finish, but its receiver goes away on navigation.
            static SLOTS: Semaphore = Semaphore::const_new(2);
            let Ok(_slot) = SLOTS.acquire().await else { return };
            if tx.is_closed() {
                return;
            }
            let result = async {
                let mut bytes = Buffer::default();
                fs.read(&path, &mut bytes, &progress).await?;
                progress.check()?;
                tokio::task::spawn_blocking(move || decode(bytes.0, side))
                    .await?
                    .map_err(|_| anyhow::anyhow!(INVALID))
            }
            .await;
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        Self::Loading(pending)
    }

    fn poll(&mut self, ctx: &egui::Context) {
        let Self::Loading(pending) = self else { return };
        *self = match pending.result.try_recv() {
            Ok(Ok(decoded)) => {
                let texture = ctx.load_texture("image-preview", decoded.pixels, egui::TextureOptions::LINEAR);
                Self::Ready(texture, decoded.dimensions)
            }
            Ok(Err(err)) => Self::Failed(err.to_string()),
            Err(oneshot::error::TryRecvError::Empty) => return,
            Err(oneshot::error::TryRecvError::Closed) => Self::Failed(INVALID.into()),
        };
    }

    fn paint(&self, ui: &mut Ui) {
        let height = (ui.available_height() - widgets::CONTROL_HEIGHT - ui.spacing().item_spacing.y).max(1.0);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, theme::RADIUS_CARD, theme::BG_BASE());
        match self {
            Self::Loading(_) => {
                egui::Spinner::new().color(theme::ACCENT()).paint_at(ui, Rect::from_center_size(rect.center(), vec2(24.0, 24.0)));
            }
            Self::Ready(texture, _) => {
                let size = texture.resolution_vec2();
                let scale = (rect.size() / size).min_elem().min(1.0);
                let image = Rect::from_center_size(rect.center(), size * scale);
                painter.image(texture.id(), image, Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
            }
            Self::Failed(message) => {
                painter.text(rect.center(), Align2::CENTER_CENTER, message, FontId::proportional(theme::FONT_BODY), theme::TEXT_DIM());
            }
        }
    }
}

pub(super) struct Preview {
    fs: Arc<dyn RemoteFs>,
    dir: String,
    images: Vec<(String, u64)>,
    index: usize,
    state: State,
}

impl Preview {
    pub(super) fn new(
        fs: &Arc<dyn RemoteFs>,
        dir: &str,
        visible: &[Entry],
        name: &str,
        ctx: &egui::Context,
    ) -> Option<Self> {
        if !image_name(name) {
            return None;
        }
        let images: Vec<_> = visible.iter().filter(|e| is_image(e)).map(|e| (e.name.clone(), e.size)).collect();
        let index = images.iter().position(|(n, _)| n == name)?;
        let state = State::load(fs.clone(), fs::join(dir, name), images[index].1, ctx);
        Some(Self { fs: fs.clone(), dir: dir.into(), images, index, state })
    }

    /// Returns true when the viewer should close.
    pub(super) fn show(&mut self, ctx: &egui::Context) -> bool {
        self.state.poll(ctx);
        let size = modal::Size::Fixed(ctx.content_rect().size() * 0.9);
        let shown = modal::show(ctx, "fb-preview", "Image preview", size, modal::Backdrop::Cancels, |ui, _| {
            self.state.paint(ui);
            self.controls(ui)
        });
        let next = (self.index as isize + shown.inner).rem_euclid(self.images.len() as isize) as usize;
        if !shown.cancelled && next != self.index {
            self.index = next;
            let (name, size) = &self.images[self.index];
            self.state = State::load(self.fs.clone(), fs::join(&self.dir, name), *size, ctx);
            ctx.request_repaint();
        }
        shown.cancelled
    }

    fn controls(&self, ui: &mut Ui) -> isize {
        let (name, bytes) = &self.images[self.index];
        let mut step = 0;
        if ui.memory(|m| m.allows_interaction(ui.layer_id())) {
            ui.input_mut(|i| {
                step = i.count_and_consume_key(Modifiers::NONE, Key::ArrowRight) as isize
                    - i.count_and_consume_key(Modifiers::NONE, Key::ArrowLeft) as isize;
            });
        }
        ui.horizontal(|ui| {
            let wide = ui.available_width() > 500.0;
            if self.images.len() > 1 {
                if widgets::secondary_button(ui, "← Previous").clicked() {
                    step = -1;
                }
                ui.label(RichText::new(format!("{} / {}", self.index + 1, self.images.len())).color(theme::ACCENT()));
                if widgets::secondary_button(ui, "Next →").clicked() {
                    step = 1;
                }
                ui.separator();
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if wide {
                    let mut details = format_size(*bytes);
                    if let State::Ready(_, (w, h)) = &self.state {
                        details = format!("{w} × {h} px    {details}");
                    }
                    ui.label(RichText::new(details).color(theme::TEXT_DIM()));
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(name).truncate()).on_hover_text(name);
                });
            });
        });
        step
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::AsyncWriteExt;

    #[test]
    fn image_formats_decode_and_fit_the_texture_limit() {
        for ext in ["PNG", "jpg", "gif", "webp", "bmp", "ico"] {
            assert!(image_name(&format!("sample.{ext}")));
            let mut data = Cursor::new(Vec::new());
            let image = if ext == "ico" { DynamicImage::new_rgba8(32, 16) } else { DynamicImage::new_rgb8(32, 16) };
            image.write_to(&mut data, ImageFormat::from_extension(ext).unwrap()).unwrap();
            let result = decode(data.into_inner(), 16).unwrap();
            assert_eq!(result.dimensions, (32, 16));
            assert_eq!(result.pixels.resolution(), [16, 8]);
        }
        assert!(decode(b"not an image".to_vec(), 16).is_err());
        let mut data = Cursor::new(Vec::new());
        DynamicImage::new_rgb8(16_385, 1).write_to(&mut data, ImageFormat::Png).unwrap();
        assert!(decode(data.into_inner(), 16).is_err());
    }

    #[tokio::test]
    async fn unknown_size_is_limited_during_the_read() {
        let mut bytes = Buffer::default();
        let chunk = [0; 65536];
        for _ in 0..MAX_BYTES / chunk.len() {
            bytes.write_all(&chunk).await.unwrap();
        }
        assert!(bytes.write_all(&[1]).await.is_err());
        assert_eq!(bytes.0.len(), MAX_BYTES);
    }

    #[test]
    fn arrows_follow_display_order_and_skip_other_entries() {
        let ctx = egui::Context::default();
        let fs: Arc<dyn RemoteFs> = Arc::new(crate::fs::local::LocalFs);
        // Oversized entries exercise navigation through errors without opening files.
        let entries = ["third.png", "notes.txt", "folder.jpg", "second.jpg", "first.bmp"].map(|name| Entry {
            name: name.into(),
            is_dir: name == "folder.jpg",
            size: MAX_BYTES as u64 + 1,
            ..Default::default()
        });
        assert!(Preview::new(&fs, "/", &entries, "notes.txt", &ctx).is_none());
        let mut viewer = Preview::new(&fs, "/", &entries, "second.jpg", &ctx).unwrap();
        assert!(matches!(viewer.state, State::Failed(_)));
        assert_eq!(viewer.images.len(), 3);
        let mut frame = |keys: &[Key]| {
            let mut input = egui::RawInput::default();
            for &key in keys {
                input.events.push(egui::Event::Key {
                    key, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE,
                });
            }
            let mut out = ctx.run_ui(input, |_| {
                viewer.show(&ctx);
            });
            out.textures_delta.clear();
            viewer.images[viewer.index].0.clone()
        };
        assert_eq!(frame(&[]), "second.jpg");
        assert_eq!(frame(&[Key::ArrowRight]), "first.bmp");
        assert_eq!(frame(&[Key::ArrowRight]), "third.png");
        assert_eq!(frame(&[Key::ArrowLeft, Key::ArrowLeft]), "second.jpg");
    }

    #[test]
    fn leaving_a_preview_cancels_the_read_and_discards_late_results() {
        let progress = Progress::default();
        let (tx, result) = oneshot::channel();
        let pending = Pending { progress: progress.clone(), result };
        drop(pending);
        assert!(progress.cancelled());
        assert!(tx.is_closed());
    }
}
