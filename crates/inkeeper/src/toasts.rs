//! The messages in the corner of the window.

use crate::{App, State, ToastKind, ToastRow};
use slint::{ComponentHandle, Global, ModelRc, SharedString, VecModel, Weak};
use std::rc::Rc;

pub struct Toasts {
    app: Weak<App>,
    rows: Vec<ToastRow>,
    last: i32,
}

impl Toasts {
    pub fn new(app: &App) -> Self {
        Self {
            app: app.as_weak(),
            rows: Vec::new(),
            last: 0,
        }
    }

    /// Shows a message. An older one of the same kind is replaced, so a problem that repeats does
    /// not fill the screen.
    pub fn show(&mut self, kind: ToastKind, detail: impl Into<SharedString>) {
        self.last += 1;
        self.rows.retain(|row| row.kind != kind);
        self.rows.push(ToastRow {
            id: self.last,
            kind,
            detail: detail.into(),
        });
        self.publish();
    }

    /// Removes a message and tells what it was about.
    pub fn dismiss(&mut self, id: i32) -> Option<ToastKind> {
        let place = self.rows.iter().position(|row| row.id == id)?;
        let row = self.rows.remove(place);
        self.publish();
        Some(row.kind)
    }

    /// Removes the message of a problem that is over.
    pub fn clear(&mut self, kind: ToastKind) {
        self.rows.retain(|row| row.kind != kind);
        self.publish();
    }

    fn publish(&self) {
        if let Some(app) = self.app.upgrade() {
            State::get(&app).set_toasts(ModelRc::from(Rc::new(VecModel::from(self.rows.clone()))));
        }
    }
}
