//! Finds out what is below the pointer: the desktop, a window of the Explorer or another program.

use std::path::PathBuf;
use windows::{
    Win32::{
        Foundation::{HWND, POINT},
        System::{
            Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, IServiceProvider},
            Variant::VARIANT,
        },
        UI::{
            Accessibility::{
                CUIAutomation, IUIAutomation, UIA_DataItemControlTypeId, UIA_ListItemControlTypeId,
            },
            Shell::{
                IFolderView, IPersistFolder2, IShellBrowser, IShellView, IShellWindows,
                SHGetPathFromIDListW, SID_STopLevelBrowser, ShellWindows,
            },
            WindowsAndMessaging::{
                GA_ROOT, GetAncestor, GetClassNameW, GetCursorPos, GetWindowThreadProcessId,
                IsChild, WindowFromPoint,
            },
        },
    },
    core::{Interface, Result},
};

pub enum Below {
    /// A window of this program.
    Inkeeper,
    Folder(PathBuf),
    /// Whatever it is, it does not show a folder.
    Program,
}

/// Needs a thread that has started COM.
pub fn below_pointer() -> Below {
    let mut point = POINT::default();
    unsafe {
        if GetCursorPos(&mut point).is_err() {
            return Below::Program;
        }
        let window = WindowFromPoint(point);
        let mut process = 0;
        GetWindowThreadProcessId(window, Some(&mut process));
        if process == std::process::id() {
            return Below::Inkeeper;
        }
        let folder = match class(GetAncestor(window, GA_ROOT)).as_str() {
            // The desktop is one or the other, depending on its wallpaper.
            "Progman" | "WorkerW" => dirs::desktop_dir(),
            _ => folder_of(window).unwrap_or_default(),
        };
        match folder {
            Some(folder) => Below::Folder(folder_in(point, &folder).unwrap_or(folder)),
            None => Below::Program,
        }
    }
}

unsafe fn class(window: HWND) -> String {
    let mut name = [0; 64];
    let length = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..length.max(0) as usize])
}

/// The folder in which the Explorer is, if this is the part of its window that shows the files.
/// Several tabs share a window, but only the one in front has its files below the pointer.
unsafe fn folder_of(window: HWND) -> Result<Option<PathBuf>> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_ALL)?;
        for place in 0..windows.Count()? {
            let view = || -> Result<IShellView> {
                let provider: IServiceProvider = windows.Item(&VARIANT::from(place))?.cast()?;
                let browser: IShellBrowser = provider.QueryService(&SID_STopLevelBrowser)?;
                browser.QueryActiveShellView()
            };
            // Some are no windows of the Explorer, or are just being closed.
            let Ok(view) = view() else { continue };
            let Ok(shown) = view.GetWindow() else {
                continue;
            };
            if shown == window || IsChild(shown, window).as_bool() {
                let folder: IPersistFolder2 = view.cast::<IFolderView>()?.GetFolder()?;
                let id = folder.GetCurFolder()?;
                let mut path = [0; 260];
                // Places such as "This PC" have none.
                let has_path = SHGetPathFromIDListW(id, &mut path).as_bool();
                CoTaskMemFree(Some(id.cast()));
                let length = path.iter().position(|unit| *unit == 0).unwrap_or(0);
                return Ok(has_path.then(|| String::from_utf16_lossy(&path[..length]).into()));
            }
        }
    }
    Ok(None)
}

/// The folder in this one whose icon is right below the pointer.
fn folder_in(point: POINT, folder: &std::path::Path) -> Option<PathBuf> {
    let name = unsafe { item_at(point) }.ok().flatten()?;
    let inner = folder.join(&name);
    // The name of an item is only text, so it must not lead anywhere else.
    let is_inside = inner.parent() == Some(folder) && inner.file_name()? == name.as_str();
    (is_inside && inner.is_dir()).then_some(inner)
}

unsafe fn item_at(point: POINT) -> Result<Option<String>> {
    unsafe {
        let automation: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_ALL)?;
        let walker = automation.ControlViewWalker()?;
        let mut element = automation.ElementFromPoint(point)?;
        // The icon and the text are parts of the item.
        for _ in 0..4 {
            let kind = element.CurrentControlType()?;
            if kind == UIA_ListItemControlTypeId || kind == UIA_DataItemControlTypeId {
                return Ok(Some(element.CurrentName()?.to_string()));
            }
            element = walker.GetParentElement(&element)?;
        }
    }
    Ok(None)
}
