//! XDND source. Keep winit's existing pointer grab and use a separate X
//! connection for selection requests, so neither event loop steals events.

use std::time::{Duration, Instant};

use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::wrapper::ConnectionExt as _;
use x11rb::{CURRENT_TIME, NONE};

use super::{Offer, runtime, staging, uri_list};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        XdndAware, XdndEnter, XdndLeave, XdndPosition, XdndStatus, XdndDrop, XdndFinished,
        XdndSelection, XdndActionCopy, XdndActionList, TARGETS, uri_list: b"text/uri-list",
    }
}

fn source_id() -> egui::Id {
    egui::Id::unique("file-drag-source")
}

pub(super) fn install(cc: &eframe::CreationContext<'_>) {
    let Ok(handle) = cc.window_handle() else { return };
    let id = match handle.as_raw() {
        RawWindowHandle::Xlib(h) => h.window as Window,
        RawWindowHandle::Xcb(h) => h.window.get(),
        _ => return,
    };
    cc.egui_ctx.data_mut(|d| d.insert_temp(source_id(), id));
}

// The top-level window may be a window-manager frame. Descend to the
// actual drop target and never send our own window an upload.
fn target(c: &impl Connection, a: &Atoms, mut window: Window, own: Window) -> anyhow::Result<(Window, u32)> {
    while window != NONE && window != own {
        let prop = c.get_property(false, window, a.XdndAware, AtomEnum::ATOM, 0, 1)?.reply()?;
        if let Some(version @ 3..) = prop.value32().and_then(|mut v| v.next()) {
            return Ok((window, version.min(5)));
        }
        window = c.query_pointer(window)?.reply()?.child;
    }
    Ok((NONE, 0))
}

fn selection(c: &impl Connection, a: &Atoms, req: SelectionRequestEvent, uris: Option<&[u8]>) -> anyhow::Result<()> {
    let mut property = if req.property == NONE { req.target } else { req.property };
    if req.target == a.TARGETS {
        c.change_property32(PropMode::REPLACE, req.requestor, property, AtomEnum::ATOM, &[a.TARGETS, a.uri_list])?;
    } else if req.target == a.uri_list && let Some(data) = uris {
        c.change_property8(PropMode::REPLACE, req.requestor, property, a.uri_list, data)?;
    } else {
        property = NONE;
    }
    let event = SelectionNotifyEvent {
        response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: req.time, requestor: req.requestor,
        selection: req.selection, target: req.target, property,
    };
    c.send_event(false, req.requestor, EventMask::NO_EVENT, event)?;
    c.flush()?;
    Ok(())
}

pub(super) fn run(offer: Offer, ctx: &egui::Context) -> anyhow::Result<bool> {
    let own = ctx.data(|d| d.get_temp::<Window>(source_id()))
        .ok_or_else(|| anyhow::anyhow!("This desktop can't start a file drag. Use Download instead."))?;
    let (c, screen) = x11rb::connect(None)?;
    let root = c.setup().roots[screen].root;
    let a = Atoms::new(&c)?.reply()?;
    let source = c.generate_id()?;
    c.create_window(0, source, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &CreateWindowAux::default())?;
    c.change_property32(PropMode::REPLACE, source, a.XdndAware, AtomEnum::ATOM, &[5])?;
    c.change_property32(PropMode::REPLACE, source, a.XdndActionList, AtomEnum::ATOM, &[a.XdndActionCopy])?;
    c.set_selection_owner(source, a.XdndSelection, CURRENT_TIME)?;
    let send = |to, kind, data: [u32; 5]| -> anyhow::Result<()> {
        let message = ClientMessageEvent::new(32, to, kind, data);
        c.send_event(false, to, EventMask::NO_EVENT, message)?;
        c.flush()?;
        Ok(())
    };
    let mut dest = NONE;
    let mut version = 0;
    let mut last_pos = None;
    let mut accepted = false;
    let mut released = None;
    let mut dropped = false;
    let mut pending = Vec::new();
    let mut ready: Option<(tempfile::TempDir, Vec<u8>)> = None;
    loop {
        if offer.transfer.progress.cancelled() {
            if dest != NONE && !dropped {
                send(dest, a.XdndLeave, [source, 0, 0, 0, 0])?;
            }
            return Ok(false);
        }
        if released.is_none() {
            let mouse = c.query_pointer(root)?.reply()?;
            let pos = ((mouse.root_x as u16 as u32) << 16) | mouse.root_y as u16 as u32;
            if last_pos != Some(pos) {
                let (next, supported) = target(&c, &a, mouse.child, own)?;
                if next != dest {
                    if dest != NONE {
                        send(dest, a.XdndLeave, [source, 0, 0, 0, 0])?;
                    }
                    for req in pending.drain(..) {
                        selection(&c, &a, req, None)?;
                    }
                    dest = next;
                    version = supported;
                    accepted = false;
                    if dest != NONE {
                        send(dest, a.XdndEnter, [source, version << 24, a.uri_list, 0, 0])?;
                    }
                }
                if dest != NONE {
                    send(dest, a.XdndPosition, [source, 0, pos, CURRENT_TIME, a.XdndActionCopy])?;
                }
                last_pos = Some(pos);
            }
            if !mouse.mask.contains(KeyButMask::BUTTON1) {
                if dest == NONE {
                    return Ok(false);
                }
                released = Some(Instant::now());
            }
        }
        while let Some(event) = c.poll_for_event()? {
            match event {
                Event::SelectionClear(_) => return Ok(false),
                Event::SelectionRequest(req) if req.selection == a.XdndSelection => {
                    if req.target == a.uri_list && ready.is_none() && dest != NONE && pending.len() < 32 {
                        pending.push(req);
                    } else {
                        selection(&c, &a, req, ready.as_ref().map(|(_, uris)| uris.as_slice()))?;
                    }
                }
                Event::ClientMessage(msg) if msg.data.as_data32()[0] == dest => {
                    let data = msg.data.as_data32();
                    if msg.type_ == a.XdndStatus {
                        accepted = data[1] & 1 != 0 && data[4] == a.XdndActionCopy;
                    } else if msg.type_ == a.XdndFinished && dropped {
                        // Only XDND 5 reports success in the Finished message.
                        let success = version < 5 || data[1] & 1 != 0;
                        if success && let Some((dir, _)) = ready {
                            // File managers may enqueue the actual copy after acknowledging.
                            let _ = dir.keep();
                        }
                        return Ok(success);
                    }
                }
                _ => {}
            }
        }
        if let Some(at) = released {
            // Some file managers ask for the URI list before sending Status.
            if ready.is_none() && (accepted || !pending.is_empty()) {
                let dir = staging()?;
                let uris = uri_list(runtime().block_on(offer.prepare(dir.path()))?)?;
                for req in pending.drain(..) {
                    selection(&c, &a, req, Some(&uris))?;
                }
                // GTK may reject the first motion pending inspection of
                // the URI list. Re-offer the exact release position.
                if !accepted && let Some(pos) = last_pos {
                    send(dest, a.XdndPosition, [source, 0, pos, CURRENT_TIME, a.XdndActionCopy])?;
                }
                ready = Some((dir, uris));
                released = Some(Instant::now());
            } else if !dropped && accepted {
                send(dest, a.XdndDrop, [source, 0, CURRENT_TIME, 0, 0])?;
                dropped = true;
                released = Some(Instant::now());
            } else if at.elapsed() > Duration::from_secs(if dropped { 30 } else { 2 }) {
                if !dropped {
                    send(dest, a.XdndLeave, [source, 0, 0, 0, 0])?;
                    return Ok(false);
                }
                anyhow::bail!("The drop target did not confirm the copy");
            }
        }
        std::thread::sleep(Duration::from_millis(12));
    }
}
