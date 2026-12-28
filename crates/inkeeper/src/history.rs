//! What was changed in the editor, to undo it. The text field of Slint has such a list too, but forgets
//! all of it whenever the program puts something into the text, for example a tab.

use slint::SharedString;

/// All texts of the list together. The oldest changes are forgotten first.
const LIMIT: usize = 32 * 1024 * 1024;

#[derive(Default)]
pub struct History {
    text: SharedString,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

#[derive(Debug)]
struct Edit {
    at: usize,
    removed: String,
    added: String,
}

impl Edit {
    /// Makes one change of two when the user goes on typing or deleting, word by word.
    fn goes_on(&mut self, next: &Edit) -> bool {
        let is_short = |text: &str| text.chars().count() <= 1;
        if !is_short(&next.added) || !is_short(&next.removed) {
            return false;
        }
        let begins = |text: &str| !text.starts_with(char::is_whitespace);
        if next.removed.is_empty()
            && !self.added.is_empty()
            && !(self.added.ends_with(char::is_whitespace) && begins(&next.added))
            && next.at == self.at + self.added.len()
        {
            self.added.push_str(&next.added);
            return true;
        }
        if next.added.is_empty() && self.added.is_empty() && !self.removed.starts_with('\n') {
            if next.at + next.removed.len() == self.at {
                self.at = next.at;
                self.removed.insert_str(0, &next.removed);
                return true;
            }
            if next.at == self.at && !self.removed.ends_with('\n') {
                self.removed.push_str(&next.removed);
                return true;
            }
        }
        false
    }
}

impl History {
    /// Another file is open.
    pub fn start(&mut self, text: SharedString) {
        *self = Self {
            text,
            ..Self::default()
        };
    }

    /// The text is another one now. Finds out what has changed.
    pub fn note(&mut self, text: SharedString) {
        let (old, new) = (self.text.as_str(), text.as_str());
        if old == new {
            return;
        }
        let same = |(a, b): &(u8, u8)| a == b;
        let mut start = old.bytes().zip(new.bytes()).take_while(same).count();
        while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
            start -= 1;
        }
        let rest = old[start..].bytes().rev().zip(new[start..].bytes().rev());
        let mut end = rest.take_while(same).count();
        while !old.is_char_boundary(old.len() - end) || !new.is_char_boundary(new.len() - end) {
            end -= 1;
        }
        let edit = Edit {
            at: start,
            removed: old[start..old.len() - end].to_owned(),
            added: new[start..new.len() - end].to_owned(),
        };
        self.redo.clear();
        if !self.undo.last_mut().is_some_and(|last| last.goes_on(&edit)) {
            self.undo.push(edit);
        }
        let size = |edit: &Edit| edit.removed.len() + edit.added.len();
        let mut all: usize = self.undo.iter().map(size).sum();
        while all > LIMIT && self.undo.len() > 1 {
            all -= size(&self.undo.remove(0));
        }
        self.text = text;
    }

    /// Takes back the last change, or with `again` makes the last one that was taken back once more.
    /// Returns the text and where the cursor belongs.
    pub fn step(&mut self, again: bool) -> Option<(SharedString, usize)> {
        let (from, to) = if again {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let edit = from.pop()?;
        let (old, new) = if again {
            (&edit.removed, &edit.added)
        } else {
            (&edit.added, &edit.removed)
        };
        let (before, after) = (&self.text[..edit.at], &self.text[edit.at + old.len()..]);
        let cursor = edit.at + new.len();
        self.text = [before, new, after].concat().into();
        to.push(edit);
        Some((self.text.clone(), cursor))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let mut history = History::default();
        history.start("one\n".into());
        let texts = [
            "oneż\n",
            "oneżó\n",
            "oneżó\t\n",
            "oneżó\t\n\n",
            "oneżó\t\na\n",
            "a\n",
            "\n",
            "",
            "pasted\ntext",
            "pasted\ntex",
            "pasted\nte",
            "pasted\nta",
        ];
        for text in texts {
            history.note(text.into());
        }
        let mut seen = Vec::new();
        while let Some((text, cursor)) = history.step(false) {
            assert!(text.is_char_boundary(cursor));
            seen.push(text.to_string());
        }
        // What is typed or deleted in one go is one step.
        let expected = [
            "pasted\nte",
            "pasted\ntext",
            "",
            "a\n",
            "oneżó\t\na\n",
            "oneżó\t\n\n",
            "oneżó\t\n",
            "one\n",
        ];
        assert_eq!(seen, expected);
        let mut last = None;
        while let Some((text, _)) = history.step(true) {
            last = Some(text);
        }
        assert_eq!(last.as_deref(), texts.last().copied());

        // After something new there is no way back to what was undone.
        history.step(false);
        history.note("new".into());
        assert!(history.step(true).is_none());
        history.start("x".into());
        assert!(history.step(false).is_none());
    }
}
