//! Finder supplies each promised destination, including conflict renames.
//! Deliver it on AppKit's operation queue, never on the main thread.

use std::ffi::{CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSApplication, NSDragOperation, NSDraggingContext, NSDraggingItem, NSDraggingSession, NSDraggingSource,
    NSFilePromiseProvider, NSFilePromiseProviderDelegate, NSImage, NSImageNameFolder, NSImageNameMultipleDocuments,
};
use objc2_foundation::{NSArray, NSError, NSOperationQueue, NSPoint, NSRect, NSSize, NSString, NSURL};
use rustix::fs::{CWD, RenameFlags, renameat_with};

use super::{Event, Offer, runtime};

define_class!(
    #[unsafe(super = NSObject)]
    #[thread_kind = MainThreadOnly]
    struct FileDragSource;
    unsafe impl NSObjectProtocol for FileDragSource {}
    unsafe impl NSDraggingSource for FileDragSource {
        #[unsafe(method(draggingSession:sourceOperationMaskForDraggingContext:))]
        fn mask(&self, _: &NSDraggingSession, context: NSDraggingContext) -> NSDragOperation {
            if context == NSDraggingContext::OutsideApplication { NSDragOperation::Copy } else { NSDragOperation::None }
        }
    }
);

struct Batch {
    id: u64,
    left: AtomicUsize,
    queue: Retained<NSOperationQueue>,
    ctx: egui::Context,
    tx: Sender<Event>,
}

struct Delivery {
    name: String,
    offer: Offer,
    batch: Arc<Batch>,
}

impl Delivery {
    fn write(&self, url: &NSURL) -> anyhow::Result<()> {
        anyhow::ensure!(url.isFileURL(), "Expected a file destination");
        // The URL remains borrowed throughout this call.
        let bytes = unsafe { CStr::from_ptr(url.fileSystemRepresentation().as_ptr()) }.to_bytes();
        let path = Path::new(OsStr::from_bytes(bytes));
        let parent = path.parent().ok_or_else(|| anyhow::anyhow!("Invalid drop destination"))?;
        let temp = tempfile::Builder::new().prefix(".drag-").tempdir_in(parent)?;
        let roots = runtime().block_on(self.offer.prepare(temp.path()))?;
        renameat_with(CWD, &roots[0], CWD, path, RenameFlags::NOREPLACE)?;
        Ok(())
    }
}

impl Drop for Batch {
    fn drop(&mut self) {
        // The pasteboard can release promises without requesting the data.
        if self.left.load(Ordering::Acquire) > 0 {
            let _ = self.tx.send(Event::DragCancelled(self.id));
        }
        self.ctx.request_repaint();
    }
}

define_class!(
    #[unsafe(super = NSObject)]
    #[ivars = Delivery]
    struct FilePromise;
    unsafe impl NSObjectProtocol for FilePromise {}
    unsafe impl NSFilePromiseProviderDelegate for FilePromise {
        #[unsafe(method_id(filePromiseProvider:fileNameForType:))]
        fn name(&self, _: &NSFilePromiseProvider, _: &NSString) -> Retained<NSString> {
            NSString::from_str(&self.ivars().name)
        }

        #[unsafe(method_id(operationQueueForFilePromiseProvider:))]
        fn queue(&self, _: &NSFilePromiseProvider) -> Retained<NSOperationQueue> {
            self.ivars().batch.queue.clone()
        }

        #[unsafe(method(filePromiseProvider:writePromiseToURL:completionHandler:))]
        fn write(&self, _: &NSFilePromiseProvider, url: &NSURL, done: &block2::DynBlock<dyn Fn(*mut NSError)>) {
            let delivery = self.ivars();
            let t = &delivery.offer.transfer;
            match delivery.write(url) {
                Ok(()) => done.call((std::ptr::null_mut(),)),
                Err(e) => {
                    *t.error.lock() = Some(format!("{e:#}"));
                    let error = unsafe { NSError::errorWithDomain_code_userInfo(&NSString::from_str("RustXterm"), 1, None) };
                    done.call((Retained::as_ptr(&error).cast_mut(),));
                }
            }
            if delivery.batch.left.fetch_sub(1, Ordering::AcqRel) == 1 {
                t.finished.store(true, Ordering::Release);
                delivery.batch.ctx.request_repaint();
            }
        }
    }
);

pub(super) fn start(offer: Offer, tx: Sender<Event>, ctx: egui::Context) -> anyhow::Result<()> {
    let mtm = MainThreadMarker::new().ok_or_else(|| anyhow::anyhow!("Drag requires the main thread"))?;
    let app = NSApplication::sharedApplication(mtm);
    let view = app.keyWindow().and_then(|w| w.contentView()).ok_or_else(|| anyhow::anyhow!("No active window"))?;
    let event = app.currentEvent().ok_or_else(|| anyhow::anyhow!("Missing drag event"))?;
    let point = view.convertPoint_fromView(event.locationInWindow(), None);
    let frame = NSRect::new(NSPoint::new(point.x - 16.0, point.y - 16.0), NSSize::new(32.0, 32.0));
    let queue = NSOperationQueue::new();
    queue.setMaxConcurrentOperationCount(4);
    let batch = Arc::new(Batch {
        id: offer.transfer.id, left: AtomicUsize::new(offer.entries.len()), queue, ctx, tx,
    });
    let mut items = Vec::new();
    for entry in offer.entries {
        let folder = entry.is_dir;
        let delivery = Delivery {
            name: super::local_component(&entry.name)?,
            offer: Offer {
                fs: offer.fs.clone(), dir: offer.dir.clone(), entries: vec![entry], transfer: offer.transfer.clone(),
            },
            batch: batch.clone(),
        };
        let this = FilePromise::alloc().set_ivars(delivery);
        let delegate: Retained<FilePromise> = unsafe { msg_send![super(this), init] };
        let kind = NSString::from_str(if folder { "public.folder" } else { "public.data" });
        let provider = NSFilePromiseProvider::initWithFileType_delegate(
            NSFilePromiseProvider::alloc(), &kind, ProtocolObject::from_ref(&*delegate),
        );
        // The provider's delegate is weak. Keep it alive for delayed writes.
        unsafe { provider.setUserInfo(Some(&delegate)) };
        let item = NSDraggingItem::initWithPasteboardWriter(NSDraggingItem::alloc(), ProtocolObject::from_ref(&*provider));
        let icon = NSImage::imageNamed(unsafe { if folder { NSImageNameFolder } else { NSImageNameMultipleDocuments } });
        if let Some(icon) = icon {
            unsafe { item.setDraggingFrame_contents(frame, Some(&icon)) };
        } else {
            item.setDraggingFrame(frame);
        }
        items.push(item);
    }
    thread_local! {
        static SOURCE: std::cell::OnceCell<Retained<FileDragSource>> = const { std::cell::OnceCell::new() };
    }
    SOURCE.with(|source| {
        let source = source.get_or_init(|| unsafe { msg_send![FileDragSource::alloc(mtm), init] });
        let _ = view.beginDraggingSessionWithItems_event_source(
            &NSArray::from_retained_slice(&items), &event, ProtocolObject::from_ref(&**source),
        );
    });
    Ok(())
}
