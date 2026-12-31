//! The text of the editor, whatever its size. It consists of pieces of some thousand lines, so that a change
//! costs the same in a short and in an endless file. A piece that nobody has changed can be given back to
//! the server: what it is like is still known then, and its text is read again when somebody looks.
//!
//! Places in the text are counted in bytes, with plain line breaks whatever the file has. Pieces end with a
//! line, except in the middle of a line that is longer than a piece.

use inkeeper_core::edit::Part;
use std::{ops::Range, sync::Arc};
use unicode_width::UnicodeWidthChar;

/// The usual size of a piece.
const PIECE: usize = if cfg!(test) { 16 } else { 64 * 1024 };
/// How far a tab goes at most.
const TAB: usize = 4;
/// All texts together that can be brought back. The oldest changes are forgotten first.
const HISTORY: usize = 32 * 1024 * 1024;

/// Why something cannot be done right now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    /// The text of this piece has to be read again.
    Missing(usize),
    /// It is behind what was read so far.
    Unread,
    /// It would change a piece that is no text in UTF-8, which would destroy it.
    Broken,
    /// More than the clipboard should get.
    TooMuch,
}

/// Bytes of the file on the server.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub start: u64,
    pub length: u64,
}

impl Place {
    fn end(self) -> u64 {
        self.start + self.length
    }

    fn joined(self, next: Self) -> Option<Self> {
        (self.end() == next.start).then_some(Self {
            start: self.start,
            length: self.length + next.length,
        })
    }
}

/// Tells texts apart without having them. The print of two texts together follows from their prints.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Print {
    sum: u64,
    /// The base to the power of the length.
    power: u64,
}

impl Print {
    const PRIME: u64 = (1 << 61) - 1;
    const BASE: u64 = 0x0b4c_91d7_35a2_6e8f;
    const EMPTY: Self = Self { sum: 0, power: 1 };

    fn times(a: u64, b: u64) -> u64 {
        let all = u128::from(a) * u128::from(b);
        let sum = (all as u64 & Self::PRIME) + (all >> 61) as u64;
        if sum >= Self::PRIME {
            sum - Self::PRIME
        } else {
            sum
        }
    }

    fn of(text: &str) -> Self {
        let mut print = Self::EMPTY;
        for byte in text.bytes() {
            print.sum = Self::times(print.sum, Self::BASE) + u64::from(byte) + 1;
            print.power = Self::times(print.power, Self::BASE);
        }
        print.sum %= Self::PRIME;
        print
    }

    fn then(self, next: Self) -> Self {
        Self {
            sum: (Self::times(self.sum, next.power) + next.sum) % Self::PRIME,
            power: Self::times(self.power, next.power),
        }
    }
}

/// How many cells of the screen a letter takes. Those that join the one before take none.
fn width(letter: char, column: usize) -> usize {
    match letter {
        ' '..='~' => 1,
        '\t' => TAB - column % TAB,
        _ => letter.width().unwrap_or(1),
    }
}

fn columns(line: &str) -> usize {
    if line.bytes().all(|byte| matches!(byte, b' '..=b'~')) {
        return line.len();
    }
    line.chars()
        .fold(0, |column, letter| column + width(letter, column))
}

#[derive(Clone, Debug)]
pub struct Piece {
    /// None while it is only on the server.
    text: Option<Arc<str>>,
    length: usize,
    /// How many line breaks are in it.
    breaks: usize,
    /// The columns up to the first line break and after the last one, and those of the widest line.
    head: usize,
    tail: usize,
    widest: usize,
    print: Print,
    /// Where it is in the file, while it is the same there.
    place: Option<Place>,
    /// The same in the file that is being saved.
    next: Option<Place>,
    /// Its lines end like in Windows.
    crlf: bool,
    /// It is no UTF-8, so the text is not exactly what the file has.
    broken: bool,
}

impl Piece {
    fn new(text: &str, crlf: bool) -> Self {
        let breaks = text.bytes().filter(|byte| *byte == b'\n').count();
        let mut lines = text.split('\n').map(columns);
        let head = lines.next().unwrap_or(0);
        let (mut tail, mut widest) = (head, head);
        for line in lines {
            tail = line;
            widest = widest.max(line);
        }
        Self {
            length: text.len(),
            breaks,
            head,
            tail,
            widest,
            print: Print::of(text),
            text: Some(text.into()),
            place: None,
            next: None,
            crlf,
            broken: false,
        }
    }

    /// `crlf` is for those without a line break.
    fn read(bytes: &[u8], start: u64, crlf: bool) -> Self {
        let place = Some(Place {
            start,
            length: bytes.len() as u64,
        });
        let Ok(text) = std::str::from_utf8(bytes) else {
            let text = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
            return Self {
                place,
                broken: true,
                ..Self::new(&text, false)
            };
        };
        // With mixed line ends every one stays as it is.
        let both = text.matches("\r\n").count();
        let all = |one| text.bytes().filter(|byte| *byte == one).count();
        let piece = match (both, all(b'\n'), all(b'\r')) {
            (0, 0, 0) => Self::new(text, crlf),
            (1.., breaks, returns) if both == breaks && both == returns => {
                Self::new(&text.replace("\r\n", "\n"), true)
            }
            _ => Self::new(text, false),
        };
        Self { place, ..piece }
    }

    fn bytes(&self, text: &str) -> Vec<u8> {
        if self.crlf {
            text.replace('\n', "\r\n").into_bytes()
        } else {
            text.as_bytes().to_vec()
        }
    }

    fn split(&self, at: usize) -> Result<(Self, Self), Stop> {
        let text = self.text.as_deref().ok_or(Stop::Missing(0))?;
        if self.broken {
            return Err(Stop::Broken);
        }
        let (before, after) = text.split_at(at);
        let mut both = (Self::new(before, self.crlf), Self::new(after, self.crlf));
        let first = at + if self.crlf { both.0.breaks } else { 0 };
        let cut = |place: Place| {
            let middle = place.start + first as u64;
            let before = Place {
                start: place.start,
                length: first as u64,
            };
            let after = Place {
                start: middle,
                length: place.end() - middle,
            };
            (before, after)
        };
        (both.0.place, both.1.place) = self.place.map(cut).unzip();
        (both.0.next, both.1.next) = self.next.map(cut).unzip();
        Ok(both)
    }

    /// One of two that are beside each other, if both are here.
    fn join(&self, after: &Self) -> Option<Self> {
        let (first, second) = (self.text.as_deref()?, after.text.as_deref()?);
        if self.broken || after.broken {
            return None;
        }
        // The ends of lines are not the same.
        if self.crlf != after.crlf && self.breaks > 0 && after.breaks > 0 {
            return None;
        }
        let crlf = if self.breaks == 0 {
            after.crlf
        } else {
            self.crlf
        };
        let mut joined = Self::new(&[first, second].concat(), crlf);
        let both = |a: Option<Place>, b: Option<Place>| a?.joined(b?);
        joined.place = both(self.place, after.place);
        joined.next = both(self.next, after.next);
        Some(joined)
    }

    fn ends_a_line(&self) -> bool {
        self.breaks > 0 && self.tail == 0
    }
}

/// What was read from a file, already cut into pieces, because that takes a moment.
#[derive(Debug)]
pub struct Batch {
    pieces: Vec<Piece>,
    used: u64,
}

impl Batch {
    /// Of a file with this size, from this place on. `crlf` is how the lines of the text end.
    pub fn new(bytes: &[u8], start: u64, size: u64, crlf: bool) -> Self {
        let is_end = start + bytes.len() as u64 >= size;
        let (pieces, used) = pieces_of(bytes, start, is_end, crlf);
        Self {
            pieces,
            used: used as u64,
        }
    }
}

/// Cuts what comes from the file into pieces. Returns how many bytes they have: a line that goes on
/// behind the end is left for the next time.
fn pieces_of(bytes: &[u8], start: u64, is_end: bool, crlf: bool) -> (Vec<Piece>, usize) {
    let (mut pieces, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let rest = &bytes[at..];
        let part = &rest[..rest.len().min(PIECE)];
        let is_last = part.len() == rest.len();
        let line = part.iter().rposition(|byte| *byte == b'\n');
        let length = match line {
            _ if is_last && is_end => part.len(),
            Some(line) => line + 1,
            None if is_last && at > 0 => break,
            None => {
                // In the middle of a line, but not of a letter or a line break.
                let is_inside = |at: usize| {
                    rest.get(at).is_some_and(|byte| byte & 0xC0 == 0x80) || rest[at - 1] == b'\r'
                };
                let cuts = (part.len().saturating_sub(4).max(1)..=part.len()).rev();
                let cut = { cuts }.find(|at| !is_inside(*at));
                cut.unwrap_or(part.len())
            }
        };
        pieces.push(Piece::read(&rest[..length], start + at as u64, crlf));
        at += length;
    }
    (pieces, at)
}

/// Cuts a new text into pieces.
fn pieces_of_text(text: &str, crlf: bool) -> Vec<Piece> {
    let (mut pieces, mut rest) = (Vec::new(), text);
    while !rest.is_empty() {
        let length = if rest.len() <= PIECE * 2 {
            rest.len()
        } else {
            let end = rest.floor_char_boundary(PIECE);
            rest[..end].rfind('\n').map_or(end, |line| line + 1)
        };
        let (part, after) = rest.split_at(length);
        pieces.push(Piece::new(part, crlf));
        rest = after;
    }
    pieces
}

/// A letter in a line, or the first cell behind it.
pub struct Letter {
    pub letter: char,
    /// Its first cell, and how many there are.
    pub column: usize,
    pub width: usize,
    /// Its place in the text.
    pub at: usize,
}

/// A change that can be taken back: here so many bytes were added in the place of these pieces.
#[derive(Debug)]
struct Edit {
    at: usize,
    added: usize,
    /// The last letter of them, if it was typed.
    typed: Option<char>,
    removed: Vec<Piece>,
}

impl Edit {
    fn size(&self) -> usize {
        let here = self.removed.iter().filter(|piece| piece.text.is_some());
        here.map(|piece| piece.length).sum()
    }
}

fn length_of(pieces: &[Piece]) -> usize {
    pieces.iter().map(|piece| piece.length).sum()
}

#[derive(Default)]
pub struct Document {
    pieces: Vec<Piece>,
    /// How far the file was read, and its size.
    read: u64,
    size: u64,
    bom: bool,
    crlf: bool,
    /// The text as it is in the file, as far as that was read.
    saved: Option<(Print, usize)>,
    /// The same for the one that is being saved.
    saving: Option<(Print, usize)>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
}

impl Document {
    /// From the beginning of a file with this size. None when it is no text.
    pub fn open(bytes: &[u8], size: u64) -> Option<Self> {
        let bom = bytes.starts_with(b"\xEF\xBB\xBF");
        let start = if bom { 3 } else { 0 };
        let mut document = Self {
            read: start as u64,
            size,
            bom,
            saved: Some((Print::EMPTY, 0)),
            ..Self::default()
        };
        document.add(Batch::new(&bytes[start..], start as u64, size, false));
        let is_text = |piece: &Piece| {
            !piece.broken
                && !piece
                    .text
                    .as_deref()
                    .is_some_and(|text| text.contains('\0'))
        };
        document.pieces.iter().all(is_text).then_some(document)
    }

    /// The size of the file, and whether its lines end like in Windows.
    pub fn kind(&self) -> (u64, bool) {
        (self.size, self.crlf)
    }

    /// Takes what comes next in the file.
    pub fn add(&mut self, next: Batch) {
        if self.pieces.is_empty() {
            self.crlf = next.pieces.iter().any(|piece| piece.crlf);
        }
        self.read += next.used;
        for piece in next.pieces {
            if let Some((print, length)) = &mut self.saved {
                *print = print.then(piece.print);
                *length += piece.length;
            }
            self.pieces.push(piece);
        }
    }

    /// The next bytes of the file, up to this many.
    pub fn unread(&self, most: u64) -> Option<Place> {
        let length = (self.size - self.read).min(most);
        (length > 0).then_some(Place {
            start: self.read,
            length,
        })
    }

    /// The end of what was read, if it is still the same here.
    pub fn last(&self) -> Option<Place> {
        let place = self.pieces.last()?.place?;
        (place.end() == self.read).then_some(place)
    }

    /// Whether a piece from this place of the file still looks like these bytes.
    pub fn is_same(&self, place: Place, bytes: &[u8]) -> bool {
        let mut pieces = self.pieces.iter().rev();
        let piece = pieces.find(|piece| piece.place == Some(place));
        piece.is_none_or(|piece| Piece::read(bytes, place.start, piece.crlf).print == piece.print)
    }

    pub fn is_complete(&self) -> bool {
        self.read == self.size
    }

    /// How much of the file was read, from 0 to 1.
    pub fn progress(&self) -> f64 {
        if self.is_complete() {
            1.
        } else {
            self.read as f64 / self.size as f64
        }
    }

    pub fn read_so_far(&self) -> u64 {
        self.read
    }

    /// What has to be read for this piece. Others beside it come along.
    pub fn missing(&self, piece: usize, most: u64) -> Option<Place> {
        let is_missing = |piece: &&Piece| piece.text.is_none();
        let mut pieces = self.pieces.get(piece..)?.iter().take_while(is_missing);
        let mut place = pieces.next()?.place?;
        for piece in pieces {
            let joined = piece.place.and_then(|next| place.joined(next));
            match joined.filter(|joined| joined.length <= most) {
                Some(joined) => place = joined,
                None => break,
            }
        }
        Some(place)
    }

    /// Takes what was missing. False when the file has something else there now.
    pub fn fill(&mut self, place: Place, bytes: &[u8]) -> bool {
        for piece in self.pieces.iter_mut().filter(|piece| piece.text.is_none()) {
            let Some(own) = piece.place else { continue };
            if own.start < place.start || own.end() > place.end() {
                continue;
            }
            let start = (own.start - place.start) as usize;
            let Some(bytes) = bytes.get(start..start + own.length as usize) else {
                return false;
            };
            let read = Piece::read(bytes, own.start, piece.crlf);
            if read.print != piece.print {
                return false;
            }
            piece.text = read.text;
        }
        true
    }

    /// Forgets texts that are on the server as well, until no more than this many bytes are left. Those
    /// around these lines stay, and so do those at these places.
    pub fn give_back(&mut self, most: usize, lines: Range<usize>, places: &[usize]) {
        let here = |piece: &Piece| piece.text.is_some() && piece.place.is_some();
        let sizes = self.pieces.iter().filter(|piece| here(piece));
        let mut all: usize = sizes.map(|piece| piece.length).sum();
        if all <= most {
            return;
        }
        let (mut line, mut at, mut far) = (0, 0, Vec::new());
        for (number, piece) in self.pieces.iter().enumerate() {
            let (last, end) = (line + piece.breaks, at + piece.length);
            let is_used = places.iter().any(|place| (at..=end).contains(place));
            let distance = lines
                .start
                .saturating_sub(last)
                .max(line.saturating_sub(lines.end));
            if here(piece) && !is_used && distance > 0 {
                far.push((distance, number));
            }
            (line, at) = (last, end);
        }
        far.sort_unstable_by(|a, b| b.cmp(a));
        for (_, number) in far {
            if all <= most {
                break;
            }
            all -= self.pieces[number].length;
            self.pieces[number].text = None;
        }
    }

    // Where things are

    pub fn length(&self) -> usize {
        length_of(&self.pieces)
    }

    /// The lines that are known. Behind them there may be more to read.
    pub fn lines(&self) -> usize {
        let breaks: usize = self.pieces.iter().map(|piece| piece.breaks).sum();
        let goes_on = self.is_complete() || !self.pieces.last().is_some_and(Piece::ends_a_line);
        breaks + usize::from(goes_on)
    }

    /// The columns of the widest line.
    pub fn widest(&self) -> usize {
        let (mut widest, mut open) = (0, 0);
        for piece in &self.pieces {
            widest = widest.max(open + piece.head).max(piece.widest);
            open = if piece.breaks == 0 {
                open + piece.head
            } else {
                piece.tail
            };
        }
        widest
    }

    fn text_of(&self, number: usize) -> Result<&str, Stop> {
        let text = self.pieces[number].text.as_deref();
        text.ok_or(Stop::Missing(number))
    }

    /// Where a piece starts in the text.
    pub fn start_of(&self, piece: usize) -> usize {
        length_of(&self.pieces[..piece])
    }

    /// The next place before this one where a letter starts.
    pub fn boundary(&self, at: usize) -> usize {
        let (number, inside) = self.spot(at);
        let text = self
            .pieces
            .get(number)
            .and_then(|piece| piece.text.as_deref());
        at - inside + text.map_or(0, |text| text.floor_char_boundary(inside))
    }

    /// The piece at a place, and where in it that is. At the end it is the one behind the last.
    fn spot(&self, at: usize) -> (usize, usize) {
        let mut rest = at;
        for (number, piece) in self.pieces.iter().enumerate() {
            if rest < piece.length {
                return (number, rest);
            }
            rest -= piece.length;
        }
        (self.pieces.len(), 0)
    }

    /// Where a line starts: the piece, the place in it and the place in the text.
    fn start(&self, line: usize) -> Result<(usize, usize, usize), Stop> {
        let (mut left, mut at) = (line, 0);
        if line == 0 {
            return Ok((0, 0, 0));
        }
        for (number, piece) in self.pieces.iter().enumerate() {
            if left <= piece.breaks {
                let text = self.text_of(number)?;
                let mut breaks = text.match_indices('\n');
                let inside = breaks.nth(left - 1).map_or(piece.length, |(at, _)| at + 1);
                let is_last = number + 1 == self.pieces.len();
                if inside == piece.length && is_last && !self.is_complete() {
                    return Err(Stop::Unread);
                }
                return Ok(if inside == piece.length {
                    (number + 1, 0, at + inside)
                } else {
                    (number, inside, at + inside)
                });
            }
            left -= piece.breaks;
            at += piece.length;
        }
        Err(Stop::Unread)
    }

    pub fn line_start(&self, line: usize) -> Result<usize, Stop> {
        self.start(line).map(|start| start.2)
    }

    /// The line and the column of a place.
    pub fn position(&self, at: usize) -> Result<(usize, usize), Stop> {
        let (number, inside) = self.spot(at);
        let before = &self.pieces[..number];
        let line: usize = before.iter().map(|piece| piece.breaks).sum();
        let (mut breaks, mut column) = (0, None);
        if inside > 0 {
            let text = &self.text_of(number)?[..inside];
            breaks = text.bytes().filter(|byte| *byte == b'\n').count();
            if let Some(start) = text.rfind('\n') {
                return Ok((line + breaks, columns(&text[start + 1..])));
            }
            column = Some(columns(text));
        }
        let mut column = column.unwrap_or(0);
        for piece in before.iter().rev() {
            column += piece.tail;
            if piece.breaks > 0 {
                break;
            }
        }
        Ok((line + breaks, column))
    }

    /// Goes through a line from the letter that is at this column. Stops when `each` returns false. At the
    /// end of the line it returns the place of that and its column.
    pub fn walk(
        &self,
        line: usize,
        from: usize,
        mut each: impl FnMut(Letter) -> bool,
    ) -> Result<Option<(usize, usize)>, Stop> {
        let (number, mut inside, mut at) = self.start(line)?;
        // The column where the piece begins, because tabs start anew with each.
        let mut base = 0;
        for number in number..self.pieces.len() {
            let piece = &self.pieces[number];
            if inside == 0 && piece.breaks == 0 && base + piece.head <= from {
                base += piece.head;
                at += piece.length;
                continue;
            }
            let mut column = 0;
            for (place, letter) in self.text_of(number)?[inside..].char_indices() {
                if letter == '\n' {
                    return Ok(Some((at + place, base + column)));
                }
                let width = width(letter, column);
                let one = Letter {
                    letter,
                    column: base + column,
                    width,
                    at: at + place,
                };
                column += width;
                if base + column > from && !each(one) {
                    return Ok(None);
                }
            }
            base += column;
            at += piece.length - inside;
            inside = 0;
        }
        Ok(Some((at, base)))
    }

    /// The place in a line that is nearest to this column.
    pub fn place(&self, line: usize, column: f64) -> Result<usize, Stop> {
        let mut found = None;
        let end = self.walk(line, column.max(0.) as usize, |one| {
            let is_it = one.width > 0 && column < one.column as f64 + one.width as f64 / 2.;
            if is_it {
                found = Some(one.at);
            }
            !is_it
        })?;
        Ok(found.or(end.map(|end| end.0)).unwrap_or(0))
    }

    /// Where the line at this place ends.
    pub fn line_end(&self, at: usize) -> Result<usize, Stop> {
        let (number, mut inside) = self.spot(at);
        let mut start = at - inside;
        for number in number..self.pieces.len() {
            if self.pieces[number].breaks > 0
                && let Some(end) = self.text_of(number)?[inside..].find('\n')
            {
                return Ok(start + inside + end);
            }
            start += self.pieces[number].length;
            inside = 0;
        }
        Ok(start)
    }

    pub fn letter_after(&self, at: usize) -> Result<Option<char>, Stop> {
        let (number, inside) = self.spot(at);
        if number < self.pieces.len() {
            return Ok(self.text_of(number)?[inside..].chars().next());
        }
        if self.is_complete() {
            Ok(None)
        } else {
            Err(Stop::Unread)
        }
    }

    pub fn letter_before(&self, at: usize) -> Result<Option<char>, Stop> {
        let (number, inside) = self.spot(at);
        match (number, inside) {
            (0, 0) => Ok(None),
            (_, 0) => Ok(self.text_of(number - 1)?.chars().next_back()),
            _ => Ok(self.text_of(number)?[..inside].chars().next_back()),
        }
    }

    /// What is between two places, up to this many bytes.
    pub fn text(&self, range: Range<usize>, most: usize) -> Result<String, Stop> {
        if range.len() > most {
            return Err(Stop::TooMuch);
        }
        let (mut text, mut at) = (String::with_capacity(range.len()), 0);
        for (number, piece) in self.pieces.iter().enumerate() {
            let (from, to) = (range.start.max(at), range.end.min(at + piece.length));
            if from < to {
                text.push_str(&self.text_of(number)?[from - at..to - at]);
            }
            at += piece.length;
        }
        Ok(text)
    }

    /// The next occurrence from a place on, or the last before it. Case does not matter for the letters
    /// of English, and `wanted` is in small ones.
    pub fn find(&self, wanted: &str, from: usize, back: bool) -> Result<Option<usize>, Stop> {
        let (mut number, inside) = self.spot(from);
        let mut start = from - inside;
        if back {
            loop {
                if start < from {
                    let text = self.window(number, wanted.len())?;
                    let end = text.floor_char_boundary((from - start).min(text.len()));
                    if let Some(at) = text[..end].rfind(wanted) {
                        return Ok(Some(start + at));
                    }
                }
                if number == 0 {
                    return Ok(None);
                }
                number -= 1;
                start -= self.pieces[number].length;
            }
        }
        for number in number..self.pieces.len() {
            let text = self.window(number, wanted.len())?;
            let skip = from.saturating_sub(start);
            if let Some(at) = text[skip..].find(wanted) {
                return Ok(Some(start + skip + at));
            }
            start += self.pieces[number].length;
        }
        if self.is_complete() {
            Ok(None)
        } else {
            Err(Stop::Unread)
        }
    }

    /// The text of a piece in small letters, with the beginning of the next one when a line goes on there.
    fn window(&self, number: usize, wanted: usize) -> Result<String, Stop> {
        let mut text = self.text_of(number)?.to_ascii_lowercase();
        let mut wanted = wanted - 1;
        for next in number + 1..self.pieces.len() {
            if wanted == 0 || self.pieces[next - 1].ends_a_line() {
                break;
            }
            let more = self.text_of(next)?;
            let end = more.floor_char_boundary(wanted.min(more.len()));
            text.push_str(&more[..end].to_ascii_lowercase());
            wanted -= end;
            if end < more.len() {
                break;
            }
        }
        Ok(text)
    }

    // Changes

    /// Cuts the piece at a place in two, so that one starts there. Returns its number.
    fn cut(&mut self, at: usize) -> Result<usize, Stop> {
        let (number, inside) = self.spot(at);
        if inside > 0 {
            self.text_of(number)?;
            let (before, after) = self.pieces[number].split(inside)?;
            self.pieces.splice(number..=number, [before, after]);
            return Ok(number + 1);
        }
        Ok(number)
    }

    /// Puts pieces in the place of others, and returns those.
    fn exchange(&mut self, range: Range<usize>, new: Vec<Piece>) -> Result<Vec<Piece>, Stop> {
        // Nothing changes when one of them cannot be cut.
        for at in [range.start, range.end] {
            let (number, inside) = self.spot(at);
            if inside > 0 {
                self.text_of(number)?;
                if self.pieces[number].broken {
                    return Err(Stop::Broken);
                }
            }
        }
        let first = self.cut(range.start)?;
        let last = self.cut(range.end)?;
        let count = new.len();
        let old = self.pieces.splice(first..last, new).collect();
        self.tidy(first.saturating_sub(1), first + count + 1);
        Ok(old)
    }

    /// Joins small pieces and those in the middle of a line, and cuts large ones.
    fn tidy(&mut self, first: usize, end: usize) {
        let end = end.min(self.pieces.len());
        let mut tidy: Vec<Piece> = Vec::new();
        for piece in &self.pieces[first..end] {
            let joined = tidy.last().and_then(|last| {
                let together = last.length + piece.length;
                let belongs = !last.ends_a_line() && together <= PIECE * 4;
                (belongs || together <= PIECE)
                    .then(|| last.join(piece))
                    .flatten()
            });
            match joined {
                Some(joined) => *tidy.last_mut().expect("there is one") = joined,
                None => tidy.push(piece.clone()),
            }
        }
        let mut done = Vec::new();
        for mut piece in tidy {
            while piece.length > PIECE * 2 {
                let Some(text) = piece.text.as_deref().filter(|_| !piece.broken) else {
                    break;
                };
                let half = text.floor_char_boundary(PIECE);
                let at = text[..half].rfind('\n').map_or(half, |line| line + 1);
                let Ok((before, after)) = piece.split(at) else {
                    break;
                };
                done.push(before);
                piece = after;
            }
            done.push(piece);
        }
        done.retain(|piece| piece.length > 0);
        self.pieces.splice(first..end, done);
    }

    /// Puts a text in the place of another one, as a step that can be taken back.
    pub fn replace(&mut self, range: Range<usize>, text: &str) -> Result<(), Stop> {
        let new = pieces_of_text(text, self.crlf);
        let removed = self.exchange(range.clone(), new)?;
        if removed.is_empty() && text.is_empty() {
            return Ok(());
        }
        self.redo.clear();
        let mut letters = text.chars();
        let edit = Edit {
            at: range.start,
            added: text.len(),
            typed: letters.next().filter(|_| letters.next().is_none()),
            removed,
        };
        if let Some(edit) = self.goes_on(edit) {
            self.undo.push(edit);
        }
        let mut all: usize = self.undo.iter().map(Edit::size).sum();
        while all > HISTORY && self.undo.len() > 1 {
            all -= self.undo.remove(0).size();
        }
        Ok(())
    }

    /// Makes one step of two when the user goes on typing or deleting, word by word.
    fn goes_on(&mut self, next: Edit) -> Option<Edit> {
        let Some(last) = self.undo.last_mut() else {
            return Some(next);
        };
        if let (Some(before), Some(letter)) = (last.typed, next.typed)
            && next.removed.is_empty()
            && next.at == last.at + last.added
            && (!before.is_whitespace() || letter.is_whitespace())
        {
            last.added += next.added;
            last.typed = next.typed;
            return None;
        }
        // A letter that was deleted beside the last one.
        let only = |edit: &Edit| match edit.removed.as_slice() {
            [one] if edit.added == 0 && one.length < PIECE => one.text.clone(),
            _ => None,
        };
        if let (Some(before), Some(letter)) = (only(last), only(&next))
            && letter.chars().count() == 1
            && !before.starts_with('\n')
        {
            let text = if next.at + next.removed[0].length == last.at {
                Some([&*letter, &*before].concat())
            } else if next.at == last.at && !before.ends_with('\n') {
                Some([&*before, &*letter].concat())
            } else {
                None
            };
            if let Some(text) = text {
                last.at = next.at;
                last.removed = vec![Piece::new(&text, last.removed[0].crlf)];
                return None;
            }
        }
        Some(next)
    }

    /// Takes back the last step, or with `again` makes the last one that was taken back once more. Returns
    /// where the cursor belongs.
    pub fn step(&mut self, again: bool) -> Result<Option<usize>, Stop> {
        let from = if again {
            &mut self.redo
        } else {
            &mut self.undo
        };
        // What is only on the server is about to go there as well.
        let is_only_there = |edit: &mut Edit| edit.removed.iter().any(|piece| piece.text.is_none());
        let is_saving = self.saving.is_some();
        let Some(edit) = from.pop_if(|edit| !(is_saving && is_only_there(edit))) else {
            return Ok(None);
        };
        let added = length_of(&edit.removed);
        let removed = match self.exchange(edit.at..edit.at + edit.added, edit.removed.clone()) {
            Ok(removed) => removed,
            Err(stop) => {
                let from = if again {
                    &mut self.redo
                } else {
                    &mut self.undo
                };
                from.push(edit);
                return Err(stop);
            }
        };
        let cursor = edit.at + added;
        let back = Edit {
            added,
            typed: None,
            removed,
            ..edit
        };
        let to = if again {
            &mut self.undo
        } else {
            &mut self.redo
        };
        to.push(back);
        Ok(Some(cursor))
    }

    fn now(&self) -> (Print, usize) {
        let prints = self.pieces.iter().map(|piece| piece.print);
        (prints.fold(Print::EMPTY, Print::then), self.length())
    }

    /// Whether the text is another one than in the file. While that is written nobody knows.
    pub fn is_changed(&self) -> bool {
        self.saving.is_some() || self.saved != Some(self.now())
    }

    // Saving

    /// What the new file consists of. `whole` sends all of it, which needs a file that was read to its end.
    pub fn parts(&mut self, whole: bool) -> Vec<Part> {
        let mut parts = Vec::new();
        let mut place = 0;
        let mut push = |part: Part| match (parts.last_mut(), part) {
            (_, Part::Old { length: 0, .. }) => {}
            (Some(Part::New(all)), Part::New(bytes)) => all.extend(bytes),
            (
                Some(Part::Old { start, length }),
                Part::Old {
                    start: next,
                    length: more,
                },
            ) if *start + *length == next => *length += more,
            (_, part) => parts.push(part),
        };
        if self.bom {
            push(Part::New(b"\xEF\xBB\xBF".to_vec()));
            place = 3;
        }
        for piece in &mut self.pieces {
            let part = match (piece.place, &piece.text) {
                (Some(place), text) if !whole || piece.broken || text.is_none() => Part::Old {
                    start: place.start,
                    length: place.length,
                },
                (_, Some(text)) => Part::New(piece.bytes(text)),
                (_, None) => unreachable!("a changed piece stays here"),
            };
            let length = match &part {
                Part::Old { length, .. } => *length,
                Part::New(bytes) => bytes.len() as u64,
            };
            piece.next = Some(Place {
                start: place,
                length,
            });
            place += length;
            push(part);
        }
        push(Part::Old {
            start: self.read,
            length: self.size - self.read,
        });
        self.saving = Some(self.now());
        parts
    }

    /// Whether everything can be sent without the file that is there.
    pub fn is_here(&self) -> bool {
        let is_here = |piece: &Piece| piece.text.is_some() && !piece.broken;
        self.is_complete() && self.pieces.iter().all(is_here)
    }

    /// The parts are the file now, which has this size, or they are not.
    pub fn stored(&mut self, size: Option<u64>) {
        let steps = self.undo.iter_mut().chain(&mut self.redo);
        let old = steps.flat_map(|edit| &mut edit.removed);
        for piece in self.pieces.iter_mut().chain(old) {
            let next = piece.next.take();
            if size.is_some() {
                piece.place = next;
            }
        }
        let saving = self.saving.take();
        let Some(size) = size else { return };
        self.saved = saving;
        let rest = self.size - self.read;
        self.read = size.saturating_sub(rest);
        self.size = size;
        // What was only on the server and is not in the new file is gone for good.
        for steps in [&mut self.undo, &mut self.redo] {
            let is_lost = |edit: &Edit| {
                let mut pieces = edit.removed.iter();
                pieces.any(|piece| piece.text.is_none() && piece.place.is_none())
            };
            if let Some(last) = steps.iter().rposition(is_lost) {
                steps.drain(..=last);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(document: &Document) -> String {
        document.text(0..document.length(), usize::MAX).unwrap()
    }

    fn opened(text: &str) -> Document {
        Document::open(text.as_bytes(), text.len() as u64).unwrap()
    }

    /// What the server makes of the parts.
    fn made(parts: &[Part], old: &[u8]) -> Vec<u8> {
        let parts = parts.iter().map(|part| match part {
            Part::Old { start, length } => &old[*start as usize..(start + length) as usize],
            Part::New(bytes) => bytes,
        });
        parts.collect::<Vec<_>>().concat()
    }

    #[test]
    fn there_and_back() {
        let mut document = opened("one\n");
        let steps: [(Range<usize>, &str); 12] = [
            (3..3, "ż"),
            (5..5, "ó"),
            (7..7, "\t"),
            (8..8, "\n"),
            (9..9, "a"),
            (0..9, ""),
            (0..1, ""),
            (0..1, ""),
            (0..0, "pasted\ntext"),
            (10..11, ""),
            (9..10, ""),
            (9..9, "a"),
        ];
        for (range, text) in steps {
            document.replace(range, text).unwrap();
        }
        let last = all(&document);
        let mut seen = Vec::new();
        while let Some(cursor) = document.step(false).unwrap() {
            assert!(all(&document).is_char_boundary(cursor));
            seen.push(all(&document));
        }
        // What is typed or deleted in one go is one step.
        let expected = [
            "pasted\nte",
            "pasted\ntext",
            "",
            "a\n",
            "oneżó\t\na\n",
            "oneżó\t\n\n",
            "one\n",
        ];
        assert_eq!(seen, expected);
        assert!(!document.is_changed());
        while document.step(true).unwrap().is_some() {}
        assert_eq!(all(&document), last);
        // After something new there is no way back to what was undone.
        document.step(false).unwrap();
        document.replace(0..0, "new").unwrap();
        assert_eq!(document.step(true), Ok(None));
    }

    #[test]
    fn texts_come_back_as_they_were() {
        for bytes in [
            &b""[..],
            b"a\nb\n",
            b"a\r\nb\r\n",
            b"a\r\nb\n",
            b"a\rb",
            b"a\r\r\n",
            b"\xEF\xBB\xBFa\r\n",
            "zażółć\nzażółćzażółćzażółćzażółćzażółć\r\n\r\n\r\n\r\n\r\n\r\n\r\n\r\n\r\na\n"
                .as_bytes(),
        ] {
            let mut document = Document::open(bytes, bytes.len() as u64).unwrap();
            assert!(!document.is_changed());
            let parts = document.parts(true);
            assert_eq!(made(&parts, b""), bytes);
            let parts = document.parts(false);
            assert_eq!(made(&parts, bytes), bytes);
            // Also when it has been changed and brought back.
            document.replace(0..0, "x").unwrap();
            document.replace(0..1, "").unwrap();
            let parts = document.parts(false);
            assert_eq!(made(&parts, bytes), bytes);
        }
        assert!(Document::open(b"\xBF", 1).is_none());
        assert!(Document::open(b"a\0b", 3).is_none());
    }

    #[test]
    fn what_is_no_text_stays() {
        let mut bytes = b"some lines\nof a text\nand one\nthat is none: ".to_vec();
        let start = bytes.len();
        bytes.extend(b"\xBF\nlast\n");
        let mut document = Document::open(&bytes[..30], bytes.len() as u64).unwrap();
        assert_eq!(document.line_start(9), Err(Stop::Unread));
        let next = document.unread(1000).unwrap();
        let size = bytes.len() as u64;
        document.add(Batch::new(
            &bytes[next.start as usize..],
            next.start,
            size,
            false,
        ));
        assert!(document.is_complete() && !document.is_here());
        assert_eq!(document.replace(start..start, "x"), Err(Stop::Broken));
        document.replace(0..4, "Some").unwrap();
        let parts = document.parts(false);
        bytes[0] = b'S';
        assert_eq!(made(&parts, &bytes), bytes);
    }

    #[test]
    fn finding() {
        let find = |text: &str, wanted, from, back| {
            let found = opened(text).find(wanted, from, back);
            found.unwrap()
        };
        assert_eq!(find("Port port", "port", 0, false), Some(0));
        assert_eq!(find("Port port", "port", 4, false), Some(5));
        assert_eq!(find("Port port", "port", 9, false), None);
        assert_eq!(find("Port port", "port", 5, true), Some(0));
        assert_eq!(find("Port port", "port", 0, true), None);
        let long = "one line that is longer than a piece żółw and goes on";
        assert_eq!(find(long, "żółw", 0, false), long.find("żółw"));
        assert_eq!(find(long, "żółw", long.len(), true), long.find("żółw"));
        for (at, letter) in long.char_indices() {
            let end = at + letter.len_utf8();
            assert_eq!(find(long, &long[at..], 0, false), long.find(&long[at..]));
            assert_eq!(find(long, &long[..end], end, true), Some(0));
        }
    }

    /// Does the same to a document and to a plain text, whatever comes into its mind.
    #[test]
    fn like_a_plain_text() {
        let mut seed = 7_u64;
        let mut random = move |below: usize| {
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (seed >> 33) as usize % below.max(1)
        };
        let some = [
            "a",
            "ż",
            "\n",
            "\t",
            "word ",
            "one\ntwo\n",
            "a line that is longer than one piece is",
            "漢",
            "e\u{301}",
        ];
        for round in 0..200 {
            let mut plain: String = (0..random(60)).map(|_| some[random(some.len())]).collect();
            let crlf = round % 2 == 0;
            let raw = |plain: &str| {
                let plain = if crlf {
                    plain.replace('\n', "\r\n")
                } else {
                    plain.to_owned()
                };
                plain.into_bytes()
            };
            let mut file = raw(&plain);
            let size = file.len() as u64;
            let mut document = Document::open(&file[..file.len().min(40)], size).unwrap();
            while let Some(next) = document.unread(50) {
                let start = next.start as usize;
                let part = &file[start..start + next.length as usize];
                let (size, crlf) = document.kind();
                document.add(Batch::new(part, next.start, size, crlf));
            }
            assert_eq!(all(&document), plain);
            for _ in 0..40 {
                let boundary = |at: usize, plain: &str| plain.floor_char_boundary(at);
                let a = boundary(random(plain.len() + 1), &plain);
                let b = boundary((a + random(30)).min(plain.len()), &plain);
                match random(6) {
                    0..3 => {
                        let new = if random(3) == 0 {
                            ""
                        } else {
                            some[random(some.len())]
                        };
                        document.replace(a..b, new).unwrap();
                        plain.replace_range(a..b, new);
                    }
                    3 => {
                        let before = plain.clone();
                        if document.step(false).unwrap().is_some() {
                            plain = all(&document);
                            if random(2) == 0 {
                                document.step(true).unwrap();
                                plain = before;
                            }
                        }
                    }
                    4 => {
                        let parts = document.parts(false);
                        let new = made(&parts, &file);
                        if random(3) == 0 {
                            document.stored(None);
                        } else {
                            document.stored(Some(new.len() as u64));
                            assert!(!document.is_changed());
                            file = new;
                            if crlf == document.crlf {
                                assert_eq!(file, raw(&plain));
                            }
                        }
                    }
                    _ => {
                        document.give_back(0, 1..1, &[]);
                        while let Err(Stop::Missing(piece)) =
                            document.text(0..document.length(), usize::MAX)
                        {
                            let place = document.missing(piece, 40).unwrap();
                            let start = place.start as usize;
                            assert!(
                                document.fill(place, &file[start..start + place.length as usize])
                            );
                        }
                    }
                }
                assert_eq!(all(&document), plain);
                assert_eq!(document.lines(), plain.matches('\n').count() + 1);
                let a = plain.floor_char_boundary(a.min(plain.len()));
                let line = plain[..a].matches('\n').count();
                let start = plain[..a].rfind('\n').map_or(0, |at| at + 1);
                assert_eq!(document.line_start(line), Ok(start));
                let end = plain[a..].find('\n').map_or(plain.len(), |at| a + at);
                assert_eq!(document.line_end(a), Ok(end));
                let (its_line, column) = document.position(a).unwrap();
                assert_eq!(its_line, line);
                let near = document.place(line, column as f64).unwrap();
                assert_eq!(document.position(near).unwrap().1, column);
                assert_eq!(document.letter_after(a), Ok(plain[a..].chars().next()));
                assert_eq!(
                    document.letter_before(a),
                    Ok(plain[..a].chars().next_back())
                );
                let wanted = ["one", "ż", "a line that is", "x"][random(4)];
                assert_eq!(
                    document.find(wanted, a, false),
                    Ok(plain[a..].find(wanted).map(|at| a + at))
                );
                assert_eq!(document.find(wanted, a, true), Ok(plain[..a].rfind(wanted)));
            }
        }
    }
}
