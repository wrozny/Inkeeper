//! Files dragged from Windows into the tree. Windows tells which files, but not where the pointer
//! is, so that is looked up while they are above the window.

use crate::{App, with_shell};
use slint::{
    ComponentHandle, Timer, TimerMode,
    winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent},
};
use std::{cell::RefCell, path::PathBuf, rc::Rc, time::Duration};

#[derive(Default)]
struct Drag {
    above: Timer,
    dropped: Vec<PathBuf>,
}

pub fn listen(app: &App) {
    let drag = Rc::new(RefCell::new(Drag::default()));
    let weak = app.as_weak();
    app.window().on_winit_window_event(move |_, event| {
        match event {
            WindowEvent::HoveredFile(_) => {
                let weak = weak.clone();
                let look = move || {
                    if let Some(app) = weak.upgrade() {
                        let id = file_below(&app);
                        with_shell(|shell| shell.drag_over(id));
                    }
                };
                look();
                let every = Duration::from_millis(40);
                (drag.borrow().above).start(TimerMode::Repeated, every, look);
            }
            WindowEvent::HoveredFileCancelled => {
                drag.borrow().above.stop();
                with_shell(|shell| shell.drag_ended());
            }
            // One event for each file, right after each other.
            WindowEvent::DroppedFile(path) => {
                let mut open = drag.borrow_mut();
                open.above.stop();
                open.dropped.push(path.clone());
                if open.dropped.len() == 1 {
                    let id = weak.upgrade().map_or(0, |app| file_below(&app));
                    with_shell(|shell| shell.drag_over(id));
                    let drag = drag.clone();
                    Timer::single_shot(Duration::ZERO, move || {
                        let dropped = std::mem::take(&mut drag.borrow_mut().dropped);
                        with_shell(|shell| shell.drop_files(dropped));
                    });
                }
            }
            _ => {}
        }
        EventResult::Propagate
    });
}

#[cfg(windows)]
thread_local! {
    static WATCH: (Timer, RefCell<Option<slint::Weak<App>>>) = Default::default();
}

/// Files of the tree are on their way outside, but may come back. Windows tells nothing about that.
#[cfg(windows)]
pub fn watch(app: &App, id: u32) {
    let weak = app.as_weak();
    WATCH.with(|(timer, known)| {
        known.replace(Some(weak.clone()));
        timer.start(TimerMode::Repeated, Duration::from_millis(40), move || {
            if let Some(app) = weak.upgrade() {
                let over = file_below(&app);
                with_shell(|shell| shell.drag_within(id, over));
            }
        });
    });
}

/// They were dropped, perhaps back on the tree.
#[cfg(windows)]
pub fn stop_watching(id: u32, on_window: bool) {
    WATCH.with(|(timer, known)| {
        timer.stop();
        let app = known.take().and_then(|app| app.upgrade());
        let over = app.map_or(0, |app| file_below(&app));
        with_shell(|shell| {
            if on_window {
                shell.drag_within(id, over);
                shell.drop_within(id);
            } else {
                shell.drag_ended();
            }
        });
    });
}

/// The file in the tree below the pointer, 0 for none.
fn file_below(app: &App) -> u32 {
    let window = app.window();
    let place = window.with_winit_window(|window| window.inner_position().ok());
    let (Some(Some(place)), Some((x, y))) = (place, pointer()) else {
        return 0;
    };
    let scale = window.scale_factor();
    let (x, y) = ((x - place.x) as f32 / scale, (y - place.y) as f32 / scale);
    app.invoke_file_at(x, y).max(0) as u32
}

/// Where the pointer is on the screen, in pixels.
#[cfg(windows)]
fn pointer() -> Option<(i32, i32)> {
    let mut point = Default::default();
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut point) }.ok()?;
    Some((point.x, point.y))
}

#[cfg(not(windows))]
fn pointer() -> Option<(i32, i32)> {
    None
}
