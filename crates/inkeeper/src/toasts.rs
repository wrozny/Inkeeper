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
        self.add(ToastRow {
            kind,
            detail: detail.into(),
            ..Default::default()
        });
    }

    /// Shows a message that says more than its kind and a detail. It gets its number here.
    pub fn add(&mut self, row: ToastRow) {
        self.last += 1;
        self.rows.retain(|old| old.kind != row.kind);
        self.rows.push(ToastRow {
            id: self.last,
            ..row
        });
        self.publish();
    }

    /// Adds to a message of the same kind if one is there, so that nothing is lost when several things
    /// go wrong one after the other.
    pub fn pile(&mut self, mut row: ToastRow) {
        if let Some(old) = self.rows.iter().find(|old| old.kind == row.kind) {
            row.count += old.count;
            row.detail = piled(&old.detail, &row.detail).into();
        }
        self.add(row);
    }

    pub fn shows(&self, kind: ToastKind) -> bool {
        self.rows.iter().any(|row| row.kind == kind)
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

/// As many lines of a list as fit into a message.
pub fn first_lines(text: &str) -> String {
    const MOST: usize = 8;
    let mut lines: Vec<&str> = text.lines().take(MOST + 1).collect();
    if lines.len() > MOST {
        lines[MOST] = "…";
    }
    lines.join("\n")
}

/// Both, but no line twice.
fn piled(old: &str, new: &str) -> String {
    let more = new
        .lines()
        .filter(|line| !old.lines().any(|one| one == *line));
    let all: Vec<&str> = old.lines().chain(more).collect();
    first_lines(&all.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_end() {
        assert_eq!(piled("a", "a"), "a");
        assert_eq!(piled("folder\na", "folder\nb"), "folder\na\nb");
        let many = piled("1\n2\n3\n4\n5\n6\n7", "8\n9");
        assert_eq!(many, "1\n2\n3\n4\n5\n6\n7\n8\n…");
        assert_eq!(piled(&many, "10"), many);
    }
}
