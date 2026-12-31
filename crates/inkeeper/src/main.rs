// Debug builds keep the console, so that messages and panics can be seen.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod drag_in;
#[cfg(windows)]
mod drag_out;
#[cfg(windows)]
mod explorer;
mod history;
mod language;
mod link;
mod screen;
mod shell;
mod toasts;
mod tree;
mod work;

use shell::Shell;
use slint::{CloseRequestResponse, ComponentHandle};
use std::{cell::RefCell, rc::Rc, time::Duration};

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

/// Files were dropped on another window, and now there is a question in this one.
#[cfg(windows)]
fn come_to_front() {
    use slint::winit_030::WinitWindowAccessor;
    let app = with_shell(|shell| shell.app());
    if let Some(app) = app {
        app.window()
            .with_winit_window(|window| window.focus_window());
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let app = App::new()?;
    SHELL.set(Some(Shell::new(&app)));
    std::thread::spawn(inkeeper_core::pack::tidy_up);
    connect(&app);
    // The shortcuts work before anything was clicked. Showing the window would take the focus again.
    let weak = app.as_weak();
    slint::Timer::single_shot(Duration::ZERO, move || {
        if let Some(app) = weak.upgrade() {
            app.invoke_take_focus();
        }
    });
    app.run()?;
    // Says goodbye to the server before the program ends.
    with_shell(Shell::close);
    SHELL.take();
    #[cfg(windows)]
    drag_out::finish();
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

    // Closed by Windows, for example with Alt+F4.
    app.window().on_close_requested(|| {
        if with_shell(|s| s.may_quit()) {
            CloseRequestResponse::HideWindow
        } else {
            CloseRequestResponse::KeepWindowShown
        }
    });

    drag_in::listen(app);
    let actions = app.global::<Actions>();
    actions.on_may_quit(|| with_shell(|s| s.may_quit()));
    actions.on_leave(|| with_shell(Shell::leave));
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
    actions.on_select_more(|id, range| {
        with_shell(|s| {
            s.select_more(id as u32, range);
        })
    });
    actions.on_move_in_files(|key, page, more| {
        with_shell(|s| s.move_in_files(key, page as usize, more))
    });
    actions.on_search_files(|text| with_shell(|s| s.search_files(&text)));
    actions.on_download_files(|id| with_shell(|s| s.download_files(id as u32)));
    actions.on_remove_files(|id| with_shell(|s| s.remove_files(id as u32)));
    actions.on_extract_file(|id, own| with_shell(|s| s.extract_file(id as u32, own)));
    actions.on_pack_files(|id, tar| with_shell(|s| s.pack_files(id as u32, tar)));
    actions.on_look_into(|id| with_shell(|s| s.look_into(id as u32)));
    actions.on_folder_of(|path| match path.rsplit_once('/') {
        Some(("", _)) | None => "/".into(),
        Some((folder, _)) => folder.into(),
    });
    actions.on_is_folder_name(|name| name.ends_with('/'));
    actions.on_copy_files(|id| with_shell(|s| s.copy_files(id as u32)));
    actions.on_can_paste(|| with_shell(|s| s.can_paste()));
    actions.on_paste_files(|id| with_shell(|s| s.paste_files(id as u32)));
    actions.on_paths_of(|id| with_shell(|s| s.paths_of(id as u32)).into());
    actions.on_stop_looking(|| with_shell(Shell::stop_looking));
    actions.on_install_tool(|password| with_shell(|s| s.install_tool(password.into())));
    actions.on_use_name(|id, kind, text| with_shell(|s| s.use_name(id as u32, kind, &text)));
    actions.on_drag_within(|id, over| with_shell(|s| s.drag_within(id as u32, over as u32)));
    actions.on_drop_within(|id| with_shell(|s| s.drop_within(id as u32)));
    actions.on_drag_ended(|| with_shell(|s| s.drag_ended()));
    actions.on_answer_drop(|answer, never| with_shell(|s| s.answer_drop(answer, never)));
    actions.on_choose_asking(|asks| with_shell(|s| s.choose_asking(asks)));
    actions.on_choose_system_files(|shown| with_shell(|s| s.choose_system_files(shown)));
    actions.on_pick_uploads(|id, folders| with_shell(|s| s.pick_uploads(id as u32, folders)));
    #[cfg(windows)]
    actions.on_drag_out({
        let app = app.as_weak();
        move |id| {
            if let Some(app) = app.upgrade() {
                drag_in::watch(&app, id as u32);
            }
            with_shell(|s| s.drag_out(id as u32));
            // From now on the mouse belongs to Windows, so nobody else tells that the button is up.
            // Outside of everything, because it is no click.
            let app = app.clone();
            slint::Timer::single_shot(Duration::ZERO, move || {
                if let Some(app) = app.upgrade() {
                    let window = app.window();
                    let position = slint::LogicalPosition::new(-100., -100.);
                    window.dispatch_event(slint::platform::WindowEvent::PointerReleased {
                        position,
                        button: slint::platform::PointerEventButton::Left,
                    });
                    window.dispatch_event(slint::platform::WindowEvent::PointerExited);
                }
            });
        }
    });
    actions.on_cancel_work(|| with_shell(Shell::cancel_work));

    actions.on_look_at_setups(|| with_shell(Shell::look_at_setups));
    actions.on_switch_setup(|folder, on| with_shell(|s| s.switch_setup(&folder, on)));
    actions.on_open_console(|folder, off| with_shell(|s| s.open_console(&folder, &off)));
    actions.on_delete_setup(|folder, files| with_shell(|s| s.delete_setup(&folder, files)));
    actions.on_set_boot(|folder, on| with_shell(|s| s.set_boot(&folder, on)));
    actions.on_open_ports(|folder| with_shell(|s| s.open_ports(&folder)));
    actions.on_check_ports(|folder| with_shell(|s| s.check_ports(&folder)));
    actions.on_put_site(|draft| with_shell(|s| s.put_site(&draft)));
    actions.on_go_on_with_task(|password| with_shell(|s| s.go_on_with_task(&password)));
    actions.on_place_of_setup(|folder, all| {
        let place = slint::Model::iter(&all).position(|one| one.folder == folder);
        place.map_or(-1, |place| place as i32)
    });
    actions.on_forget_task(|| with_shell(Shell::forget_task));
    actions.on_look_at_options(|folder| with_shell(|s| s.look_at_options(&folder)));
    actions.on_save_options(|folder, options, restart| {
        with_shell(|s| s.save_options(&folder, &options, restart))
    });
    actions.on_pick_mods(|folder| with_shell(|s| s.pick_mods(&folder)));
    actions.on_update_setup(|folder, version| with_shell(|s| s.update_setup(&folder, version)));
    actions.on_find_versions(|project, folder| {
        with_shell(|s| s.find_versions(project as u32, &folder))
    });
    actions.on_look_at_backups(|folder| with_shell(|s| s.look_at_backups(&folder)));
    actions.on_back_up(|folder| with_shell(|s| s.back_up(&folder)));
    actions.on_restore_backup(|backup| with_shell(|s| s.restore_backup(&backup)));
    actions.on_delete_backup(|backup| with_shell(|s| s.delete_backup(&backup)));
    actions.on_keep_backups(|folder, most| with_shell(|s| s.keep_backups(&folder, most as u32)));
    actions.on_look_at_mods(|folder| with_shell(|s| s.look_at_mods(&folder)));
    actions.on_find_mods(|text| with_shell(|s| s.find_mods(&text)));
    actions.on_switch_mod(|folder, file, on| with_shell(|s| s.switch_mod(&folder, &file, on)));
    actions.on_find_games(|kind| with_shell(|s| s.find_games(kind as usize)));
    actions.on_search_projects(|text, folder| with_shell(|s| s.search_projects(&text, &folder)));
    actions.on_memory_for(|kind| with_shell(|s| s.memory_for(kind as usize)).into());
    actions.on_megabytes(|text| shell::megabytes(&text).min(i32::MAX as u32) as i32);
    actions.on_create_setup(|draft| with_shell(|s| s.create_setup(draft)));
    actions.on_add_mod(|folder, project, version, name| {
        with_shell(|s| s.add_mod(&folder, project as u32, version, name.into()))
    });
    actions.on_save_key(|key| with_shell(|s| s.save_key(&key)));
    actions.on_forget_key(|| with_shell(Shell::forget_key));

    actions.on_look_at_grant(|id| with_shell(|s| s.look_at_grant(id as u32)));
    actions.on_look_at_setup_grant(|folder| with_shell(|s| s.look_at_setup_grant(&folder)));
    actions.on_set_grant(|id, path, level| with_shell(|s| s.set_grant(id as u32, &path, level)));
    actions.on_look_for_agents(|| with_shell(|s| s.look_for_agents()));
    actions.on_choose_access(|id, place| with_shell(|s| s.choose_access(id as u32, place)));

    actions.on_edit_file(|id| with_shell(|s| s.edit_file(id as u32)));
    actions.on_save_file(|text, anyway, admin, password| {
        with_shell(|s| {
            // The question what to do with the text may have been closed without an answer.
            s.stay();
            s.save_file(text.into(), anyway, admin, password.into())
        })
    });
    actions.on_save_and_go_on(|text| with_shell(|s| s.save_and_go_on(text.into())));
    actions.on_drop_and_go_on(|| with_shell(Shell::drop_and_go_on));
    actions.on_stay(|| with_shell(Shell::stay));
    actions.on_reload_file(|| with_shell(Shell::reload_file));
    actions.on_close_file(|| with_shell(Shell::close_file));
    actions.on_find(|text, wanted, from, back| {
        let found = shell::find(&text, &wanted, from.max(0) as usize, back);
        found.map_or(Found { start: -1, end: -1 }, |(start, end)| Found {
            start: start as i32,
            end: end as i32,
        })
    });
    actions.on_insert_tab(|text, start, end| {
        let (start, end) = (start.max(0) as usize, end.max(0) as usize);
        match (text.get(..start), text.get(end..)) {
            (Some(before), Some(after)) => format!("{before}\t{after}").into(),
            _ => text,
        }
    });
    let history = Rc::new(RefCell::new(history::History::default()));
    let same = history.clone();
    actions.on_start_history(move |text| same.borrow_mut().start(text));
    let same = history.clone();
    actions.on_note_change(move |text| same.borrow_mut().note(text));
    actions.on_undo(move |again| {
        let step = history.borrow_mut().step(again);
        step.map_or(Undone::default(), |(text, at)| Undone {
            found: true,
            text,
            at: at as i32,
        })
    });
    actions.on_count_lines(|text| text.matches('\n').count() as i32 + 1);
    actions.on_line_numbers(|first, count| {
        let numbers: String = (first..first + count)
            .map(|line| format!("{line}\n"))
            .collect();
        numbers.trim_end().into()
    });

    actions.on_new_terminal(|id| with_shell(|s| s.new_terminal(id as u32)));
    actions.on_open_terminal(|id| with_shell(|s| s.open_terminal(id)));
    actions.on_leave_terminal(|id| with_shell(|s| s.leave_terminal(id)));
    actions.on_close_terminal(|id| with_shell(|s| s.close_terminal(id)));
    actions.on_answer_paste(|yes| with_shell(|s| s.answer_paste(yes)));
    actions.on_keep_sizes(|files, terminal| with_shell(|s| s.keep_sizes(files, terminal)));
    actions.on_resize_terminal(|columns, lines| with_shell(|s| s.resize_terminal(columns, lines)));
    actions.on_terminal_key(|key| with_shell(|s| s.terminal_key(key)));
    actions.on_paste_in_terminal(|text| with_shell(|s| s.paste_in_terminal(&text)));
    actions.on_scroll_terminal(|lines| with_shell(|s| s.scroll_terminal(lines)));
    actions.on_page_terminal(|up| with_shell(|s| s.page_terminal(up)));
    actions.on_select_in_terminal(|column, line, clicks| {
        with_shell(|s| s.select_in_terminal(column, line, clicks))
    });
    actions.on_select_all_in_terminal(|| with_shell(Shell::select_all_in_terminal));
    actions.on_take_selection(|| with_shell(Shell::take_selection).into());
    actions.on_draw_terminal(|| with_shell(Shell::draw_terminal));
    actions.on_pick_downloads(|| with_shell(Shell::pick_downloads));
    actions.on_refresh_files(|| with_shell(Shell::refresh_files));
}
