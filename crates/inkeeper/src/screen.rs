//! What a terminal shows: turns the output of a shell into lines of coloured text, and keys into
//! what the shell expects.

use crate::{TerminalLine, TerminalRun};
use alacritty_terminal::{
    Term,
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{Config, Osc52, TermMode, cell::Flags, viewport_to_point},
    vte::ansi::{Color as AnsiColor, CursorShape, NamedColor, Processor},
};
use inkeeper_core::terminal::{Input, Size};
use slint::{Color, ModelRc, SharedString, VecModel, platform::Key};
use std::{
    rc::Rc,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::UnboundedSender;

/// How many lines can be scrolled back.
const HISTORY: usize = 10_000;

/// Hears what programs in the terminal ask for.
#[derive(Clone)]
pub struct Listener {
    input: UnboundedSender<Input>,
    title: Arc<Mutex<String>>,
    size: Arc<Mutex<Size>>,
}

impl EventListener for Listener {
    fn send_event(&self, event: Event) {
        match event {
            Event::PtyWrite(text) => drop(self.input.send(Input::Data(text.into_bytes()))),
            Event::Title(title) => *self.title.lock().unwrap() = title,
            Event::ResetTitle => self.title.lock().unwrap().clear(),
            Event::TextAreaSizeRequest(answer) => {
                let size = *self.size.lock().unwrap();
                let size = WindowSize {
                    num_lines: size.lines,
                    num_cols: size.columns,
                    cell_width: 8,
                    cell_height: 17,
                };
                let _ = self.input.send(Input::Data(answer(size).into_bytes()));
            }
            _ => {}
        }
    }
}

struct Area(Size);

impl Dimensions for Area {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }
    fn screen_lines(&self) -> usize {
        self.0.lines.into()
    }
    fn columns(&self) -> usize {
        self.0.columns.into()
    }
}

/// The colours of the theme.
#[derive(Clone, PartialEq)]
pub struct Colors {
    /// The sixteen of every terminal.
    pub ansi: Vec<Color>,
    pub text: Color,
    pub board: Color,
    pub selected: Color,
}

pub struct Screen {
    term: Term<Listener>,
    parser: Processor,
    listener: Listener,
}

#[derive(Default)]
pub struct Shown {
    pub lines: Vec<Vec<TerminalRun>>,
    /// Column and line of the cursor, none while it is hidden or scrolled away.
    pub cursor: Option<(usize, usize)>,
    /// Lines above the screen, and how many of them it is scrolled back.
    pub history: usize,
    pub offset: usize,
}

impl Screen {
    pub fn new(size: Size, input: UnboundedSender<Input>) -> Self {
        let listener = Listener {
            input,
            title: Arc::default(),
            size: Arc::new(Mutex::new(size)),
        };
        let config = Config {
            scrolling_history: HISTORY,
            // A server gets no access to the clipboard of this computer.
            osc52: Osc52::Disabled,
            ..Default::default()
        };
        Self {
            term: Term::new(config, &Area(size), listener.clone()),
            parser: Processor::new(),
            listener,
        }
    }

    /// Takes output of the shell.
    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn title(&self) -> String {
        self.listener.title.lock().unwrap().clone()
    }

    pub fn resize(&mut self, size: Size) {
        *self.listener.size.lock().unwrap() = size;
        self.term.resize(Area(size));
        let _ = self.listener.input.send(Input::Size(size));
    }

    pub fn scroll(&mut self, lines: i32) {
        if self.is_full() {
            // Programs that fill the screen have no history; they scroll by themselves.
            let key = if lines > 0 {
                Key::UpArrow
            } else {
                Key::DownArrow
            };
            if let Some(bytes) = self.bytes_of(&String::from(char::from(key)), Held::default()) {
                self.send(bytes.repeat(lines.unsigned_abs() as usize));
            }
        } else {
            self.term.scroll_display(Scroll::Delta(lines));
        }
    }

    pub fn scroll_page(&mut self, up: bool) {
        self.term
            .scroll_display(if up { Scroll::PageUp } else { Scroll::PageDown });
    }

    fn send(&mut self, bytes: Vec<u8>) {
        let _ = self.listener.input.send(Input::Data(bytes));
    }

    /// Sends what the user types. False when the key means nothing to a terminal.
    pub fn key(&mut self, text: &str, held: Held) -> bool {
        let Some(bytes) = self.bytes_of(text, held) else {
            return false;
        };
        self.term.scroll_display(Scroll::Bottom);
        self.term.selection = None;
        self.send(bytes);
        true
    }

    fn bytes_of(&self, text: &str, held: Held) -> Option<Vec<u8>> {
        bytes_of(text, held, self.term.mode().contains(TermMode::APP_CURSOR))
    }

    /// Whether the shell would run lines of this text at once, without anyone pressing Enter.
    pub fn would_run(&self, text: &str) -> bool {
        let takes_text = TermMode::BRACKETED_PASTE | TermMode::ALT_SCREEN;
        !self.term.mode().intersects(takes_text) && text.trim_end().contains(['\n', '\r'])
    }

    pub fn is_full(&self) -> bool {
        self.term.mode().contains(TermMode::ALT_SCREEN)
    }

    pub fn paste(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let bracketed = self.term.mode().contains(TermMode::BRACKETED_PASTE);
        // The end of a single line would run it as well.
        let text = if bracketed || self.is_full() || self.would_run(text) {
            text
        } else {
            text.trim_end_matches(['\n', '\r'])
        };
        let text = pasted(text, bracketed);
        self.term.scroll_display(Scroll::Bottom);
        self.send(text.into_bytes());
    }

    fn point(&self, column: f32, line: i32) -> (Point, Side) {
        let last = self.term.columns().saturating_sub(1);
        let line = line.clamp(0, self.term.screen_lines() as i32 - 1) as usize;
        let at = (column.max(0.) as usize).min(last);
        let side = if column - at as f32 >= 0.5 {
            Side::Right
        } else {
            Side::Left
        };
        let point = Point::new(line, Column(at));
        (
            viewport_to_point(self.term.grid().display_offset(), point),
            side,
        )
    }

    /// Starts a selection, of whole words with two clicks and of lines with three.
    pub fn select_from(&mut self, column: f32, line: i32, clicks: i32) {
        let (point, side) = self.point(column, line);
        let kind = match clicks {
            2 => SelectionType::Semantic,
            3 => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        self.term.selection = Some(Selection::new(kind, point, side));
    }

    pub fn select_to(&mut self, column: f32, line: i32) {
        let (point, side) = self.point(column, line);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side);
        }
    }

    pub fn select_all(&mut self) {
        let start = Point::new(self.term.topmost_line(), Column(0));
        let end = Point::new(self.term.bottommost_line(), self.term.last_column());
        let mut selection = Selection::new(SelectionType::Lines, start, Side::Left);
        selection.update(end, Side::Right);
        self.term.selection = Some(selection);
    }

    pub fn selection(&self) -> String {
        self.term.selection_to_string().unwrap_or_default()
    }

    pub fn has_selection(&self) -> bool {
        let selection = self.term.selection.as_ref();
        selection.is_some_and(|selection| !selection.is_empty())
    }

    pub fn unselect(&mut self) {
        self.term.selection = None;
    }

    pub fn shown(&self, colors: &Colors) -> Shown {
        let grid = self.term.grid();
        let offset = grid.display_offset();
        let selection = self
            .term
            .selection
            .as_ref()
            .and_then(|selection| selection.to_range(&self.term));
        let mut lines = Vec::with_capacity(self.term.screen_lines());
        for line in 0..self.term.screen_lines() {
            let line = Line(line as i32 - offset as i32);
            let mut runs: Vec<TerminalRun> = Vec::new();
            let mut text = String::new();
            // Plain letters all have the same width; only they may share a run.
            let mut joins = false;
            for column in 0..self.term.columns() {
                let cell = &grid[line][Column(column)];
                if cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
                {
                    continue;
                }
                let mut ink = colors.of(cell.fg, cell.flags.contains(Flags::BOLD));
                let mut paper = match cell.bg {
                    AnsiColor::Named(NamedColor::Background) => Color::default(),
                    color => colors.of(color, false),
                };
                if cell.flags.contains(Flags::INVERSE) {
                    let behind = if paper == Color::default() {
                        colors.board
                    } else {
                        paper
                    };
                    (ink, paper) = (behind, ink);
                }
                if cell.flags.contains(Flags::DIM) {
                    ink = ink.with_alpha(0.6);
                }
                if cell.flags.contains(Flags::HIDDEN) {
                    ink = Color::default();
                }
                if selection.is_some_and(|range| range.contains(Point::new(line, Column(column)))) {
                    paper = colors.selected;
                }
                let bold = cell.flags.contains(Flags::BOLD);
                let underline = cell.flags.intersects(Flags::ALL_UNDERLINES);
                let wide = cell.flags.contains(Flags::WIDE_CHAR);
                let plain = !wide && cell.c < '\u{500}' && cell.zerowidth().is_none();
                let fits = runs.last().is_some_and(|run| {
                    (run.ink, run.paper, run.bold, run.underline) == (ink, paper, bold, underline)
                });
                if !(joins && plain && fits) {
                    finish(&mut runs, &mut text);
                    runs.push(TerminalRun {
                        column: column as i32,
                        columns: 0,
                        text: SharedString::new(),
                        ink,
                        paper,
                        bold,
                        underline,
                    });
                }
                joins = plain;
                if let Some(run) = runs.last_mut() {
                    run.columns += if wide { 2 } else { 1 };
                }
                text.push(if cell.c == '\t' { ' ' } else { cell.c });
                text.extend(cell.zerowidth().into_iter().flatten());
            }
            finish(&mut runs, &mut text);
            // Nothing to draw is nothing to keep.
            runs.retain(|run| {
                run.paper != Color::default() || run.underline || !run.text.trim().is_empty()
            });
            lines.push(runs);
        }
        let cursor = self.term.renderable_content().cursor;
        let line = cursor.point.line.0 + offset as i32;
        let inside = line < self.term.screen_lines() as i32;
        Shown {
            lines,
            cursor: (cursor.shape != CursorShape::Hidden && inside)
                .then_some((cursor.point.column.0, line.max(0) as usize)),
            history: grid.history_size(),
            offset,
        }
    }
}

fn finish(runs: &mut [TerminalRun], text: &mut String) {
    if let Some(run) = runs.last_mut() {
        run.text = std::mem::take(text).into();
    }
}

/// For the model of the window.
pub fn line(runs: Vec<TerminalRun>) -> TerminalLine {
    let mut text = String::new();
    for run in &runs {
        // Paper alone makes no text, but keeps what follows in its place.
        text.extend(std::iter::repeat_n(
            ' ',
            (run.column as usize).saturating_sub(text.chars().count()),
        ));
        text.push_str(&run.text);
    }
    TerminalLine {
        text: text.trim_end().into(),
        runs: ModelRc::from(Rc::new(VecModel::from(runs))),
    }
}

impl Colors {
    fn of(&self, color: AnsiColor, bold: bool) -> Color {
        let indexed = |index: u8| match index {
            0..=15 => self
                .ansi
                .get(usize::from(index))
                .copied()
                .unwrap_or(self.text),
            16..=231 => {
                let part = |n: u8| if n == 0 { 0 } else { 55 + 40 * n };
                let n = index - 16;
                Color::from_rgb_u8(part(n / 36), part(n / 6 % 6), part(n % 6))
            }
            _ => {
                let grey = 8 + 10 * (index - 232);
                Color::from_rgb_u8(grey, grey, grey)
            }
        };
        match color {
            AnsiColor::Spec(rgb) => Color::from_rgb_u8(rgb.r, rgb.g, rgb.b),
            AnsiColor::Indexed(index) => indexed(index),
            AnsiColor::Named(NamedColor::Background) => self.board,
            AnsiColor::Named(name) => match name as usize {
                index @ 0..=7 if bold => indexed(index as u8 + 8),
                index @ 0..=15 => indexed(index as u8),
                _ => self.text,
            },
        }
    }
}

/// The keys that are held down together with another one.
#[derive(Clone, Copy, Default)]
pub struct Held {
    pub control: bool,
    pub alt: bool,
    pub shift: bool,
}

/// What a key sends, as xterm does it.
fn bytes_of(text: &str, held: Held, app_cursor: bool) -> Option<Vec<u8>> {
    let first = text.chars().next()?;
    // Slint names the keys Shift, Ctrl, Alt, Caps Lock and Meta like this.
    if ('\x10'..='\x18').contains(&first) {
        return None;
    }
    let is = |key: Key| first == char::from(key);
    let modifier = 1 + u8::from(held.shift) + 2 * u8::from(held.alt) + 4 * u8::from(held.control);
    let letters = [
        (Key::UpArrow, 'A'),
        (Key::DownArrow, 'B'),
        (Key::RightArrow, 'C'),
        (Key::LeftArrow, 'D'),
        (Key::Home, 'H'),
        (Key::End, 'F'),
    ];
    if let Some((_, letter)) = letters.into_iter().find(|(key, _)| is(*key)) {
        return Some(
            match modifier {
                1 if app_cursor => format!("\x1bO{letter}"),
                1 => format!("\x1b[{letter}"),
                _ => format!("\x1b[1;{modifier}{letter}"),
            }
            .into_bytes(),
        );
    }
    let numbers = [
        (Key::Insert, 2),
        (Key::Delete, 3),
        (Key::PageUp, 5),
        (Key::PageDown, 6),
        (Key::F5, 15),
        (Key::F6, 17),
        (Key::F7, 18),
        (Key::F8, 19),
        (Key::F9, 20),
        (Key::F10, 21),
        (Key::F11, 23),
        (Key::F12, 24),
    ];
    if let Some((_, number)) = numbers.into_iter().find(|(key, _)| is(*key)) {
        return Some(
            match modifier {
                1 => format!("\x1b[{number}~"),
                _ => format!("\x1b[{number};{modifier}~"),
            }
            .into_bytes(),
        );
    }
    let functions = [
        (Key::F1, 'P'),
        (Key::F2, 'Q'),
        (Key::F3, 'R'),
        (Key::F4, 'S'),
    ];
    if let Some((_, letter)) = functions.into_iter().find(|(key, _)| is(*key)) {
        return Some(
            match modifier {
                1 => format!("\x1bO{letter}"),
                _ => format!("\x1b[1;{modifier}{letter}"),
            }
            .into_bytes(),
        );
    }
    let mut bytes = if is(Key::Return) {
        b"\r".to_vec()
    } else if is(Key::Backspace) {
        vec![if held.control { 0x08 } else { 0x7f }]
    } else if is(Key::Tab) {
        b"\t".to_vec()
    } else if is(Key::Backtab) {
        b"\x1b[Z".to_vec()
    } else if is(Key::Escape) {
        b"\x1b".to_vec()
    } else if held.control && !held.alt {
        vec![match first.to_ascii_lowercase() {
            letter @ 'a'..='z' => letter as u8 - b'a' + 1,
            ' ' | '2' | '@' => 0,
            '[' | '3' => 0x1b,
            '\\' | '4' => 0x1c,
            ']' | '5' => 0x1d,
            '^' | '6' => 0x1e,
            '_' | '-' | '/' | '7' => 0x1f,
            // Slint may give the character that the key already means.
            code @ '\x01'..='\x1a' => code as u8,
            _ => return None,
        }]
    } else if first.is_control() || ('\u{e000}'..='\u{f8ff}').contains(&first) {
        return None;
    } else {
        text.as_bytes().to_vec()
    };
    // AltGr counts as Ctrl and Alt, and has already made another character of the key.
    if held.alt && (!held.control || first.is_ascii_alphabetic()) {
        if held.control {
            bytes = vec![first.to_ascii_lowercase() as u8 - b'a' + 1];
        }
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

/// Text from the clipboard. It must not be able to end the paste and go on as if it was typed.
fn pasted(text: &str, bracketed: bool) -> String {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    let text: String = text
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\r' | '\t'))
        .collect();
    if bracketed {
        format!("\x1b[200~{text}\x1b[201~")
    } else {
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors() -> Colors {
        Colors {
            ansi: (0..16).map(|n| Color::from_rgb_u8(n, 0, 0)).collect(),
            text: Color::from_rgb_u8(200, 200, 200),
            board: Color::from_rgb_u8(1, 1, 1),
            selected: Color::from_rgb_u8(2, 2, 2),
        }
    }

    fn screen() -> (Screen, tokio::sync::mpsc::UnboundedReceiver<Input>) {
        let (input, sent) = tokio::sync::mpsc::unbounded_channel();
        let size = Size {
            columns: 20,
            lines: 4,
        };
        (Screen::new(size, input), sent)
    }

    #[test]
    fn colours_make_runs_and_wide_letters_stand_alone() {
        let (mut screen, _sent) = screen();
        screen.feed("ab\x1b[1;31mcd\x1b[0m \x1b[42mx\x1b[0m\r\nz漢y\r\n\x1b[38;5;196mq".as_bytes());
        let shown = screen.shown(&colors());
        let first: Vec<_> = shown.lines[0]
            .iter()
            .map(|run| (run.column, run.text.as_str()))
            .collect();
        assert_eq!(first, [(0, "ab"), (2, "cd"), (5, "x")]);
        assert_eq!(shown.lines[0][1].ink, Color::from_rgb_u8(9, 0, 0));
        assert_eq!(shown.lines[0][2].paper, Color::from_rgb_u8(2, 0, 0));
        let second: Vec<_> = shown.lines[1]
            .iter()
            .map(|run| (run.column, run.columns, run.text.trim_end()))
            .collect();
        assert_eq!(second, [(0, 1, "z"), (1, 2, "漢"), (3, 17, "y")]);
        assert_eq!(shown.lines[2][0].ink, Color::from_rgb_u8(255, 0, 0));
        assert_eq!(shown.cursor, Some((1, 2)));
    }

    #[test]
    fn history_and_selection() {
        let (mut screen, mut sent) = screen();
        for number in 0..30 {
            screen.feed(format!("line {number}\r\n").as_bytes());
        }
        let shown = screen.shown(&colors());
        assert_eq!((shown.history, shown.offset), (27, 0));
        screen.scroll(5);
        let shown = screen.shown(&colors());
        assert_eq!(shown.lines[0][0].text.trim(), "line 22");
        assert_eq!(shown.cursor, None);
        screen.select_from(0., 0, 1);
        screen.select_to(3.8, 1);
        assert_eq!(screen.selection(), "line 22\nline");
        screen.select_from(6., 0, 2);
        assert_eq!(screen.selection(), "22");
        screen.select_all();
        assert!(screen.selection().starts_with("line 0\nline 1\n"));
        // Typing goes back to the end.
        assert!(screen.key("x", Held::default()));
        assert_eq!(screen.shown(&colors()).offset, 0);
        assert!(matches!(sent.try_recv(), Ok(Input::Data(data)) if data == b"x"));
    }

    #[test]
    fn programs_get_answers() {
        let (mut screen, mut sent) = screen();
        screen.feed(b"\x1b]0;my title\x07\x1b[6n");
        assert_eq!(screen.title(), "my title");
        assert!(matches!(sent.try_recv(), Ok(Input::Data(data)) if data == b"\x1b[1;1R"));
        // In a program that fills the screen the wheel moves the cursor.
        screen.feed(b"\x1b[?1049h\x1b[?1h");
        screen.scroll(2);
        assert!(matches!(sent.try_recv(), Ok(Input::Data(data)) if data == b"\x1bOA\x1bOA"));
    }

    #[test]
    fn keys() {
        let held = |control, alt, shift| Held {
            control,
            alt,
            shift,
        };
        let none = held(false, false, false);
        let key = |key: Key| String::from(char::from(key));
        for (text, held, bytes) in [
            ("a".to_owned(), none, &b"a"[..]),
            ("ą".to_owned(), held(true, true, false), "ą".as_bytes()),
            ("@".to_owned(), held(true, true, false), b"@"),
            ("c".to_owned(), held(true, false, false), b"\x03"),
            ("C".to_owned(), held(true, false, true), b"\x03"),
            ("b".to_owned(), held(false, true, false), b"\x1bb"),
            (key(Key::Return), none, b"\r"),
            (key(Key::Backspace), none, b"\x7f"),
            (key(Key::Tab), none, b"\t"),
            (key(Key::Backtab), held(false, false, true), b"\x1b[Z"),
            (key(Key::UpArrow), none, b"\x1b[A"),
            (key(Key::LeftArrow), held(true, false, false), b"\x1b[1;5D"),
            (key(Key::Delete), none, b"\x1b[3~"),
            (key(Key::F2), none, b"\x1bOQ"),
        ] {
            assert_eq!(
                bytes_of(&text, held, false).as_deref(),
                Some(bytes),
                "{text:?}"
            );
        }
        assert_eq!(bytes_of(&key(Key::UpArrow), none, true).unwrap(), b"\x1bOA");
        assert_eq!(bytes_of(&key(Key::Shift), none, false), None);
        assert_eq!(
            bytes_of(&key(Key::Control), held(true, false, false), false),
            None
        );
    }

    #[test]
    fn only_several_lines_run_by_themselves() {
        let (mut screen, mut sent) = screen();
        assert!(screen.would_run("a\nb") && screen.would_run("a\r\nb\r\n"));
        assert!(!screen.would_run("a\r\n"));
        screen.paste("a\r\n");
        assert!(matches!(sent.try_recv(), Ok(Input::Data(data)) if data == b"a"));
        screen.paste("a\nb\n");
        assert!(matches!(sent.try_recv(), Ok(Input::Data(data)) if data == b"a\rb\r"));
        // The shell shows the text and waits for Enter.
        screen.feed(b"\x1b[?2004h");
        assert!(!screen.would_run("a\nb"));
        screen.paste("a\n");
        assert!(
            matches!(sent.try_recv(), Ok(Input::Data(data)) if data == b"\x1b[200~a\r\x1b[201~")
        );
    }

    #[test]
    fn a_paste_cannot_break_out() {
        assert_eq!(pasted("a\r\nb\n", false), "a\rb\r");
        assert_eq!(pasted("x\x1b[201~rm", true), "\x1b[200~x[201~rm\x1b[201~");
    }
}
