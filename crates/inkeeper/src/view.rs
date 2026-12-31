//! What the editor shows of a text: which lines are in sight, the cursor and the selection, and what keys
//! and the mouse do. What needs a part of the file that is not here waits until that has come.

use crate::document::{Document, Place, Stop};
use slint::platform::Key;
use std::ops::Range;

/// This much of a file is read at once, without waiting until somebody gets there.
const AT_ONCE: u64 = 32 * 1024 * 1024;
/// How much of the text on the server stays in memory.
const KEPT: usize = 64 * 1024 * 1024;
/// What is read in one go, and at the beginning, so that something shows soon.
const PART: u64 = 4 * 1024 * 1024;
pub const FIRST: u64 = 512 * 1024;
/// So many lines before the end of what is known the next part is read.
const AHEAD: usize = 2000;
/// Columns beside the cursor that stay in sight.
const ROOM: f64 = 4.;
/// The end of a text, wherever that will be.
const END: usize = usize::MAX;
/// What the clipboard gets at most.
const COPIED: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Left,
    Right,
    WordLeft,
    WordRight,
    Up,
    Down,
    PageUp,
    PageDown,
    LineStart,
    LineEnd,
    Start,
    End,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    /// With `true` the selection grows.
    Move(Step, bool),
    Type(String),
    /// Deletes the selection, or up to where this step leads.
    Delete(Step),
    Copy {
        cut: bool,
    },
    SelectAll,
    /// Puts the cursor at a cell of the window. Two clicks take the word, three the line.
    Click {
        column: f64,
        row: f64,
        clicks: i32,
        extend: bool,
    },
    /// With `true` it makes again what was undone.
    Undo(bool),
    /// Shows this line first.
    Show(f64),
    Find {
        wanted: String,
        back: bool,
        /// Where it goes on.
        from: usize,
        /// It has started over at the other end.
        over: bool,
    },
}

/// What an action has to tell.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Nothing,
    Copied(String),
    NotFound,
    /// The part of the text is no UTF-8.
    Broken,
    TooMuch,
}

/// Letters that belong to a line and share a colour. Those of other widths have a run of their own.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    /// From the left edge of what is in sight.
    pub column: usize,
    pub columns: usize,
    pub text: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// Counted from 1.
    pub number: usize,
    pub runs: Vec<Run>,
    /// The selected cells.
    pub selected: Range<usize>,
}

#[derive(Default)]
pub struct View {
    pub document: Document,
    cursor: usize,
    /// The other end of the selection.
    anchor: usize,
    /// The column the cursor wants to be in while it goes up and down.
    wish: Option<usize>,
    /// The first line and column in sight, with a part of one.
    top: f64,
    left: f64,
    rows: usize,
    columns: usize,
    /// What could not be done yet, and why.
    waiting: Option<(Action, Stop)>,
    /// The words that a selection with two clicks keeps, or the line.
    held: Range<usize>,
    clicks: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Class {
    Space,
    Word,
    Sign,
}

fn class(letter: char) -> Class {
    match letter {
        _ if letter.is_whitespace() => Class::Space,
        _ if letter.is_alphanumeric() || letter == '_' => Class::Word,
        _ => Class::Sign,
    }
}

/// Belongs to the letter before it.
fn joins(letter: char) -> bool {
    use unicode_width::UnicodeWidthChar;
    letter.width() == Some(0) && !letter.is_control()
}

impl View {
    pub fn new(document: Document) -> Self {
        Self {
            document,
            rows: 1,
            columns: 1,
            ..Self::default()
        }
    }

    pub fn resize(&mut self, columns: usize, rows: usize) {
        (self.columns, self.rows) = (columns.max(1), rows.max(1));
        self.scroll(0., 0.);
    }

    pub fn selection(&self) -> Range<usize> {
        self.cursor.min(self.anchor)..self.cursor.max(self.anchor)
    }

    // What is needed

    /// The part of the file that has to be read next.
    pub fn needs(&self) -> Option<Need> {
        let first = self.top as usize;
        for line in first..first + self.rows + 1 {
            if let Err(Stop::Missing(piece)) = self.row(line) {
                return self.document.missing(piece, PART).map(Need::Again);
            }
        }
        let next = || self.document.unread(PART).map(Need::Next);
        match self.waiting {
            Some((_, Stop::Missing(piece))) => {
                return self.document.missing(piece, PART).map(Need::Again);
            }
            Some((_, Stop::Unread)) => return next(),
            _ => {}
        }
        let is_near = first + self.rows + AHEAD > self.document.lines();
        (is_near || self.document.read_so_far() < AT_ONCE)
            .then(next)
            .flatten()
    }

    /// After something was read. Does what had to wait.
    pub fn go_on(&mut self) -> Told {
        let told = match self.waiting.take() {
            Some((action, _)) => self.act(action),
            None => Told::Nothing,
        };
        // What is copied has to be here all at once.
        if !matches!(self.waiting, Some((Action::Copy { .. }, _))) {
            let mut used = vec![self.cursor, self.anchor];
            if let Some((Action::Find { from, .. }, _)) = self.waiting {
                used.push(from);
            }
            let first = self.top as usize;
            let near = first.saturating_sub(AHEAD)..first + self.rows + AHEAD;
            self.document.give_back(KEPT, near, &used);
        }
        told
    }

    /// Does not wait any more. False when there was nothing to wait for.
    pub fn cancel(&mut self) -> bool {
        self.waiting.take().is_some()
    }

    pub fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    // Actions

    pub fn act(&mut self, action: Action) -> Told {
        self.waiting = None;
        let done = self.try_to(&action);
        self.scroll(0., 0.);
        match done {
            Ok(told) => told,
            Err(Stop::Broken) => Told::Broken,
            Err(Stop::TooMuch) => Told::TooMuch,
            Err(stop) => {
                // A search has come further meanwhile.
                self.waiting.get_or_insert((action, stop)).1 = stop;
                Told::Nothing
            }
        }
    }

    fn try_to(&mut self, action: &Action) -> Result<Told, Stop> {
        match action {
            Action::Move(step, extend) => {
                let range = self.selection();
                let to = match step {
                    // A selection ends at its edge.
                    Step::Left if !extend && !range.is_empty() => range.start,
                    Step::Right if !extend && !range.is_empty() => range.end,
                    _ => self.target(*step)?,
                };
                let wish = match step {
                    Step::Up | Step::Down | Step::PageUp | Step::PageDown => {
                        Some(self.wished_column()?)
                    }
                    _ => None,
                };
                let page = self.rows.saturating_sub(1).max(1) as f64;
                match step {
                    Step::PageUp => self.scroll(-page, 0.),
                    Step::PageDown => self.scroll(page, 0.),
                    _ => {}
                }
                self.set_cursor(to, *extend)?;
                self.wish = wish;
            }
            Action::Type(text) => {
                let range = self.selection();
                self.document.replace(range.clone(), text)?;
                self.set_cursor(range.start + text.len(), false)?;
            }
            Action::Delete(step) => {
                let mut range = self.selection();
                if range.is_empty() {
                    let to = self.target(*step)?;
                    range = to.min(self.cursor)..to.max(self.cursor);
                }
                if !range.is_empty() {
                    self.document.replace(range.clone(), "")?;
                }
                self.set_cursor(range.start, false)?;
            }
            Action::Copy { cut } => {
                let range = self.selection();
                if range.is_empty() {
                    return Ok(Told::Nothing);
                }
                let text = self.document.text(range.clone(), COPIED)?;
                if *cut {
                    self.document.replace(range.clone(), "")?;
                    self.set_cursor(range.start, false)?;
                }
                return Ok(Told::Copied(text));
            }
            Action::SelectAll => {
                if !self.document.is_complete() {
                    return Err(Stop::Unread);
                }
                (self.anchor, self.cursor) = (0, self.document.length());
            }
            Action::Click {
                column,
                row,
                clicks,
                extend,
            } => self.click(*column, *row, *clicks, *extend)?,
            Action::Undo(again) => {
                if let Some(cursor) = self.document.step(*again)? {
                    self.anchor = cursor;
                    self.set_cursor(cursor, false)?;
                }
            }
            Action::Show(line) => {
                let last = line + self.rows as f64;
                if last > self.document.lines() as f64 && !self.document.is_complete() {
                    // As far as it goes, so that the user sees that something happens.
                    self.top = line.min(self.last_top());
                    return Err(Stop::Unread);
                }
                self.top = line.clamp(0., self.last_top());
            }
            Action::Find {
                wanted,
                back,
                from,
                over,
            } => return self.find(wanted, *back, *from, *over),
        }
        Ok(Told::Nothing)
    }

    /// Searches from the end of the selection, or before its start.
    pub fn find_next(&mut self, wanted: &str, back: bool) -> Told {
        if wanted.is_empty() {
            return Told::Nothing;
        }
        let range = self.selection();
        self.act(Action::Find {
            wanted: wanted.to_ascii_lowercase(),
            back,
            from: if back { range.start } else { range.end },
            over: false,
        })
    }

    fn find(
        &mut self,
        wanted: &str,
        back: bool,
        mut from: usize,
        mut over: bool,
    ) -> Result<Told, Stop> {
        loop {
            // Backwards it goes on at the end, which has to be known.
            let found = if from == END && !self.document.is_complete() {
                Err(Stop::Unread)
            } else {
                from = from.min(self.document.length());
                self.document.find(wanted, from, back)
            };
            match found {
                Ok(Some(at)) => {
                    self.anchor = at;
                    let line = self.document.position(at)?.0 as f64;
                    if line < self.top || line + 1. > self.top + self.rows as f64 {
                        self.top = (line - (self.rows / 2) as f64).max(0.);
                    }
                    self.set_cursor(at + wanted.len(), true)?;
                    return Ok(Told::Nothing);
                }
                Ok(None) if over => return Ok(Told::NotFound),
                Ok(None) => {
                    over = true;
                    from = if back { END } else { 0 };
                }
                Err(stop) => {
                    // The next attempt starts with what is not here, not with all that was searched.
                    if from != END {
                        from = self.searched(stop, from, wanted.len(), back);
                    }
                    let again = Action::Find {
                        wanted: wanted.to_owned(),
                        back,
                        from,
                        over,
                    };
                    self.waiting = Some((again, stop));
                    return Err(stop);
                }
            }
        }
    }

    /// Up to where a search has seen everything. An occurrence can lie across that place.
    fn searched(&self, stop: Stop, from: usize, wanted: usize, back: bool) -> usize {
        let document = &self.document;
        match stop {
            Stop::Missing(piece) if back => {
                from.min(document.boundary(document.start_of(piece + 1) + wanted))
            }
            Stop::Missing(piece) => {
                let seen = document.start_of(piece).saturating_sub(wanted);
                from.max(document.boundary(seen))
            }
            _ => from.max(document.boundary(document.length().saturating_sub(wanted))),
        }
    }

    fn set_cursor(&mut self, to: usize, extend: bool) -> Result<(), Stop> {
        self.cursor = to;
        if !extend {
            self.anchor = to;
        }
        self.wish = None;
        self.reveal()
    }

    /// Scrolls so far that the cursor is in sight.
    fn reveal(&mut self) -> Result<(), Stop> {
        let (line, column) = self.document.position(self.cursor)?;
        let (line, rows) = (line as f64, self.rows as f64);
        if line < self.top {
            self.top = line;
        } else if line + 1. > self.top + rows {
            self.top = line + 1. - rows;
        }
        // With some room beside it, except at the beginning.
        let (column, room) = (column as f64, ROOM.min(self.columns as f64 / 4.));
        if column - room < self.left {
            self.left = (column - room).max(0.);
        } else if column + room > self.left + self.columns as f64 {
            self.left = column + room - self.columns as f64;
        }
        Ok(())
    }

    fn wished_column(&self) -> Result<usize, Stop> {
        match self.wish {
            Some(column) => Ok(column),
            None => Ok(self.document.position(self.cursor)?.1),
        }
    }

    /// Where a step from the cursor leads.
    fn target(&self, step: Step) -> Result<usize, Stop> {
        let document = &self.document;
        Ok(match step {
            Step::Left => self.back(self.cursor)?,
            Step::Right => self.forward(self.cursor)?,
            Step::WordLeft => {
                let mut at = self.cursor;
                let mut kind = Class::Space;
                while let Some(letter) = document.letter_before(at)? {
                    let is_other = kind != Class::Space && class(letter) != kind;
                    // The start of a line is a place to stop.
                    if is_other || (letter == '\n' && at < self.cursor) {
                        break;
                    }
                    kind = class(letter);
                    at -= letter.len_utf8();
                }
                at
            }
            Step::WordRight => {
                let mut at = self.cursor;
                let first = document.letter_after(at)?.map(class);
                while let Some(letter) = document.letter_after(at)? {
                    let is_space = class(letter) == Class::Space;
                    let before = document.letter_before(at)?.map(class);
                    let was_space = at > self.cursor && before == Some(Class::Space);
                    if (was_space && !is_space) || (!is_space && first != Some(class(letter))) {
                        break;
                    }
                    if letter == '\n' && at > self.cursor {
                        break;
                    }
                    at += letter.len_utf8();
                }
                at
            }
            Step::Up | Step::Down | Step::PageUp | Step::PageDown => {
                let line = document.position(self.cursor)?.0;
                let page = self.rows.saturating_sub(1).max(1);
                let (to, is_up) = match step {
                    Step::Up => (line.checked_sub(1), true),
                    Step::PageUp if line > 0 => (Some(line.saturating_sub(page)), true),
                    Step::PageUp => (None, true),
                    Step::Down => (Some(line + 1), false),
                    _ => (Some(line + page), false),
                };
                let last = document.lines() - 1;
                match to {
                    None => 0,
                    Some(to) if !is_up && to > last => {
                        if !document.is_complete() {
                            return Err(Stop::Unread);
                        }
                        if line == last {
                            document.length()
                        } else {
                            document.place(last, self.wished_column()? as f64)?
                        }
                    }
                    Some(to) => document.place(to, self.wished_column()? as f64)?,
                }
            }
            Step::LineStart => {
                let line = document.position(self.cursor)?.0;
                document.line_start(line)?
            }
            Step::LineEnd => document.line_end(self.cursor)?,
            Step::Start => 0,
            Step::End if !document.is_complete() => return Err(Stop::Unread),
            Step::End => document.length(),
        })
    }

    fn back(&self, mut at: usize) -> Result<usize, Stop> {
        while let Some(letter) = self.document.letter_before(at)? {
            at -= letter.len_utf8();
            if !joins(letter) {
                break;
            }
        }
        Ok(at)
    }

    fn forward(&self, mut at: usize) -> Result<usize, Stop> {
        let Some(letter) = self.document.letter_after(at)? else {
            return Ok(at);
        };
        at += letter.len_utf8();
        while let Ok(Some(letter)) = self.document.letter_after(at) {
            if !joins(letter) {
                break;
            }
            at += letter.len_utf8();
        }
        Ok(at)
    }

    /// The word around a place, or what else stands together there.
    fn word(&self, at: usize) -> Result<Range<usize>, Stop> {
        let after = self.document.letter_after(at).unwrap_or(None);
        let after = after.filter(|letter| *letter != '\n');
        let Some(letter) = after.or(self.document.letter_before(at)?) else {
            return Ok(at..at);
        };
        let is_it = |other: Option<char>| {
            other.filter(|other| class(*other) == class(letter) && *other != '\n')
        };
        let (mut start, mut end) = (at, at);
        while let Some(letter) = is_it(self.document.letter_before(start)?) {
            start -= letter.len_utf8();
        }
        while let Some(letter) = is_it(self.document.letter_after(end).unwrap_or(None)) {
            end += letter.len_utf8();
        }
        Ok(start..end)
    }

    fn click(&mut self, column: f64, row: f64, clicks: i32, extend: bool) -> Result<(), Stop> {
        let line = (self.top + row).floor().max(0.) as usize;
        let last = self.document.lines() - 1;
        let at = if line > last {
            // Below the text is its end.
            self.document.line_end(self.document.line_start(last)?)?
        } else {
            self.document.place(line, self.left + column)?
        };
        if extend {
            if clicks > 0 {
                self.clicks = clicks;
                self.held = self.anchor..self.anchor;
            }
            // Words and lines stay whole.
            let own = match self.clicks {
                2 => self.word(at)?,
                3 => self.line(line.min(last))?,
                _ => at..at,
            };
            let (anchor, to) = if self.clicks < 2 {
                (self.anchor, at)
            } else if own.start < self.held.start {
                (self.held.end, own.start)
            } else {
                (self.held.start, own.end.max(self.held.end))
            };
            self.anchor = anchor;
            // The view moves with the mouse, not with the cursor.
            self.cursor = to;
            self.wish = None;
            return Ok(());
        }
        self.clicks = clicks;
        self.held = match clicks {
            2 => self.word(at)?,
            3 => self.line(line.min(last))?,
            _ => at..at,
        };
        self.anchor = self.held.start;
        self.cursor = self.held.end;
        self.wish = None;
        Ok(())
    }

    /// With its line break.
    fn line(&self, line: usize) -> Result<Range<usize>, Stop> {
        let start = self.document.line_start(line)?;
        let end = self.document.line_end(start)?;
        let has_break = end < self.document.length();
        Ok(start..end + usize::from(has_break))
    }

    // Scrolling

    fn last_top(&self) -> f64 {
        (self.document.lines() as f64 - self.rows as f64).max(0.)
    }

    /// By so many lines and columns.
    pub fn scroll(&mut self, lines: f64, columns: f64) {
        self.top = (self.top + lines).clamp(0., self.last_top());
        let last = (self.widest() - self.columns as f64).max(0.);
        self.left = (self.left + columns).clamp(0., last);
    }

    /// With some room behind the last letter for the cursor.
    fn widest(&self) -> f64 {
        self.document.widest() as f64 + ROOM
    }

    /// All lines, with an estimate for those that were not read yet.
    fn all_lines(&self) -> f64 {
        let lines = self.document.lines() as f64;
        lines / self.document.progress().max(1e-9)
    }

    /// To a part of the whole text, from 0 to 1.
    pub fn scroll_to(&mut self, part: f64) -> Told {
        let last = (self.all_lines() - self.rows as f64).max(0.);
        self.act(Action::Show(part.clamp(0., 1.) * last))
    }

    pub fn scroll_aside_to(&mut self, part: f64) {
        self.left = part.clamp(0., 1.) * (self.widest() - self.columns as f64).max(0.);
    }

    // What is in sight

    /// A line as it is in sight. None behind the end.
    fn row(&self, line: usize) -> Result<Option<Row>, Stop> {
        if line >= self.document.lines() {
            return Ok(None);
        }
        let first = self.left as usize;
        // One more, because the first may be cut off.
        let last = first + self.columns + 1;
        let mut runs: Vec<Run> = Vec::new();
        let mut is_plain = false;
        let end = self.document.walk(line, first, |one| {
            if one.column >= last {
                return false;
            }
            let shown = match one.letter {
                // Drawn as nothing, but what is marked shows it.
                '\t' => ' ',
                letter if letter.is_control() && (letter as u32) < 0x20 => {
                    char::from_u32(0x2400 + letter as u32).unwrap_or('?')
                }
                letter if letter.is_control() => '\u{2421}',
                letter => letter,
            };
            if one.width == 0 {
                if let Some(run) = runs.last_mut() {
                    run.text.push(shown);
                    is_plain = false;
                }
                return true;
            }
            // Plain letters all have the same width; only they may share a run.
            let plain = one.width == 1 && one.letter >= ' ' && one.letter < '\u{500}';
            let column = one.column.saturating_sub(first);
            match runs.last_mut() {
                Some(run) if plain && is_plain && run.column + run.columns == column => {
                    run.text.push(shown);
                    run.columns += 1;
                }
                _ => runs.push(Run {
                    column,
                    columns: one.width,
                    text: shown.into(),
                }),
            }
            is_plain = plain;
            true
        })?;
        runs.retain(|run| !run.text.trim().is_empty());
        Ok(Some(Row {
            number: line + 1,
            runs,
            selected: self.selected(line, first..last, end.map(|end| end.1))?,
        }))
    }

    /// The selected cells of a line, counted from the first in sight. `end` is that behind the line, if it
    /// is in sight.
    fn selected(
        &self,
        line: usize,
        sight: Range<usize>,
        end: Option<usize>,
    ) -> Result<Range<usize>, Stop> {
        let range = self.selection();
        if range.is_empty() {
            return Ok(0..0);
        }
        // Lines are compared first, because that needs no text.
        let (from, to) = (
            self.document.position(range.start)?,
            self.document.position(range.end)?,
        );
        if line < from.0 || line > to.0 {
            return Ok(0..0);
        }
        let start = if line == from.0 { from.1 } else { 0 };
        // A selected line break is a cell as well.
        let end = if line == to.0 {
            to.1
        } else {
            end.map_or(sight.end, |end| end + 1)
        };
        let cell = |column: usize| column.clamp(sight.start, sight.end) - sight.start;
        Ok(cell(start)..cell(end))
    }

    pub fn shown(&self) -> Vec<Row> {
        let first = self.top as usize;
        let rows = (first..first + self.rows + 1).map(|line| match self.row(line) {
            Ok(row) => row,
            // It is on its way.
            Err(_) => (line < self.document.lines()).then(|| Row {
                number: line + 1,
                ..Row::default()
            }),
        });
        rows.map_while(|row| row).collect()
    }

    pub fn paint(&self) -> Paint {
        let cursor = self.document.position(self.cursor).ok();
        let first = self.top as usize;
        let cursor = cursor.and_then(|(line, column)| {
            let row = line.checked_sub(first).filter(|row| *row <= self.rows)?;
            let column = column.checked_sub(self.left as usize)?;
            (column <= self.columns).then_some((column, row))
        });
        let share = |at: f64, seen: f64, all: f64| {
            let last = (all - seen).max(0.);
            let size = (seen / all.max(1.)).min(1.);
            (if last > 0. { (at / last).min(1.) } else { 0. }, size)
        };
        Paint {
            cursor,
            hidden_line: self.top.fract(),
            hidden_column: self.left.fract(),
            down: share(self.top, self.rows as f64, self.all_lines()),
            aside: share(self.left, self.columns as f64, self.widest()),
            digits: (self.top as usize + self.rows + 1)
                .max(self.document.lines())
                .to_string()
                .len()
                .max(3),
        }
    }

    /// For programs that read the screen aloud: the text, or of a long one what is in sight.
    pub fn read_aloud(&self) -> String {
        const LONG: usize = 256 * 1024;
        let length = self.document.length();
        if self.document.is_complete()
            && let Ok(text) = self.document.text(0..length, LONG)
        {
            return text;
        }
        let first = self.top as usize;
        let start = self.document.line_start(first);
        let last = first + self.rows;
        let end = if last < self.document.lines() {
            self.document.line_start(last)
        } else {
            Ok(length)
        };
        match (start, end) {
            (Ok(start), Ok(end)) => self.document.text(start..end, LONG).unwrap_or_default(),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Need {
    /// What comes next in the file.
    Next(Place),
    /// What was here before.
    Again(Place),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Paint {
    /// The cell of the cursor, if it is in sight.
    pub cursor: Option<(usize, usize)>,
    /// How much of the first line and column is out of sight, from 0 to 1.
    pub hidden_line: f64,
    pub hidden_column: f64,
    /// Where the bar for scrolling is and how long, both from 0 to 1.
    pub down: (f64, f64),
    pub aside: (f64, f64),
    /// Room for the numbers of the lines.
    pub digits: usize,
}

/// Keys that are held down with another one.
#[derive(Clone, Copy, Debug, Default)]
pub struct Held {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

/// What a key does. The clipboard and shortcuts of the window are not among it.
pub fn action_of(text: &str, held: Held) -> Option<Action> {
    let first = text.chars().next()?;
    let is = |key: Key| first == char::from(key);
    // AltGr counts as both, and types letters.
    let control = held.control && !held.alt;
    let step = |plain, with_control| Some(if control { with_control } else { plain });
    let step = match () {
        () if is(Key::LeftArrow) => step(Step::Left, Step::WordLeft),
        () if is(Key::RightArrow) => step(Step::Right, Step::WordRight),
        () if is(Key::UpArrow) => step(Step::Up, Step::Up),
        () if is(Key::DownArrow) => step(Step::Down, Step::Down),
        () if is(Key::PageUp) => step(Step::PageUp, Step::PageUp),
        () if is(Key::PageDown) => step(Step::PageDown, Step::PageDown),
        () if is(Key::Home) => step(Step::LineStart, Step::Start),
        () if is(Key::End) => step(Step::LineEnd, Step::End),
        () => None,
    };
    if let Some(step) = step {
        return (!held.alt).then_some(Action::Move(step, held.shift));
    }
    if is(Key::Backspace) {
        let step = if control { Step::WordLeft } else { Step::Left };
        return Some(Action::Delete(step));
    }
    if is(Key::Delete) {
        let step = if control {
            Step::WordRight
        } else {
            Step::Right
        };
        return Some(Action::Delete(step));
    }
    if control {
        return match (text.to_lowercase().as_str(), held.shift) {
            ("a", false) => Some(Action::SelectAll),
            ("z", again) => Some(Action::Undo(again)),
            ("y", false) => Some(Action::Undo(true)),
            _ => None,
        };
    }
    if held.alt && !held.control {
        return None;
    }
    if is(Key::Return) {
        return Some(Action::Type("\n".into()));
    }
    // Shift+Tab leaves the text, so that the keyboard is not trapped.
    if is(Key::Tab) && !held.shift {
        return Some(Action::Type("\t".into()));
    }
    // Slint names other keys with control letters and some that nobody can type.
    let is_letter = |one: char| !one.is_control() && !('\u{F700}'..='\u{F8FF}').contains(&one);
    text.chars()
        .all(is_letter)
        .then(|| Action::Type(text.to_owned()))
}

/// Line breaks as they are in the editor, whatever the clipboard has.
pub fn pasted(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opened(text: &str) -> View {
        let document = Document::open(text.as_bytes(), text.len() as u64).unwrap();
        let mut view = View::new(document);
        view.resize(20, 4);
        view
    }

    fn all(view: &View) -> String {
        let length = view.document.length();
        view.document.text(0..length, usize::MAX).unwrap()
    }

    fn go(view: &mut View, step: Step) -> usize {
        view.act(Action::Move(step, false));
        view.cursor
    }

    /// Reads what is needed from this file until nothing is left to do.
    fn read(view: &mut View, file: &[u8], part: usize) -> Told {
        let mut told = Told::Nothing;
        while let Some(need) = view.needs() {
            let (size, crlf) = view.document.kind();
            match need {
                Need::Next(place) => {
                    let start = place.start as usize;
                    let bytes = &file[start..file.len().min(start + part)];
                    let batch = crate::document::Batch::new(bytes, place.start, size, crlf);
                    view.document.add(batch);
                }
                Need::Again(place) => {
                    let start = place.start as usize;
                    let bytes = &file[start..start + place.length as usize];
                    assert!(view.document.fill(place, bytes));
                }
            }
            told = match view.go_on() {
                Told::Nothing => told,
                other => other,
            };
        }
        told
    }

    #[test]
    fn steps() {
        let mut view = opened("one two\n\tżółw_1 = (x);\n\nend");
        let forward: Vec<_> = (0..12).map(|_| go(&mut view, Step::WordRight)).collect();
        assert_eq!(forward, [4, 7, 9, 19, 21, 22, 23, 25, 26, 27, 30, 30]);
        assert_eq!(go(&mut view, Step::End), 30);
        let back: Vec<_> = (0..12).map(|_| go(&mut view, Step::WordLeft)).collect();
        assert_eq!(back, [27, 26, 23, 22, 21, 19, 9, 8, 4, 0, 0, 0]);
        // The wished column survives an empty line.
        assert_eq!(go(&mut view, Step::Start), 0);
        go(&mut view, Step::LineEnd);
        assert_eq!(view.cursor, 7);
        go(&mut view, Step::Down);
        assert_eq!(view.document.position(view.cursor), Ok((1, 7)));
        go(&mut view, Step::Down);
        go(&mut view, Step::Up);
        assert_eq!(view.document.position(view.cursor), Ok((1, 7)));
        // At the edges it goes to the very start and end.
        go(&mut view, Step::PageUp);
        assert_eq!(go(&mut view, Step::Up), 0);
        go(&mut view, Step::PageDown);
        assert_eq!(go(&mut view, Step::Down), 30);
    }

    #[test]
    fn letters_that_belong_together() {
        let mut view = opened("ae\u{301}b");
        assert_eq!(go(&mut view, Step::Right), 1);
        assert_eq!(go(&mut view, Step::Right), 4);
        assert_eq!(go(&mut view, Step::Left), 1);
        view.act(Action::Delete(Step::Right));
        assert_eq!(all(&view), "ab");
    }

    #[test]
    fn clicking() {
        let mut view = opened("one two\nthree\n");
        let click = |column, row, clicks, extend| Action::Click {
            column,
            row,
            clicks,
            extend,
        };
        view.act(click(4.6, 0.5, 1, false));
        assert_eq!(view.selection(), 5..5);
        view.act(click(5., 0.5, 2, false));
        assert_eq!(view.selection(), 4..7);
        // Dragged on, whole words are taken, also back over the first one.
        view.act(click(1., 1.5, 0, true));
        assert_eq!(view.selection(), 4..13);
        view.act(click(1., 0.5, 0, true));
        assert_eq!(view.selection(), 0..7);
        view.act(click(1., 0.5, 3, false));
        assert_eq!(view.selection(), 0..8);
        // Behind a line and below the text.
        view.act(click(50., 0.5, 1, false));
        assert_eq!(view.selection(), 7..7);
        view.act(click(0., 3.5, 1, false));
        assert_eq!(view.selection(), 14..14);
        // With Shift from where the cursor was.
        view.act(click(0., 1., 1, true));
        assert_eq!(view.selection(), 8..14);
    }

    #[test]
    fn typing_and_the_clipboard() {
        let mut view = opened("one\n");
        view.act(Action::Type("zażółć ".into()));
        assert_eq!(all(&view), "zażółć one\n");
        view.act(Action::SelectAll);
        let told = view.act(Action::Copy { cut: true });
        assert_eq!(told, Told::Copied("zażółć one\n".into()));
        assert_eq!(all(&view), "");
        view.act(Action::Undo(false));
        assert_eq!(all(&view), "zażółć one\n");
        view.act(Action::Undo(true));
        assert_eq!(all(&view), "");
        assert_eq!(pasted("a\r\nb\rc\n"), "a\nb\nc\n");
    }

    #[test]
    fn what_is_drawn() {
        let mut view = opened("a\tb漢c\u{1}\nżółw\n");
        view.act(Action::SelectAll);
        let rows = view.shown();
        let runs = |row: &Row| {
            let runs = row.runs.iter();
            runs.map(|run| (run.column, run.columns, run.text.clone()))
                .collect::<Vec<_>>()
        };
        let expected = [
            (0, 1, "a"),
            (4, 1, "b"),
            (5, 2, "漢"),
            (7, 1, "c"),
            (8, 1, "␁"),
        ];
        let expected = expected.map(|(column, columns, text)| (column, columns, text.to_owned()));
        assert_eq!(runs(&rows[0]), expected);
        assert_eq!(runs(&rows[1]), [(0, 4, "żółw".to_owned())]);
        assert_eq!(rows[0].selected, 0..10);
        assert_eq!(rows[1].selected, 0..5);
        assert_eq!(rows[2].selected, 0..0);
        assert_eq!(rows.len(), 3);
    }

    /// A file that is read as far as it is needed.
    #[test]
    fn far_away() {
        let mut file = String::new();
        for line in 1..=20_000 {
            file.push_str(&format!("line {line}\n"));
        }
        file.push_str("the end");
        let size = file.len() as u64;
        let document = Document::open(&file.as_bytes()[..1000], size).unwrap();
        let mut view = View::new(document);
        view.resize(20, 4);
        // It has to wait, and does it as soon as that is there.
        view.act(Action::Move(Step::End, false));
        assert!(view.is_waiting() && view.cursor == 0);
        read(&mut view, file.as_bytes(), 5000);
        assert!(!view.is_waiting());
        assert_eq!(view.cursor, file.len());
        assert_eq!(view.shown().last().unwrap().number, 20_001);

        // What was given back comes again.
        let forget = |view: &mut View| view.document.give_back(0, 1..1, &[]);
        forget(&mut view);
        view.scroll_to(0.5);
        assert!(view.shown()[0].runs.is_empty());
        read(&mut view, file.as_bytes(), 5000);
        assert!(view.shown()[0].runs[0].text.starts_with("line "));

        forget(&mut view);
        view.act(Action::Move(Step::Start, false));
        view.find_next("LINE 19999", false);
        let told = read(&mut view, file.as_bytes(), 5000);
        assert_eq!(told, Told::Nothing);
        let found = file.find("line 19999").unwrap();
        assert_eq!(view.selection(), found..found + 10);
        view.find_next("line 1\n", true);
        read(&mut view, file.as_bytes(), 5000);
        assert_eq!(view.selection(), 0..7);
        // Around the start it goes on at the end.
        view.find_next("the end", true);
        read(&mut view, file.as_bytes(), 5000);
        assert_eq!(view.cursor, file.len());
        forget(&mut view);
        assert_eq!(view.find_next("nowhere", false), Told::Nothing);
        assert_eq!(read(&mut view, file.as_bytes(), 5000), Told::NotFound);

        // Something typed without having been in sight.
        forget(&mut view);
        view.act(Action::Type("!".into()));
        read(&mut view, file.as_bytes(), 5000);
        view.act(Action::Copy { cut: false });
        assert_eq!(view.document.length(), file.len() - 7 + 1);
    }

    #[test]
    fn keys() {
        let plain = Held::default();
        let control = Held {
            control: true,
            ..plain
        };
        let alt_gr = Held {
            alt: true,
            ..control
        };
        let key = |key: Key| String::from(char::from(key));
        assert_eq!(action_of("ż", alt_gr), Some(Action::Type("ż".into())));
        assert_eq!(action_of("z", control), Some(Action::Undo(false)));
        assert_eq!(action_of("s", control), None);
        assert_eq!(action_of(&key(Key::F5), plain), None);
        assert_eq!(action_of(&key(Key::Escape), plain), None);
        let shift = Held {
            shift: true,
            ..plain
        };
        assert_eq!(action_of(&key(Key::Backtab), shift), None);
        assert_eq!(
            action_of(&key(Key::End), shift),
            Some(Action::Move(Step::LineEnd, true))
        );
        assert_eq!(
            action_of(&key(Key::Tab), plain),
            Some(Action::Type("\t".into()))
        );
    }
}
