//! Explorer's virtual-file protocol. FileGroupDescriptorW provides names
//! and sizes. FileContents is requested by index only when copying a file.

use std::ffi::c_void;
use std::mem::{ManuallyDrop, size_of};
use std::sync::{Arc, OnceLock};
use std::sync::atomic::{AtomicU32, Ordering};

use ::windows::Win32::Foundation::*;
use ::windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use ::windows::Win32::System::Com::*;
use ::windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use ::windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use ::windows::Win32::System::Ole::*;
use ::windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use ::windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON};
use ::windows::Win32::UI::Shell::{
    CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI, FD_UNICODE,
    FILEDESCRIPTORW, SHCreateStdEnumFmtEtc, SHCreateStreamOnFileEx,
};
use ::windows::core::{BOOL, GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, Interface, Result, implement};
use parking_lot::Mutex;
use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_SWAPBUTTON};

use super::{Item, Offer, runtime, staging};

pub(super) fn release_capture() {
    // winit captured the mouse on button-down. Release it from the owning
    // thread before the drag apartment takes over mouse tracking.
    unsafe { let _ = ReleaseCapture(); }
}

pub(super) fn run(offer: Offer) -> anyhow::Result<bool> {
    // A dedicated STA keeps the UI responsive even for synchronous targets.
    unsafe { OleInitialize(None)? };
    let result = drag(offer);
    unsafe { OleUninitialize() };
    result
}

fn drag(offer: Offer) -> anyhow::Result<bool> {
    let source: IDropSource = DragSource(offer.transfer.progress.clone()).into();
    let object = Source::new(offer)?;
    let error = object.error.clone();
    let data = object.into_data();
    let mut effect = DROPEFFECT_NONE;
    let status = unsafe { DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect) };
    if let Some(message) = error.lock().take() {
        anyhow::bail!("{message}");
    }
    status.ok()?;
    Ok(status == DRAGDROP_S_DROP && effect == DROPEFFECT_COPY)
}

// IDataObject uses the standard apartment marshaler. Its only interface
// and IUnknown have the same address, the first word of the allocation.
#[repr(C)]
struct Source {
    vtable: &'static IDataObject_Vtbl,
    refs: AtomicU32,
    offer: Offer,
    descriptor: u16,
    contents: u16,
    items: OnceLock<anyhow::Result<Vec<Item>>>,
    cache: tempfile::TempDir,
    error: Arc<Mutex<Option<String>>>,
}

impl Source {
    fn new(offer: Offer) -> anyhow::Result<Self> {
        let descriptor = unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) } as u16;
        let contents = unsafe { RegisterClipboardFormatW(CFSTR_FILECONTENTS) } as u16;
        anyhow::ensure!(descriptor != 0 && contents != 0, "Cannot register file drag formats");
        Ok(Self {
            vtable: &Self::VTABLE, refs: AtomicU32::new(1),
            offer, descriptor, contents, error: Arc::default(), items: OnceLock::new(), cache: staging()?,
        })
    }

    fn into_data(self) -> IDataObject {
        // Transfer the initial reference to COM. Release frees the box.
        unsafe { IDataObject::from_raw(Box::into_raw(Box::new(self)).cast()) }
    }
}

#[implement(IDropSource)]
struct DragSource(crate::fs::Progress);

impl IDropSource_Impl for DragSource_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() || self.0.cancelled() {
            DRAGDROP_S_CANCEL
        } else if keys.contains(MK_LBUTTON) || primary_down() {
            S_OK
        } else {
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

// The button was pressed on the UI thread. Before the drag STA gets its
// first mouse event, OLE's thread-local key state can still be empty.
fn primary_down() -> bool {
    let button = if unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { VK_RBUTTON } else { VK_LBUTTON };
    unsafe { GetAsyncKeyState(button.0.into()) < 0 }
}

fn format(id: u16, medium: TYMED) -> FORMATETC {
    FORMATETC { cfFormat: id, tymed: medium.0 as u32, dwAspect: DVASPECT_CONTENT.0, lindex: -1, ..Default::default() }
}

impl Source {
    fn stream(&self, index: usize, item: &Item) -> anyhow::Result<STGMEDIUM> {
        // Shell targets can request a stream more than once. Give each
        // request its own seek position, reusing only a completed download.
        let path = self.cache.path().join(index.to_string());
        if !path.exists() {
            runtime().block_on(self.offer.save(item, &path))?;
        }
        let path = HSTRING::from(path.as_os_str());
        let stream = unsafe { SHCreateStreamOnFileEx(&path, STGM_SHARE_DENY_WRITE.0, 0, false, None)? };
        Ok(STGMEDIUM {
            tymed: TYMED_ISTREAM.0 as u32,
            u: STGMEDIUM_0 { pstm: ManuallyDrop::new(Some(stream)) },
            ..Default::default()
        })
    }
}

fn descriptors(items: &[Item]) -> anyhow::Result<STGMEDIUM> {
    let mut descriptors = Vec::with_capacity(items.len());
    for item in items {
        let mut name = [0u16; 260];
        let wide: Vec<_> = item.relative.to_string_lossy().encode_utf16().collect();
        anyhow::ensure!(wide.len() < name.len(), "Path too long for Explorer drag and drop. Use Download instead.");
        name[..wide.len()].copy_from_slice(&wide);
        let mut flags = FD_ATTRIBUTES.0 | FD_PROGRESSUI.0 | FD_UNICODE.0;
        if !item.directory && !item.link {
            flags |= FD_FILESIZE.0;
        }
        descriptors.push(FILEDESCRIPTORW {
            dwFlags: flags as u32,
            dwFileAttributes: if item.directory { FILE_ATTRIBUTE_DIRECTORY.0 } else { FILE_ATTRIBUTE_NORMAL.0 },
            nFileSizeHigh: (item.size >> 32) as u32, nFileSizeLow: item.size as u32,
            cFileName: name,
            ..Default::default()
        });
    }
    let count = u32::try_from(descriptors.len())?;
    let bytes = size_of::<u32>() + size_of_val(descriptors.as_slice());
    // FILEGROUPDESCRIPTORW is a DWORD followed by packed FILEDESCRIPTORWs.
    // The target owns the movable block via ReleaseStgMedium after success.
    let memory = unsafe {
        let block = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
        let ptr = GlobalLock(block).cast::<u32>();
        if ptr.is_null() {
            let _ = GlobalFree(Some(block));
            anyhow::bail!("Cannot allocate file descriptors");
        }
        ptr.write(count);
        ptr.add(1).cast::<FILEDESCRIPTORW>().copy_from_nonoverlapping(descriptors.as_ptr(), descriptors.len());
        let _ = GlobalUnlock(block);
        block
    };
    Ok(STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: memory }, ..Default::default() })
}

impl Source {
    fn get_data(&self, request: &FORMATETC) -> Result<STGMEDIUM> {
        self.supports(request).ok()?;
        let items = self.items.get_or_init(|| runtime().block_on(self.offer.manifest()));
        let result = match items {
            Err(e) => Err(anyhow::anyhow!("{e:#}")),
            Ok(items) if request.cfFormat == self.descriptor => descriptors(items),
            Ok(items) => {
                let index = request.lindex as usize;
                let Some(item) = items.get(index).filter(|i| !i.directory) else {
                    return Err(DV_E_LINDEX.into());
                };
                self.stream(index, item)
            }
        };
        result.map_err(|e| {
            *self.error.lock() = Some(format!("{e:#}"));
            E_FAIL.into()
        })
    }

    fn supports(&self, f: &FORMATETC) -> HRESULT {
        if f.dwAspect == DVASPECT_CONTENT.0 && (
            (f.cfFormat == self.descriptor && f.tymed & TYMED_HGLOBAL.0 as u32 != 0)
            || (f.cfFormat == self.contents && f.tymed & TYMED_ISTREAM.0 as u32 != 0)
        ) { S_OK } else { DV_E_FORMATETC }
    }

    const VTABLE: IDataObject_Vtbl = IDataObject_Vtbl {
        base__: IUnknown_Vtbl { QueryInterface: Self::query, AddRef: Self::add_ref, Release: Self::release },
        GetData: Self::get, QueryGetData: Self::can_get, EnumFormatEtc: Self::formats,
        GetDataHere: Self::get_here, GetCanonicalFormatEtc: Self::canonical, SetData: Self::set,
        DAdvise: Self::advise, DUnadvise: Self::unadvise, EnumDAdvise: Self::advises,
    };

    // OLE proxies can supply an IID in a packed RPC buffer (notably on
    // Wine). Read by value so no aligned Rust reference is formed.
    unsafe extern "system" fn query(this: *mut c_void, iid: *const GUID, out: *mut *mut c_void) -> HRESULT {
        if iid.is_null() || out.is_null() { return E_POINTER }
        let iid = unsafe { iid.read_unaligned() };
        if iid == IUnknown::IID || iid == IDataObject::IID {
            unsafe { Self::add_ref(this); out.write_unaligned(this); }
            S_OK
        } else {
            unsafe { out.write_unaligned(std::ptr::null_mut()) };
            E_NOINTERFACE
        }
    }

    unsafe extern "system" fn add_ref(this: *mut c_void) -> u32 {
        unsafe { &*this.cast::<Self>() }.refs.fetch_add(1, Ordering::Relaxed) + 1
    }

    unsafe extern "system" fn release(this: *mut c_void) -> u32 {
        let remaining = unsafe { &*this.cast::<Self>() }.refs.fetch_sub(1, Ordering::AcqRel) - 1;
        if remaining == 0 {
            unsafe { drop(Box::from_raw(this.cast::<Self>())) };
        }
        remaining
    }

    unsafe extern "system" fn can_get(this: *mut c_void, f: *const FORMATETC) -> HRESULT {
        if f.is_null() { return E_POINTER }
        unsafe { (&*this.cast::<Self>()).supports(&f.read_unaligned()) }
    }

    unsafe extern "system" fn get(this: *mut c_void, f: *const FORMATETC, out: *mut STGMEDIUM) -> HRESULT {
        if f.is_null() || out.is_null() { return E_POINTER }
        match unsafe { (&*this.cast::<Self>()).get_data(&f.read_unaligned()) } {
            Ok(data) => { unsafe { out.write_unaligned(data) }; S_OK }
            Err(e) => e.code(),
        }
    }

    unsafe extern "system" fn formats(this: *mut c_void, direction: u32, out: *mut *mut c_void) -> HRESULT {
        if out.is_null() { return E_POINTER }
        unsafe { out.write_unaligned(std::ptr::null_mut()) };
        if direction != DATADIR_GET.0 as u32 { return E_NOTIMPL }
        let s = unsafe { &*this.cast::<Self>() };
        let formats = [format(s.descriptor, TYMED_HGLOBAL), format(s.contents, TYMED_ISTREAM)];
        match unsafe { SHCreateStdEnumFmtEtc(&formats) } {
            Ok(enumerator) => { unsafe { out.write_unaligned(enumerator.into_raw()) }; S_OK }
            Err(e) => e.code(),
        }
    }

    unsafe extern "system" fn get_here(_: *mut c_void, _: *const FORMATETC, _: *mut STGMEDIUM) -> HRESULT { E_NOTIMPL }
    unsafe extern "system" fn canonical(_: *mut c_void, _: *const FORMATETC, _: *mut FORMATETC) -> HRESULT { E_NOTIMPL }
    unsafe extern "system" fn set(_: *mut c_void, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> HRESULT { E_NOTIMPL }
    unsafe extern "system" fn advise(_: *mut c_void, _: *const FORMATETC, _: u32, _: *mut c_void, _: *mut u32) -> HRESULT { OLE_E_ADVISENOTSUPPORTED }
    unsafe extern "system" fn unadvise(_: *mut c_void, _: u32) -> HRESULT { OLE_E_ADVISENOTSUPPORTED }
    unsafe extern "system" fn advises(_: *mut c_void, _: *mut *mut c_void) -> HRESULT { OLE_E_ADVISENOTSUPPORTED }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::filebrowser::drag::tests::{entry, local_offer};

    #[test]
    fn packed_interface_id_returns_a_counted_reference() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let data = Source::new(local_offer(dir.path(), Vec::new()))?.into_data();
        let mut buffer = [0u32; 5];
        let iid = buffer.as_mut_ptr().cast::<u8>().wrapping_add(1).cast::<GUID>();
        let mut result = std::ptr::null_mut();
        unsafe {
            iid.write_unaligned(IDataObject::IID);
            (data.vtable().base__.QueryInterface)(data.as_raw(), iid, &mut result).ok()?;
            assert_eq!(result, data.as_raw());
            let second = IDataObject::from_raw(result);
            drop(data);
            assert!(second.cast::<IUnknown>().is_ok());
            assert!(second.cast::<IDropSource>().is_err());
        }
        Ok(())
    }

    #[test]
    fn explorer_can_read_the_promised_file_twice() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        std::fs::write(dir.path().join("sample.txt"), b"sample")?;
        let offer = local_offer(dir.path(), vec![entry("sample.txt", false, 6)]);
        let progress = offer.transfer.progress.clone();
        let source = Source::new(offer)?;
        let names = format(source.descriptor, TYMED_HGLOBAL);
        let mut contents = format(source.contents, TYMED_ISTREAM);
        let data = source.into_data();
        // All requests below use the same public COM interface as a drop target.
        unsafe {
            let mut list = data.GetData(&names)?;
            let block = list.u.hGlobal;
            let ptr = GlobalLock(block).cast::<u32>();
            assert!(!ptr.is_null());
            assert_eq!(ptr.read(), 1);
            let name = ptr.add(1).cast::<FILEDESCRIPTORW>().read().cFileName;
            assert_eq!(String::from_utf16_lossy(&name[..10]), "sample.txt");
            let _ = GlobalUnlock(block);
            ReleaseStgMedium(&mut list);
            assert_eq!(progress.done.load(Ordering::Relaxed), 0);
            assert!(data.GetData(&contents).is_err());
            contents.lindex = 0;
            for _ in 0..2 {
                let mut medium = data.GetData(&contents)?;
                let stream = medium.u.pstm.as_ref().unwrap();
                let mut bytes = [0u8; 6];
                stream.Read(bytes.as_mut_ptr().cast(), 6, None).ok()?;
                assert_eq!(&bytes, b"sample");
                ReleaseStgMedium(&mut medium);
            }
        }
        assert_eq!(progress.done.load(Ordering::Relaxed), 6);
        Ok(())
    }
}
