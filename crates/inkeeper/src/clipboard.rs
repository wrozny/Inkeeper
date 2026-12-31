//! Files in the clipboard of Windows: those of the server that were copied here, so that the Explorer
//! can paste them, and those of this computer, to upload them.
//!
//! A test never touches the clipboard of the computer. There `INKEEPER_CLIPBOARD` names a file with the
//! paths that Windows would have.

use std::path::PathBuf;

#[cfg(windows)]
mod system {
    use super::PathBuf;
    use std::{ffi::OsString, os::windows::ffi::OsStringExt};
    use windows::Win32::{
        System::DataExchange::{
            CloseClipboard, GetClipboardData, GetClipboardOwner, IsClipboardFormatAvailable,
            OpenClipboard,
        },
        UI::{
            Shell::{DragQueryFileW, HDROP},
            WindowsAndMessaging::GetWindowThreadProcessId,
        },
    };

    /// `CF_HDROP`, a list of files.
    const FILES: u32 = 15;

    pub fn has_files() -> bool {
        unsafe { IsClipboardFormatAvailable(FILES) }.is_ok()
    }

    pub fn files() -> Vec<PathBuf> {
        let mut files = Vec::new();
        unsafe {
            if OpenClipboard(None).is_err() {
                return files;
            }
            if let Ok(data) = GetClipboardData(FILES) {
                let list = HDROP(data.0);
                for place in 0..DragQueryFileW(list, u32::MAX, None) {
                    let mut name = vec![0; DragQueryFileW(list, place, None) as usize + 1];
                    let length = DragQueryFileW(list, place, Some(&mut name)) as usize;
                    files.push(OsString::from_wide(&name[..length]).into());
                }
            }
            let _ = CloseClipboard();
        }
        files
    }

    /// The thread that has put into the clipboard what is there now.
    pub fn owner() -> u32 {
        unsafe {
            let window = GetClipboardOwner().unwrap_or_default();
            GetWindowThreadProcessId(window, None)
        }
    }
}

#[cfg(windows)]
pub use system::owner;

/// Paths of this computer that somebody has copied there.
pub fn files() -> Vec<PathBuf> {
    #[cfg(feature = "test-driver")]
    if !is_real() {
        let file = std::env::var_os("INKEEPER_CLIPBOARD").unwrap_or_default();
        let paths = std::fs::read_to_string(file).unwrap_or_default();
        return paths.lines().map(PathBuf::from).collect();
    }
    #[cfg(windows)]
    return system::files();
    #[cfg(not(windows))]
    Vec::new()
}

pub fn has_files() -> bool {
    #[cfg(windows)]
    if is_real() {
        return system::has_files();
    }
    !files().is_empty()
}

fn is_real() -> bool {
    !cfg!(feature = "test-driver")
        || std::env::var_os("INKEEPER_CLIPBOARD").is_some_and(|name| name == "real")
}

/// Offers files of the server to all programs.
#[cfg(windows)]
pub fn offer(source: crate::drag_out::Source) {
    if is_real() {
        crate::drag_out::offer(source);
    }
}

/// Whether what was offered last is still there, and nobody has copied anything else since.
pub fn is_ours() -> bool {
    #[cfg(windows)]
    if is_real() {
        return crate::drag_out::is_offered_by(system::owner());
    }
    files().is_empty()
}

/// Takes back what was offered. The server is not there any more to fetch it from.
pub fn forget() {
    #[cfg(windows)]
    if is_real() {
        crate::drag_out::take_back();
    }
}
