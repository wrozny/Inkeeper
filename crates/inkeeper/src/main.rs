// Debug builds keep the console, so that messages and panics can be seen.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod downloads;
mod language;
mod link;
mod shell;
mod toasts;
mod tree;

use shell::Shell;
use slint::ComponentHandle;
use std::cell::RefCell;

slint::include_modules!();

thread_local! {
    /// Lives on the UI thread only; other threads reach it through the event loop.
    static SHELL: RefCell<Option<Shell>> = const { RefCell::new(None) };
}

fn with_shell<T: Default>(action: impl FnOnce(&mut Shell) -> T) -> T {
    SHELL
        .with_borrow_mut(|shell| shell.as_mut().map(action))
        .unwrap_or_default()
}

fn main() -> Result<(), slint::PlatformError> {
    let app = App::new()?;
    SHELL.set(Some(Shell::new(&app)));
    connect(&app);
    app.run()?;
    // Says goodbye to the server before the program ends.
    with_shell(Shell::disconnect);
    SHELL.take();
    Ok(())
}

fn connect(app: &App) {
    app.on_minimize({
        let app = app.as_weak();
        move || {
            app.upgrade()
                .into_iter()
                .for_each(|app| app.window().set_minimized(true))
        }
    });

    let actions = app.global::<Actions>();
    actions.on_choose_language(|place| with_shell(|s| s.choose_language(place as usize)));
    actions.on_choose_theme(|place| with_shell(|s| s.choose_theme(place as usize)));
    actions.on_toast_action(|id| with_shell(|s| s.toast_action(id)));
    actions.on_dismiss_toast(|id| with_shell(|s| s.dismiss_toast(id)));

    actions.on_open_server(|id| with_shell(|s| s.open_server(id as u32)));
    actions.on_edit_server(|id| with_shell(|s| s.edit_server(id as u32)));
    actions.on_save_server(|draft| with_shell(|s| s.save_server(draft)));
    actions.on_remove_server(|id| with_shell(|s| s.remove_server(id as u32)));
    actions.on_pick_key(|typed| with_shell(|s| s.pick_key(&typed)));
    actions.on_connect(|| with_shell(Shell::connect));
    actions.on_disconnect(|| with_shell(Shell::disconnect));
    actions.on_use_passphrase(|passphrase| with_shell(|s| s.use_passphrase(passphrase.into())));
    actions.on_trust_server(|| with_shell(Shell::trust_server));

    actions.on_select_file(|id| {
        with_shell(|s| {
            s.select_file(id as u32);
        })
    });
    actions.on_select_row(|| with_shell(|s| s.select_row()));
    actions.on_toggle_folder(|id| with_shell(|s| s.toggle_folder(id as u32)));
    actions.on_move_in_files(|key, page| with_shell(|s| s.move_in_files(key, page as usize)));
    actions.on_search_files(|text| with_shell(|s| s.search_files(&text)));
    actions.on_download_file(|id| with_shell(|s| s.download_file(id as u32)));
    actions.on_cancel_download(|| with_shell(Shell::cancel_download));
    actions.on_pick_downloads(|| with_shell(Shell::pick_downloads));
    actions.on_refresh_files(|| with_shell(Shell::refresh_files));
}
