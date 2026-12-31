//! Drags files of the server out of the window, for example into a folder of the Explorer, and offers
//! those that were copied to whoever pastes them.
//!
//! Where they are dropped decides how they get there. The desktop and the windows of the Explorer show
//! a folder, so nothing is handed over: Inkeeper asks and then copies by itself. Any other program is
//! offered files that do not exist on this computer yet: their names first, and what is in them only
//! once they are dropped and the user has agreed. A folder is offered as a zip.
//!
//! In the clipboard it is the same, only that nobody asks, because whoever pastes has decided already, and
//! that a folder is offered with everything in it: the Explorer cuts files down to the size it was told, and
//! that of a zip is not known before.
//!
//! All of it happens on a thread of its own, because the other program asks that thread for every part
//! of a file, and the window has to stay quick meanwhile.

use crate::{
    explorer::{self, Below},
    with_shell,
};
use inkeeper_core::{
    connection::Connection,
    files::{Entry, Files, Problem},
    pack::send_zip,
    stream::{self, Item},
    transfer::Progress,
};
use std::{
    cell::{Cell, RefCell},
    io::{self, Write},
    mem::ManuallyDrop,
    rc::Rc,
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};
use tokio::runtime::Handle;
use windows::Win32::{
    Foundation::{
        DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, DV_E_FORMATETC,
        E_NOTIMPL, E_POINTER, ERROR_CANCELLED, ERROR_FILENAME_EXCED_RANGE, FILETIME, GlobalFree,
        HGLOBAL, LPARAM, OLE_E_ADVISENOTSUPPORTED, S_FALSE, S_OK, STG_E_ACCESSDENIED,
        STG_E_READFAULT, WPARAM,
    },
    Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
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
            IDropSource_Impl, OleInitialize, OleSetClipboard,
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

enum Order {
    /// For this thread of a window.
    Drag(Source, u32),
    /// Into the clipboard.
    Offer(Source),
    /// Out of it again, if they are still there.
    TakeBack,
    /// Tells when everything before it is done.
    Tell(mpsc::Sender<()>),
}

/// The thread for dragging, and what it shall do.
struct Dragger {
    id: u32,
    orders: Mutex<mpsc::Sender<Order>>,
}

static DRAGGER: OnceLock<Option<Dragger>> = OnceLock::new();
/// Copied files that are on their way into the clipboard.
static OFFERING: AtomicUsize = AtomicUsize::new(0);

fn order(order: Order) {
    let Some(dragger) = DRAGGER.get_or_init(dragger) else {
        return;
    };
    if dragger.orders.lock().unwrap().send(order).is_ok() {
        let _ = unsafe { PostThreadMessageW(dragger.id, WM_APP, WPARAM(0), LPARAM(0)) };
    }
}

/// Has to be called on the thread of the window while the left button is down.
pub fn start(source: Source) {
    order(Order::Drag(source, unsafe { GetCurrentThreadId() }));
}

/// Puts files into the clipboard, instead of whatever is there.
pub fn offer(source: Source) {
    OFFERING.fetch_add(1, Ordering::AcqRel);
    order(Order::Offer(source));
}

pub fn take_back() {
    order(Order::TakeBack);
}

/// Whether the clipboard still has what was offered, when this thread has filled it last.
pub fn is_offered_by(thread: u32) -> bool {
    let dragger = DRAGGER.get().and_then(Option::as_ref);
    OFFERING.load(Ordering::Acquire) > 0 || dragger.is_some_and(|one| one.id == thread)
}

/// Before the program ends: nothing may stay in the clipboard that only this program could deliver.
pub fn finish() {
    if DRAGGER.get().is_some() {
        let (sender, done) = mpsc::channel();
        order(Order::Tell(sender));
        // Somebody may just be pasting, and that can take long.
        let _ = done.recv_timeout(Duration::from_millis(500));
    }
}

/// Starts the thread, which stays until the program ends.
fn dragger() -> Option<Dragger> {
    let (orders, received) = mpsc::channel::<Order>();
    let (started, id) = mpsc::channel();
    std::thread::spawn(move || unsafe {
        if OleInitialize(None).is_err() {
            return;
        }
        let mut message = MSG::default();
        // Asking for messages gives the thread a queue, without which it would get none.
        let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
        let _ = started.send(GetCurrentThreadId());
        let mut offered: Option<IDataObject> = None;
        // The Explorer goes on reading after the drop, and its questions come as messages as well.
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if !message.hwnd.is_invalid() || message.message != WM_APP {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
            // After every message, because a drag takes those away that come with an order.
            while let Ok(order) = received.try_recv() {
                match order {
                    Order::Drag(source, window) => drag(source, window),
                    Order::Offer(source) => {
                        offered = put_into_clipboard(source);
                        OFFERING.fetch_sub(1, Ordering::AcqRel);
                    }
                    Order::TakeBack => {
                        if offered.take().is_some()
                            && crate::clipboard::owner() == GetCurrentThreadId()
                        {
                            let _ = OleSetClipboard(None);
                        }
                    }
                    Order::Tell(done) => {
                        let _ = done.send(());
                    }
                }
            }
        }
    });
    Some(Dragger {
        id: id.recv().ok()?,
        orders: Mutex::new(orders),
    })
}

fn put_into_clipboard(source: Source) -> Option<IDataObject> {
    let data = data(source, Rc::default(), true);
    // Only one program at a time can open it, and some look into it whenever it changes.
    for _ in 0..10 {
        if unsafe { OleSetClipboard(&data) }.is_ok() {
            return Some(data);
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    None
}

fn data(source: Source, end: Rc<End>, copied: bool) -> IDataObject {
    let Source {
        runtime,
        connection,
        files,
        ..
    } = source;
    Data {
        way: RefCell::new(Way::open(&runtime, connection)),
        runtime,
        dragged: RefCell::new(files),
        end,
        copied,
        inside: RefCell::default(),
        descriptor: unsafe { RegisterClipboardFormatW(CFSTR_FILEDESCRIPTORW) } as u16,
        contents: unsafe { RegisterClipboardFormatW(CFSTR_FILECONTENTS) } as u16,
        busy: Cell::default(),
    }
    .into()
}

unsafe fn drag(source: Source, window: u32) {
    let (id, dragged) = (source.id, source.files.clone());
    let end = Rc::new(End::default());
    let data = data(source, end.clone(), false);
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

/// The way to the files of the server. It takes a moment to open, so it begins before anybody asks.
struct Way {
    connection: Arc<Connection>,
    files: std::result::Result<Arc<Files>, mpsc::Receiver<Arc<Files>>>,
}

impl Way {
    fn open(runtime: &Handle, connection: Arc<Connection>) -> Self {
        let (opened, files) = mpsc::sync_channel(1);
        let opening = connection.clone();
        runtime.spawn(async move {
            if let Ok(files) = Files::open(&opening).await {
                let _ = opened.send(Arc::new(files));
            }
        });
        Self {
            connection,
            files: Err(files),
        }
    }
}

/// What was found last in the copied files.
struct Inside {
    items: Vec<Item>,
    when: Instant,
    /// A large folder needs its time, and is not looked through anew for every question.
    took: Duration,
}

#[implement(IDataObject, IDataObjectAsyncCapability)]
struct Data {
    runtime: Handle,
    way: RefCell<Way>,
    dragged: RefCell<Dragged>,
    end: Rc<End>,
    /// They are in the clipboard, where they can be for hours.
    copied: bool,
    inside: RefCell<Option<Inside>>,
    descriptor: u16,
    contents: u16,
    /// Since when somebody has been copying in the background.
    busy: Cell<Option<Instant>>,
}

impl Data {
    /// Waits for the way to the files if it is not open yet.
    fn way(&self) -> Result<(Arc<Connection>, Arc<Files>)> {
        let mut way = self.way.borrow_mut();
        if self.copied && way.connection.is_over() {
            // The window may be connected again.
            let (sender, answer) = mpsc::channel();
            let _ = slint::invoke_from_event_loop(move || {
                let _ = sender.send(with_shell(|shell| shell.connection_now()));
            });
            let connection = answer.recv().ok().flatten().ok_or(STG_E_READFAULT)?;
            *way = Way::open(&self.runtime, connection);
        }
        let files = match &way.files {
            Ok(files) => files.clone(),
            Err(coming) => coming.recv().map_err(|_| STG_E_READFAULT)?,
        };
        way.files = Ok(files.clone());
        Ok((way.connection.clone(), files))
    }

    /// Everything that was copied, as it is now. It may have changed since, and whoever pastes relies on the
    /// sizes. Some programs ask several times in a row, and while one is pasting, the order has to stay.
    fn look(&self) -> Result<()> {
        let mut inside = self.inside.borrow_mut();
        if let Some(Inside { when, took, .. }) = &*inside {
            let in_use = self.busy.get().is_some_and(|since| since <= *when);
            if in_use || when.elapsed() < Duration::from_secs(1).max(*took * 4) {
                return Ok(());
            }
        }
        let start = Instant::now();
        let (_, files) = self.way()?;
        let mut copied = self.dragged.borrow_mut();
        let items = self.runtime.block_on(async {
            files.refresh(&mut copied).await;
            let mut items = Vec::new();
            for (path, entry) in copied.iter() {
                items.extend(stream::items(&files, path, entry).await?);
            }
            Ok::<_, Problem>(items)
        });
        let items = items.map_err(|_| STG_E_READFAULT)?;
        // Windows has no room for more, and part of a name would be another file.
        let is_long = |item: &Item| item.place.join("\\").encode_utf16().count() > 259;
        if items.iter().any(is_long) {
            return Err(HRESULT::from_win32(ERROR_FILENAME_EXCED_RANGE.0).into());
        }
        *inside = Some(Inside {
            items,
            when: Instant::now(),
            took: start.elapsed(),
        });
        Ok(())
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
        let dragged = self.dragged.borrow().clone();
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
        dwFileAttributes: if item.folder {
            FILE_ATTRIBUTE_DIRECTORY.0
        } else {
            FILE_ATTRIBUTE_NORMAL.0
        },
        ..Default::default()
    };
    let mut flags = FD_ATTRIBUTES.0 | FD_PROGRESSUI.0 | FD_UNICODE.0;
    // Those the system makes up in `/proc` claim to be empty, and a zip is not made yet.
    if item.size > 0 && !item.folder {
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
            let memory = if self.copied {
                self.look()?;
                let inside = self.inside.borrow();
                descriptors(inside.as_ref().map_or(&[], |one| &one.items))?
            } else {
                let dragged = self.dragged.borrow();
                let items = dragged.iter().map(|(path, entry)| stream::one(path, entry));
                descriptors(&items.collect::<Vec<_>>())?
            };
            (TYMED_HGLOBAL, STGMEDIUM_0 { hGlobal: memory })
        } else {
            let place = wanted.lindex.max(0) as usize;
            let (item, zipped) = if self.copied {
                let inside = self.inside.borrow();
                let item = (inside.as_ref()).and_then(|one| one.items.get(place));
                let item = item.filter(|item| !item.folder);
                (item.ok_or(DV_E_FORMATETC)?.clone(), None)
            } else {
                let dragged = self.dragged.borrow();
                let (path, entry) = dragged.get(place).ok_or(DV_E_FORMATETC)?;
                let zipped = entry.folder.then(|| entry.clone());
                (stream::one(path, entry), zipped)
            };
            let (connection, files) = self.way()?;
            let stream = Content::read(&self.runtime, connection, files, item, zipped);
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
        self.busy.set(Some(Instant::now()));
        Ok(())
    }

    fn InOperation(&self) -> Result<BOOL> {
        Ok(self.busy.get().is_some().into())
    }

    fn EndOperation(&self, _: HRESULT, _: Ref<IBindCtx>, _: u32) -> Result<()> {
        self.busy.set(None);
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
        item: Item,
        zipped: Option<Entry>,
    ) -> IStream {
        let (sender, parts) = mpsc::sync_channel(16);
        let size = item.size;
        runtime.spawn(async move {
            let to = Sender(sender.clone());
            let progress = Progress::default();
            let is_whole = if let Some(entry) = zipped {
                let sent = send_zip(&connection, &files, &item.path, &entry, to, &progress);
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
