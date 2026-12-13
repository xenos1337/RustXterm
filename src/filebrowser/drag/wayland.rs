//! Wayland requires the serial of the original pointer press. Listen on a
//! separate queue on winit's display. Only winit reads the display socket.

use std::cell::RefCell;
use std::io::Write;
use std::sync::{Arc, OnceLock, mpsc::Sender};
use std::time::Duration;

use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use wayland_client::backend::{Backend, ObjectId};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_data_device::{self, WlDataDevice},
    wl_data_device_manager::{DndAction, WlDataDeviceManager},
    wl_data_offer::WlDataOffer,
    wl_data_source::{self, WlDataSource},
    wl_pointer::{self, WlPointer},
    wl_registry::WlRegistry,
    wl_seat::{self, WlSeat},
    wl_surface::WlSurface,
};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop, event_created_child};

use super::{Event, Offer, runtime, staging, uri_list};

thread_local! {
    static BRIDGE: RefCell<Option<Bridge>> = const { RefCell::new(None) };
}

struct Bridge {
    queue: EventQueue<State>,
    state: State,
    surface: WlSurface,
    manager: WlDataDeviceManager,
    seat: WlSeat,
}

#[derive(Default)]
struct State {
    pointer: Option<WlPointer>,
    press: Option<u32>,
    drag: Option<Drag>,
}

struct Drag {
    source: WlDataSource,
    device: WlDataDevice,
    offers: Vec<WlDataOffer>,
    tx: Sender<Event>,
    data: Arc<Delivery>,
}

struct Delivery {
    offer: Offer,
    files: OnceLock<anyhow::Result<(tempfile::TempDir, Vec<u8>)>>,
}

impl Drag {
    fn finish(self, copied: bool) {
        self.source.destroy();
        self.device.release();
        for offer in self.offers {
            offer.destroy();
        }
        let t = &self.data.offer.transfer;
        if !copied {
            t.progress.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            let _ = self.tx.send(Event::DragCancelled(t.id));
        } else if !t.finished.load(std::sync::atomic::Ordering::Acquire) {
            t.complete(None);
        }
        // The last sender can still be returning from write_all. Drop the
        // staging guard on a worker, never recursively delete on the UI.
        runtime().spawn_blocking(move || drop(self.data));
    }
}

impl Drop for Delivery {
    fn drop(&mut self) {
        if !self.offer.transfer.progress.cancelled() && let Some(Ok((dir, _))) = self.files.take() {
            let _ = dir.keep();
        }
    }
}

pub(crate) fn install(cc: &eframe::CreationContext<'_>) {
    let Ok(handle) = cc.window_handle() else { return };
    if !matches!(handle.as_raw(), RawWindowHandle::Wayland(_)) {
        return super::x11::install(cc);
    }
    if let Ok(bridge) = Bridge::new(cc) {
        BRIDGE.set(Some(bridge));
    }
}

pub(crate) fn shutdown() {
    BRIDGE.set(None);
}

pub(super) fn active() -> bool {
    BRIDGE.with_borrow(Option::is_some)
}

impl Bridge {
    fn new(cc: &eframe::CreationContext<'_>) -> anyhow::Result<Self> {
        let RawDisplayHandle::Wayland(display) = cc.display_handle()?.as_raw() else { anyhow::bail!("No display") };
        let RawWindowHandle::Wayland(window) = cc.window_handle()?.as_raw() else { anyhow::bail!("No surface") };
        // eframe owns both pointers. The bridge stays on the UI thread and
        // is released in on_exit, before the owning window goes away.
        let backend = unsafe { Backend::from_foreign_display(display.display.as_ptr().cast()) };
        let conn = Connection::from_backend(backend);
        let id = unsafe { ObjectId::from_ptr(WlSurface::interface(), window.surface.as_ptr().cast()) }?;
        let surface = WlSurface::from_id(&conn, id)?;
        let (globals, queue) = registry_queue_init(&conn)?;
        let handle = queue.handle();
        let manager = globals.bind(&handle, 3..=3, ())?;
        let seat = globals.bind(&handle, 5..=5, ())?;
        conn.flush()?;
        Ok(Self { queue, state: State::default(), surface, manager, seat })
    }
}

pub(crate) fn poll(ctx: &egui::Context) {
    BRIDGE.with_borrow_mut(|bridge| {
        let Some(b) = bridge else { return };
        let _ = b.queue.dispatch_pending(&mut b.state);
        if let Some(drag) = &b.state.drag && drag.data.offer.transfer.progress.cancelled() {
            b.state.drag.take().unwrap().finish(false);
            let _ = b.queue.flush();
        } else if b.state.drag.is_some() {
            ctx.request_repaint_after(Duration::from_millis(32));
        }
    });
}

pub(super) fn start(offer: Offer, tx: Sender<Event>) -> anyhow::Result<()> {
    BRIDGE.with_borrow_mut(|bridge| {
        let b = bridge.as_mut().ok_or_else(|| anyhow::anyhow!("No Wayland connection"))?;
        b.queue.dispatch_pending(&mut b.state)?;
        anyhow::ensure!(b.state.drag.is_none(), "Finish the previous file drag first");
        let serial = b.state.press.take().ok_or_else(|| anyhow::anyhow!("No active pointer press"))?;
        let q = b.queue.handle();
        let source = b.manager.create_data_source(&q, ());
        source.offer("text/uri-list".into());
        source.set_actions(DndAction::Copy);
        let device = b.manager.get_data_device(&b.seat, &q, ());
        device.start_drag(Some(&source), &b.surface, None, serial);
        b.state.drag = Some(Drag {
            source, device, offers: Vec::new(), tx, data: Arc::new(Delivery { offer, files: OnceLock::new() }),
        });
        b.queue.flush()?;
        Ok(())
    })
}

delegate_noop!(State: ignore WlDataDeviceManager);
delegate_noop!(State: ignore WlDataOffer);

impl Dispatch<WlRegistry, GlobalListContents> for State {
    fn event(_: &mut Self, _: &WlRegistry, _: wayland_client::protocol::wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<Self>) {}
}

impl Dispatch<WlSeat, ()> for State {
    fn event(s: &mut Self, seat: &WlSeat, e: wl_seat::Event, _: &(), _: &Connection, q: &QueueHandle<Self>) {
        if let wl_seat::Event::Capabilities { capabilities: WEnum::Value(caps) } = e {
            if caps.contains(wl_seat::Capability::Pointer) {
                s.pointer.get_or_insert_with(|| seat.get_pointer(q, ()));
            } else if let Some(pointer) = s.pointer.take() {
                pointer.release();
                s.press = None;
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(s: &mut Self, _: &WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_pointer::Event::Button { serial, state: WEnum::Value(button), .. } = e {
            s.press = (button == wl_pointer::ButtonState::Pressed).then_some(serial);
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    event_created_child!(State, WlDataDevice, [0 => (WlDataOffer, ())]);
    fn event(state: &mut Self, device: &WlDataDevice, e: wl_data_device::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        // The drag begins over our own surface. Destroying the offer on
        // Enter cancels the entire operation on some compositors.
        if let wl_data_device::Event::DataOffer { id } = e {
            if let Some(drag) = &mut state.drag && *device == drag.device {
                drag.offers.push(id);
            } else {
                id.destroy();
            }
        }
    }
}

impl Dispatch<WlDataSource, ()> for State {
    fn event(s: &mut Self, source: &WlDataSource, e: wl_data_source::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        let Some(drag) = &s.drag else { return };
        if *source != drag.source {
            return;
        }
        match e {
            wl_data_source::Event::Send { mime_type, fd } if mime_type == "text/uri-list" => {
                let data = drag.data.clone();
                runtime().spawn_blocking(move || {
                    let result = data.files.get_or_init(|| {
                        let dir = staging()?;
                        let paths = runtime().block_on(data.offer.prepare(dir.path()))?;
                        Ok((dir, uri_list(paths)?))
                    });
                    let mut pipe = std::fs::File::from(fd);
                    match result {
                        Ok((_, uris)) => {
                            // Targets may abandon a hover request before drop.
                            let _ = pipe.write_all(uris);
                        }
                        Err(e) => data.offer.transfer.complete(Some(format!("{e:#}"))),
                    }
                });
            }
            wl_data_source::Event::Cancelled | wl_data_source::Event::DndFinished => {
                s.drag.take().unwrap().finish(matches!(e, wl_data_source::Event::DndFinished));
            }
            _ => {}
        }
    }
}
