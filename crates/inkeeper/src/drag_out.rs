//! Drags files of the server out of the window, for example into a folder of the Explorer.
//!
//! Where they are dropped decides how they get there. The desktop and the windows of the Explorer show
//! a folder, so nothing is handed over: Inkeeper asks and then copies by itself. Any other program is
//! offered files that do not exist on this computer yet: their names first, and what is in them only
//! once they are dropped and the user has agreed. A folder is offered as a zip.
//!
//! All of it happens on a thread of its own, because the other program asks that thread for every part
//! of a file, and the window has to stay quick meanwhile.

use crate::{
    explorer::{self, Below},
    with_shell,
};
use inkeeper_core::{
    connection::Connection,
    files::{Entry, Files},
    pack::send_zip,
    stream::{self, Item},
    transfer::Progress,
};
use std::{
    cell::{Cell, RefCell},
    io::{self, Write},
    mem::ManuallyDrop,
    rc::Rc,
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::Duration,
};
use tokio::runtime::Handle;
use windows::Win32::{
    Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
        E_NOTIMPL, E_POINTER, ERROR_CANCELLED, FILETIME, GlobalFree, HGLOBAL, LPARAM,
        OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK, STG_E_ACCESSDENIED, STG_E_READFAULT, WPARAM,
    },
    Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
    System::{
        Com::{
            DVASPECT_CONTENT, FORMATETC, IAdviseSink, IBindCtx, IDataObject, IDataObject_Impl,
            IEnumFORMATETC, IEnumSTATDATA, ISequentialStream_Impl, IStream, IStream_Impl, LOCKTYPE,
            STATFLAG, STATSTG, STGC, STGMEDIUM, STGMEDIUM_0, STGTY_STREAM, STREAM_SEEK,
            STREAM_SEEK_CUR, STREAM_SEEK_SET, TYMED_HGLOBAL, TYMED_ISTREAM,
        },
        DataExchange::RegisterClipboardFormatW,
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
        Ole::{
            DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_NONE, DoDragDrop, IDropSource,
            IDropSource_Impl, OleInitialize,
        },
        SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS},
        Threading::{AttachThreadInput, GetCurrentThreadId},
    },
    UI::{
        Input::KeyboardAndMouse::{GetAsyncKeyState, ReleaseCapture, VK_LBUTTON, VK_RBUTTON},
        Shell::{
            CFSTR_FILECONTENTS, CFSTR_FILEDESCRIPTORW, FD_ATTRIBUTES, FD_FILESIZE, FD_PROGRESSUI,
            FD_UNICODE, FD_WRITESTIME, FILEDESCRIPTORW, IDataObjectAsyncCapability,
            IDataObjectAsyncCapability_Impl, SHCreateStdEnumFmtEtc,
        },
        WindowsAndMessaging::{
            DispatchMessageW, GetMessageW, GetSystemMetrics, MSG, PM_NOREMOVE, PM_REMOVE,
            PeekMessageW, PostThreadMessageW, SM_SWAPBUTTON, TranslateMessage, WM_APP,
        },
    },
};
use windows_core::{BOOL, HRESULT, Ref, Result, implement};

/// Paths on the server.
type Dragged = Vec<(Vec<u8>, Entry)>;

/// What is dragged, and the file in the tree with which it began.
pub struct Source {
    pub runtime: Handle,
    pub connection: Arc<Connection>,
    pub id: u32,
    pub files: Dragged,
}

/// The thread for dragging, and what it shall drag for which thread of a window.
struct Dragger {
    id: u32,
    orders: Mutex<mpsc::Sender<(Source, u32)>>,
}

/// Has to be called on the thread of the window while the left button is down.
pub fn start(source: Source) {
    static DRAGGER: OnceLock<Option<Dragger>> = OnceLock::new();
    let Some(dragger) = DRAGGER.get_or_init(dragger) else {
        return;
    };
    let window = unsafe { GetCurrentThreadId() };
    if dragger
        .orders
        .lock()
        .unwrap()
        .send((source, window))
        .is_ok()
    {
        let _ = unsafe { PostThreadMessageW(dragger.id, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

/// Starts the thread, which stays until the program ends.
fn dragger() -> Option<Dragger> {
    let (orders, received) = mpsc::channel::<(Source, u32)>();
    let (started, id) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        if OleInitialize(None).is_err() {
            return;
        }
        let mut message = MSG::default();
        // Asking for messages gives the thread a queue, without which it would get none.
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let _ = started.send(GetCurrentThreadId());
        // The Explorer goes on reading after the drop, and its questions come as messages as well.
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if message.hwnd.is_invalid() && message.message == WM_APP {
                while let Ok((source, window)) = received.try_recv() {
                    drag(source, window);
                }
            } else {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    });
    Some(Dragger {
        id: id.recv().ok()?,
        orders: Mutex::new(orders),
    })
}

unsafe fn drag(source: Source, window: u32) {
    let (opened, files) = mpsc::sync_channel(1);
    let Source {
        runtime,
        connection,
        id,
        files: dragged,
    } = source;
    // This takes a moment, so it begins while the pointer is still on its way.
    let opening = connection.clone();
    runtime.spawn(async move {
        if let Ok(files) = Files::open(&opening).await {
            let _ = opened.send(Arc::new(files));
        }
    });
    let end = Rc::new(End::default());
    let data: IDataObject = Data {
        runtime,
        connection,
        files: RefCell::new(Err(files)),
        dragged: dragged.clone(),
        end: end.clone(),
        descriptor: unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) } as u16,
        contents: unsafe { RegisterClipboardFormatW(CFSTR_FILECONTENTS) } as u16,
        busy: Cell::new(false),
    }
    .into();
    let button: IDropSource = Button { end: end.clone() }.into();
    unsafe {
        // Shares the mouse with the window, where the button went down.
        let me = GetCurrentThreadId();
        let _ = AttachThreadInput(me, window, true);
        let mut effect = DROPEFFECT_NONE;
        let _ = DoDragDrop(&data, &button, DROPEFFECT_COPY, &mut effect);
        let _ = AttachThreadInput(me, window, false);
    }
    let below = end.below.take();
    let _ = slint::invoke_from_event_loop(move || {
        crate::drag_in::stop_watching(id, matches!(below, Some(Below::Inkeeper)));
        if let Some(Below::Folder(to)) = below {
            crate::come_to_front();
            with_shell(|shell| shell.dropped_outside(dragged, to));
        }
    });
}

/// How a drag ends. Only the thread for dragging knows it.
#[derive(Default)]
struct End {
    below: RefCell<Option<Below>>,
    /// Another program has got the files, and what the user says to that.
    dropped: Cell<bool>,
    allowed: Cell<Option<bool>>,
}

/// Asks the mouse itself, because the thread did not see the button go down.
fn is_button_down() -> bool {
    unsafe {
        let swapped = GetSystemMetrics(SM_SWAPBUTTON) != 0;
        let left = if swapped { VK_RBUTTON } else { VK_LBUTTON };
        GetAsyncKeyState(left.0.into()) < 0
    }
}

#[implement(IDropSource)]
struct Button {
    end: Rc<End>,
}

impl IDropSource_Impl for Button_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.0 & MK_LBUTTON.0 == 0 && !is_button_down() {
            let below = explorer::below_pointer();
            let is_known = !matches!(below, Below::Program);
            self.end.below.replace(Some(below));
            if is_known {
                return DRAGDROP_S_CANCEL;
            }
            self.end.dropped.set(true);
            DRAGDROP_S_DROP
        } else {
            S_OK
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

#[implement(IDataObject, IDataObjectAsyncCapability)]
struct Data {
    runtime: Handle,
    connection: Arc<Connection>,
    /// Where the way to the files comes from, until somebody has asked for it.
    files: RefCell<std::result::Result<Arc<Files>, mpsc::Receiver<Arc<Files>>>>,
    dragged: Dragged,
    end: Rc<End>,
    descriptor: u16,
    contents: u16,
    busy: Cell<bool>,
}

impl Data {
    /// Waits for the way to the files if it is not open yet.
    fn files(&self) -> Result<Arc<Files>> {
        let mut files = self.files.borrow_mut();
        if let Err(coming) = &*files {
            let opened = coming.recv().map_err(|_| STG_E_READFAULT)?;
            *files = Ok(opened);
        }
        match &*files {
            Ok(files) => Ok(files.clone()),
            Err(_) => Err(STG_E_READFAULT.into()),
        }
    }

    /// The names may be read while the pointer is on its way. After the drop the user has to agree,
    /// once for all files.
    fn is_allowed(&self) -> bool {
        if !self.end.dropped.get() {
            return true;
        }
        if let Some(allowed) = self.end.allowed.get() {
            return allowed;
        }
        let (sender, answer) = mpsc::channel();
        let dragged = self.dragged.clone();
        let _ = slint::invoke_from_event_loop(move || {
            crate::come_to_front();
            with_shell(|shell| shell.hand_over(&dragged, sender));
        });
        let allowed = wait_for(&answer);
        self.end.allowed.set(Some(allowed));
        allowed
    }

    fn formats(&self) -> [FORMATETC; 2] {
        [
            (self.descriptor, TYMED_HGLOBAL.0),
            (self.contents, TYMED_ISTREAM.0),
        ]
        .map(|(format, medium)| FORMATETC {
            cfFormat: format,
            ptd: std::ptr::null_mut(),
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: medium as u32,
        })
    }

    fn offers(&self, wanted: &FORMATETC) -> bool {
        self.formats().iter().any(|format| {
            format.cfFormat == wanted.cfFormat
                && format.tymed & wanted.tymed != 0
                && wanted.dwAspect == DVASPECT_CONTENT.0
        })
    }
}

/// Waits for the user. This thread shares its input with the window, so it has to go on taking its
/// messages, or nobody could answer.
fn wait_for(answer: &mpsc::Receiver<bool>) -> bool {
    let mut message = MSG::default();
    unsafe {
        let _ = ReleaseCapture();
        loop {
            match answer.recv_timeout(Duration::from_millis(15)) {
                Ok(answer) => return answer,
                Err(mpsc::RecvTimeoutError::Disconnected) => return false,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
}

/// The names of all files, as Windows wants them.
fn descriptors(items: &[Item]) -> Result<HGLOBAL> {
    let one = size_of::<FILEDESCRIPTORW>();
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, 4 + items.len() * one)?;
        let start = GlobalLock(memory).cast::<u8>();
        if start.is_null() {
            let _ = GlobalFree(Some(memory));
            return Err(windows_core::Error::from_thread());
        }
        start.cast::<u32>().write_unaligned(items.len() as u32);
        for (place, item) in items.iter().enumerate() {
            let to = start.add(4 + place * one).cast::<FILEDESCRIPTORW>();
            to.write_unaligned(descriptor(item));
        }
        let _ = GlobalUnlock(memory);
        Ok(memory)
    }
}

fn descriptor(item: &Item) -> FILEDESCRIPTORW {
    let mut about = FILEDESCRIPTORW {
        dwFileAttributes: FILE_ATTRIBUTE_NORMAL.0,
        ..Default::default()
    };
    let mut flags = FD_ATTRIBUTES.0 | FD_PROGRESSUI.0 | FD_UNICODE.0;
    // Those the system makes up in `/proc` claim to be empty, and a zip is not made yet.
    if item.size > 0 {
        flags |= FD_FILESIZE.0;
        about.nFileSizeHigh = (item.size >> 32) as u32;
        about.nFileSizeLow = item.size as u32;
    }
    if let Some(seconds) = item.modified {
        flags |= FD_WRITESTIME.0;
        // Windows counts parts of 100 ns since 1601.
        let time = (u64::from(seconds) + 11_644_473_600) * 10_000_000;
        about.ftLastWriteTime = FILETIME {
            dwLowDateTime: time as u32,
            dwHighDateTime: (time >> 32) as u32,
        };
    }
    about.dwFlags = flags as u32;
    let mut name = [0; 260];
    for (to, from) in name.iter_mut().zip(item.place.join("\\").encode_utf16()) {
        *to = from;
    }
    about.cFileName = name;
    about
}

impl IDataObject_Impl for Data_Impl {
    fn GetData(&self, wanted: *const FORMATETC) -> Result<STGMEDIUM> {
        let wanted = unsafe { wanted.as_ref() }.ok_or(E_POINTER)?;
        if !self.offers(wanted) {
            return Err(DV_E_FORMATETC.into());
        }
        if !self.is_allowed() {
            // Programs know this one and say nothing about it.
            return Err(HRESULT::from_win32(ERROR_CANCELLED.0).into());
        }
        let (tymed, u) = if wanted.cfFormat == self.descriptor {
            let items = self.dragged.iter();
            let items: Vec<Item> = items
                .map(|(path, entry)| stream::one(path, entry))
                .collect();
            let memory = descriptors(&items)?;
            (TYMED_HGLOBAL, STGMEDIUM_0 { hGlobal: memory })
        } else {
            let file = self.dragged.get(wanted.lindex.max(0) as usize);
            let (path, entry) = file.ok_or(DV_E_FORMATETC)?.clone();
            let connection = self.connection.clone();
            let stream = Content::read(&self.runtime, connection, self.files()?, path, entry);
            let pstm = ManuallyDrop::new(Some(stream));
            (TYMED_ISTREAM, STGMEDIUM_0 { pstm })
        };
        Ok(STGMEDIUM {
            tymed: tymed.0 as u32,
            u,
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(&self, _: *const FORMATETC, _: *mut STGMEDIUM) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, wanted: *const FORMATETC) -> HRESULT {
        match unsafe { wanted.as_ref() } {
            Some(wanted) if self.offers(wanted) => S_OK,
            Some(_) => DV_E_FORMATETC,
            None => E_POINTER,
        }
    }

    fn GetCanonicalFormatEtc(&self, _: *const FORMATETC, to: *mut FORMATETC) -> HRESULT {
        if let Some(to) = unsafe { to.as_mut() } {
            to.ptd = std::ptr::null_mut();
        }
        E_NOTIMPL
    }

    fn SetData(&self, _: *const FORMATETC, _: *const STGMEDIUM, _: BOOL) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, direction: u32) -> Result<IEnumFORMATETC> {
        // 1 asks for what can be read.
        if direction != 1 {
            return Err(E_NOTIMPL.into());
        }
        unsafe { SHCreateStdEnumFmtEtc(&self.formats()) }
    }

    fn DAdvise(&self, _: *const FORMATETC, _: u32, _: Ref<IAdviseSink>) -> Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _: u32) -> Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

/// Lets the Explorer copy in the background, so that it does not stand still for a large file.
impl IDataObjectAsyncCapability_Impl for Data_Impl {
    fn SetAsyncMode(&self, _: BOOL) -> Result<()> {
        Ok(())
    }

    fn GetAsyncMode(&self) -> Result<BOOL> {
        Ok(true.into())
    }

    fn StartOperation(&self, _: Ref<IBindCtx>) -> Result<()> {
        self.busy.set(true);
        Ok(())
    }

    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.busy.get().into())
    }

    fn EndOperation(&self, _: HRESULT, _: Ref<IBindCtx>, _: u32) -> Result<()> {
        self.busy.set(false);
        Ok(())
    }
}

/// Parts of a file on their way. `None` marks the end, so that a broken connection is not taken
/// for it.
type Part = Option<Vec<u8>>;

struct Sender(mpsc::SyncSender<Part>);

impl Write for Sender {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        // Fails once nobody reads any more, which ends the copy.
        let sent = self.0.send(Some(bytes.to_vec()));
        sent.map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The content of one file, read from front to back.
#[implement(IStream)]
struct Content {
    size: u64,
    parts: mpsc::Receiver<Part>,
    /// What has come, but nobody has taken yet.
    rest: RefCell<Vec<u8>>,
    at: Cell<u64>,
    ended: Cell<bool>,
}

impl Content {
    fn read(
        runtime: &Handle,
        connection: Arc<Connection>,
        files: Arc<Files>,
        path: Vec<u8>,
        entry: Entry,
    ) -> IStream {
        let (sender, parts) = mpsc::sync_channel(16);
        let item = stream::one(&path, &entry);
        let size = item.size;
        runtime.spawn(async move {
            let to = Sender(sender.clone());
            let progress = Progress::default();
            let is_whole = if entry.folder {
                let sent = send_zip(&connection, &files, &path, &entry, to, &progress);
                sent.await.is_ok()
            } else {
                stream::read(&files, &item, to).await.is_ok()
            };
            if is_whole {
                let _ = tokio::task::block_in_place(|| sender.send(None));
            }
        });
        Self {
            size,
            parts,
            rest: RefCell::default(),
            at: Cell::new(0),
            ended: Cell::new(false),
        }
        .into()
    }
}

impl ISequentialStream_Impl for Content_Impl {
    fn Read(&self, to: *mut core::ffi::c_void, length: u32, read: *mut u32) -> HRESULT {
        let mut rest = self.rest.borrow_mut();
        let length = length as usize;
        let mut result = S_OK;
        // Always as much as was asked for, because less means the end to some programs.
        while rest.len() < length && !self.ended.get() {
            match self.parts.recv() {
                Ok(Some(part)) => rest.extend(part),
                Ok(None) => self.ended.set(true),
                Err(_) => {
                    result = STG_E_READFAULT;
                    break;
                }
            }
        }
        let taken = if result == S_OK {
            rest.len().min(length)
        } else {
            0
        };
        unsafe {
            std::ptr::copy_nonoverlapping(rest.as_ptr(), to.cast::<u8>(), taken);
            if let Some(read) = read.as_mut() {
                *read = taken as u32;
            }
        }
        rest.drain(..taken);
        self.at.set(self.at.get() + taken as u64);
        if result == S_OK && taken < length {
            S_FALSE
        } else {
            result
        }
    }

    fn Write(&self, _: *const core::ffi::c_void, _: u32, _: *mut u32) -> HRESULT {
        STG_E_ACCESSDENIED
    }
}

impl IStream_Impl for Content_Impl {
    fn Seek(&self, by: i64, from: STREAM_SEEK, now: *mut u64) -> Result<()> {
        let at = self.at.get();
        // Only asking where it is, or going to where it is anyway.
        let stays = (from == STREAM_SEEK_CUR && by == 0)
            || (from == STREAM_SEEK_SET && u64::try_from(by) == Ok(at));
        if !stays {
            return Err(E_NOTIMPL.into());
        }
        if let Some(now) = unsafe { now.as_mut() } {
            *now = at;
        }
        Ok(())
    }

    fn SetSize(&self, _: u64) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn CopyTo(&self, to: Ref<IStream>, length: u64, read: *mut u64, wrote: *mut u64) -> Result<()> {
        let to = to.ok()?;
        let mut part = vec![0u8; 64 * 1024];
        let mut done = 0;
        while done < length {
            let wanted = (length - done).min(part.len() as u64) as u32;
            let mut taken = 0;
            self.Read(part.as_mut_ptr().cast(), wanted, &mut taken)
                .ok()?;
            unsafe { to.Write(part.as_ptr().cast(), taken, None) }.ok()?;
            done += u64::from(taken);
            if taken < wanted {
                break;
            }
        }
        for place in [read, wrote] {
            if let Some(place) = unsafe { place.as_mut() } {
                *place = done;
            }
        }
        Ok(())
    }

    fn Commit(&self, _: &STGC) -> Result<()> {
        Ok(())
    }

    fn Revert(&self) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Stat(&self, to: *mut STATSTG, _: &STATFLAG) -> Result<()> {
        let to = unsafe { to.as_mut() }.ok_or(E_POINTER)?;
        *to = STATSTG {
            r#type: STGTY_STREAM.0 as u32,
            cbSize: self.size,
            ..Default::default()
        };
        Ok(())
    }

    fn Clone(&self) -> Result<IStream> {
        Err(E_NOTIMPL.into())
    }
}
