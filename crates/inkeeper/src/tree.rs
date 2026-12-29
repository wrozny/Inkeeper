//! The tree of files: which folders are open, what is in them and which rows that makes.
//!
//! It is the model of the list itself, so a row is only made when it is drawn. A folder with ten
//! thousand files costs one list of numbers.

use crate::{FileKind, FileMove, FileRow};
use inkeeper_core::{
    arrange::is_inside,
    extract::{is_archive, own_folder},
    files::{self, Entry, Problem},
};
use slint::{Model, ModelNotify, ModelTracker};
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
};

struct Node {
    /// 0 for the ones at the top, whose name is their whole path.
    parent: u32,
    depth: i32,
    entry: Entry,
    open: bool,
    /// The list that is being waited for, 0 if none.
    asked: u64,
    children: Option<Vec<u32>>,
    problem: Option<Problem>,
}

#[derive(Clone, Copy, PartialEq)]
enum Line {
    File(u32),
    /// Says why there is nothing below this open folder.
    Note(u32),
}

#[derive(Default)]
struct Inner {
    nodes: HashMap<u32, Node>,
    top: Vec<u32>,
    lines: Vec<Line>,
    /// The one the keys move and the menu is for.
    selected: u32,
    /// All that are chosen, usually only that one.
    chosen: HashSet<u32>,
    /// Where a row of chosen ones begins.
    anchor: u32,
    last_id: u32,
    last_asked: u64,
}

#[derive(Default)]
pub struct Tree {
    inner: RefCell<Inner>,
    notify: ModelNotify,
}

/// A folder to read from the server. The number tells the answer from outdated ones.
pub struct Wanted {
    pub id: u32,
    pub asked: u64,
    pub path: Vec<u8>,
}

/// What the user sees about the chosen file.
pub struct About {
    pub id: u32,
    pub path: String,
    pub entry: Entry,
}

/// Names can hold line breaks and other things that would spoil a row.
pub fn readable(name: &[u8]) -> String {
    String::from_utf8_lossy(name).replace(char::is_control, "\u{fffd}")
}

/// Whole numbers read the same in every language, and up to four digits of them compare well.
pub fn size(bytes: u64) -> String {
    let (mut size, mut units) = (bytes, ["B", "KB", "MB", "GB", "TB"].into_iter());
    let mut unit = units.next().unwrap_or_default();
    while size >= 10_000 {
        let Some(next) = units.next() else { break };
        size = size / 1024 + u64::from(size % 1024 >= 512);
        unit = next;
    }
    format!("{size} {unit}")
}

/// Whether it could be a text. An archive never is.
pub fn can_edit(entry: &Entry) -> bool {
    !entry.folder && !entry.special && !is_archive(&entry.name)
}

impl Inner {
    fn add(&mut self, parent: u32, depth: i32, entry: Entry) -> u32 {
        self.last_id += 1;
        let node = Node {
            parent,
            depth,
            entry,
            open: false,
            asked: 0,
            children: None,
            problem: None,
        };
        self.nodes.insert(self.last_id, node);
        self.last_id
    }

    /// One more place at the top, by its whole path.
    fn add_top(&mut self, name: Vec<u8>) -> u32 {
        let entry = Entry {
            name,
            folder: true,
            link: false,
            special: false,
            size: 0,
            modified: None,
        };
        let id = self.add(0, 0, entry);
        self.top.push(id);
        id
    }

    fn make_lines(&mut self) {
        let mut lines = Vec::new();
        for id in &self.top {
            lines.push(Line::File(*id));
            self.lines_below(*id, &mut lines);
        }
        self.lines = lines;
    }

    fn remove(&mut self, id: u32) {
        if let Some(node) = self.nodes.remove(&id) {
            for child in node.children.into_iter().flatten() {
                self.remove(child);
            }
        }
    }

    fn path(&self, id: u32) -> Vec<u8> {
        match self.nodes.get(&id) {
            Some(node) if node.parent == 0 => node.entry.name.clone(),
            Some(node) => files::join(&self.path(node.parent), &node.entry.name),
            None => Vec::new(),
        }
    }

    /// The first place at the top is the home folder.
    fn home(&self) -> Vec<u8> {
        self.top.first().map_or(Vec::new(), |id| self.path(*id))
    }

    fn choose_only(&mut self, id: u32) {
        self.selected = id;
        self.anchor = id;
        self.chosen = HashSet::from([id]);
    }

    fn can_remove(&self, id: u32) -> bool {
        let is_inside = self.nodes.get(&id).is_some_and(|node| node.parent != 0);
        is_inside && !files::is_protected(&self.path(id), &self.home())
    }

    /// The lines below an open folder.
    fn lines_below(&self, id: u32, lines: &mut Vec<Line>) {
        let Some(node) = self.nodes.get(&id).filter(|node| node.open) else {
            return;
        };
        let children = node.children.as_deref().unwrap_or_default();
        if children.is_empty() || node.problem.is_some() {
            lines.push(Line::Note(id));
            return;
        }
        for child in children {
            lines.push(Line::File(*child));
            self.lines_below(*child, lines);
        }
    }

    fn place(&self, id: u32) -> Option<usize> {
        self.lines.iter().position(|line| *line == Line::File(id))
    }

    fn ask(&mut self, id: u32) -> Option<Wanted> {
        let path = self.path(id);
        self.last_asked += 1;
        let asked = self.last_asked;
        self.nodes.get_mut(&id)?.asked = asked;
        Some(Wanted { id, asked, path })
    }

    fn row(&self, line: Line) -> FileRow {
        let (Line::File(id) | Line::Note(id)) = line;
        let Some(node) = self.nodes.get(&id) else {
            return FileRow::default();
        };
        if let Line::Note(_) = line {
            let (kind, detail) = match &node.problem {
                Some(Problem::Denied) => (FileKind::Denied, ""),
                Some(Problem::Missing) => (FileKind::Missing, ""),
                Some(Problem::Other(reason) | Problem::Gone(reason)) => {
                    (FileKind::Failed, reason.as_str())
                }
                None if node.children.is_some() => (FileKind::Empty, ""),
                None => (FileKind::Loading, ""),
            };
            return FileRow {
                kind,
                depth: node.depth + 1,
                detail: detail.into(),
                ..Default::default()
            };
        }
        let entry = &node.entry;
        FileRow {
            id: id as i32,
            kind: if entry.folder {
                FileKind::Folder
            } else {
                FileKind::File
            },
            name: readable(&entry.name).into(),
            detail: if entry.folder {
                "".into()
            } else {
                size(entry.size).into()
            },
            depth: node.depth,
            open: node.open,
            link: entry.link,
            // The whole server is no download, and a device has no content.
            can_download: !entry.special && entry.name != b"/",
            can_remove: self.can_remove(id),
            can_edit: can_edit(entry),
            archive: !entry.folder && !entry.special && is_archive(&entry.name),
            own_folder: (own_folder(&entry.name).filter(|_| !entry.folder))
                .map(readable)
                .unwrap_or_default()
                .into(),
            chosen: self.chosen.contains(&id),
            hidden: entry.name.starts_with(b".") && node.parent != 0,
        }
    }
}

impl Tree {
    pub fn is_empty(&self) -> bool {
        self.inner.borrow().top.is_empty()
    }

    /// Starts over with the home folder, which is open.
    pub fn start(&self, home: Vec<u8>) {
        {
            let mut inner = self.inner.borrow_mut();
            let first = inner.add_top(home);
            inner.nodes.get_mut(&first).expect("just added").open = true;
            inner.choose_only(first);
            inner.make_lines();
        }
        self.notify.reset();
    }

    /// Shows the whole server below the home folder, or only that.
    pub fn show_system(&self, shown: bool) {
        {
            let mut inner = self.inner.borrow_mut();
            if inner.top.is_empty() || inner.home() == b"/" || shown == (inner.top.len() > 1) {
                return;
            }
            if shown {
                inner.add_top(b"/".to_vec());
            } else {
                for id in inner.top.split_off(1) {
                    inner.remove(id);
                }
                let Inner { chosen, nodes, .. } = &mut *inner;
                chosen.retain(|id| nodes.contains_key(id));
                if !inner.nodes.contains_key(&inner.selected) {
                    let home = inner.top[0];
                    inner.choose_only(home);
                }
            }
            inner.make_lines();
        }
        self.notify.reset();
    }

    pub fn clear(&self) {
        {
            let mut inner = self.inner.borrow_mut();
            // The numbers go on, so that nothing old is taken for something new.
            *inner = Inner {
                last_id: inner.last_id,
                last_asked: inner.last_asked,
                ..Default::default()
            };
        }
        self.notify.reset();
    }

    /// Opens or closes a folder. What was in it shows at once and is read again.
    pub fn toggle(&self, id: u32) -> Option<Wanted> {
        let wanted = {
            let mut inner = self.inner.borrow_mut();
            let node = inner.nodes.get_mut(&id).filter(|node| node.entry.folder)?;
            node.open = !node.open;
            if node.open {
                node.problem = None;
                inner.ask(id)
            } else {
                None
            }
        };
        self.update(id, &HashSet::new());
        // What cannot be seen any more must not be deleted together with what can.
        let mut inner = self.inner.borrow_mut();
        let Inner {
            chosen,
            lines,
            selected,
            ..
        } = &mut *inner;
        let mut hidden = chosen.clone();
        for line in lines.iter() {
            if let Line::File(id) = line {
                hidden.remove(id);
            }
        }
        chosen.retain(|id| id == selected || !hidden.contains(id));
        wanted
    }

    /// Every open folder in sight, to be read again.
    pub fn refresh(&self) -> Vec<Wanted> {
        let mut inner = self.inner.borrow_mut();
        let open: Vec<u32> = inner
            .lines
            .iter()
            .filter_map(|line| match line {
                Line::File(id) if inner.nodes[id].open => Some(*id),
                _ => None,
            })
            .collect();
        open.into_iter().filter_map(|id| inner.ask(id)).collect()
    }

    pub fn busy(&self) -> bool {
        self.inner
            .borrow()
            .nodes
            .values()
            .any(|node| node.asked != 0)
    }

    /// Takes over what the server has answered. Folders that are still there stay open.
    pub fn listed(&self, id: u32, asked: u64, result: Result<Vec<Entry>, Problem>) {
        let mut changed = HashSet::new();
        {
            let mut inner = self.inner.borrow_mut();
            let Some(node) = inner.nodes.get_mut(&id).filter(|node| node.asked == asked) else {
                return;
            };
            node.asked = 0;
            let entries = match result {
                Ok(entries) => entries,
                // A folder that could be read before keeps its content while there is no answer.
                Err(Problem::Gone(_)) if node.children.is_some() => return,
                Err(problem) => {
                    node.problem = Some(problem);
                    Vec::new()
                }
            };
            if !entries.is_empty() {
                node.problem = None;
            }
            let failed = node.problem.is_some();
            let depth = node.depth + 1;
            let old = node.children.take().unwrap_or_default();
            let mut known: HashMap<Vec<u8>, u32> = old
                .into_iter()
                .map(|child| (inner.nodes[&child].entry.name.clone(), child))
                .collect();
            let mut children = Vec::with_capacity(entries.len());
            for entry in entries {
                let same = known.get(&entry.name).copied();
                let same = same.filter(|child| inner.nodes[child].entry.folder == entry.folder);
                children.push(match same {
                    Some(child) => {
                        known.remove(&entry.name);
                        let node = inner.nodes.get_mut(&child).expect("a known child");
                        if node.entry != entry {
                            node.entry = entry;
                            changed.insert(child);
                        }
                        child
                    }
                    None => inner.add(id, depth, entry),
                });
            }
            for gone in known.into_values() {
                inner.remove(gone);
            }
            // The one that was chosen is gone: its folder is the closest that is left.
            if inner.selected != 0 && !inner.nodes.contains_key(&inner.selected) {
                inner.selected = id;
                inner.anchor = id;
                inner.chosen.insert(id);
                changed.insert(id);
            }
            let Inner { chosen, nodes, .. } = &mut *inner;
            chosen.retain(|id| nodes.contains_key(id));
            if let Some(node) = inner.nodes.get_mut(&id) {
                node.children = (!failed).then_some(children);
                if !failed {
                    node.problem = None;
                }
            }
        }
        self.update(id, &changed);
    }

    /// Makes the lines below a folder anew and tells the list only what is different, so that it
    /// neither jumps nor draws everything again.
    fn update(&self, id: u32, changed: &HashSet<u32>) {
        let (at, removed, added, touched) = {
            let mut inner = self.inner.borrow_mut();
            let Some(place) = inner.place(id) else { return };
            let depth = |line: &Line| match line {
                Line::File(id) => inner.nodes.get(id).map_or(i32::MAX, |node| node.depth),
                Line::Note(id) => inner.nodes.get(id).map_or(i32::MAX, |node| node.depth + 1),
            };
            let own = depth(&inner.lines[place]);
            let from = place + 1;
            let old = inner.lines[from..]
                .iter()
                .take_while(|line| depth(line) > own)
                .count();
            let mut new = Vec::new();
            inner.lines_below(id, &mut new);
            let before = &inner.lines[from..from + old];
            let head = before.iter().zip(&new).take_while(|(a, b)| a == b).count();
            let tail = before[head..]
                .iter()
                .rev()
                .zip(new[head..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            let (removed, added) = (old - head - tail, new.len() - head - tail);
            // A note keeps its line but may say something else.
            let touched: Vec<usize> = std::iter::once(place)
                .chain(new.iter().enumerate().filter_map(|(row, line)| match line {
                    Line::File(id) => changed.contains(id).then_some(from + row),
                    Line::Note(_) => Some(from + row),
                }))
                .collect();
            inner.lines.splice(from..from + old, new);
            (from + head, removed, added, touched)
        };
        if removed > 0 {
            self.notify.row_removed(at, removed);
        }
        if added > 0 {
            self.notify.row_added(at, added);
        }
        for row in touched {
            self.notify.row_changed(row);
        }
    }

    // The chosen file

    /// Chooses only this file and tells its row.
    pub fn select(&self, id: u32) -> i32 {
        self.change_choice(id, |inner, _| inner.choose_only(id))
    }

    /// Chooses everything from the one that was chosen first to this one.
    pub fn select_to(&self, id: u32) -> i32 {
        self.change_choice(id, |inner, place| {
            let from = inner.place(inner.anchor).unwrap_or(place);
            let lines = &inner.lines[from.min(place)..=from.max(place)];
            let ids = lines.iter().filter_map(|line| match line {
                Line::File(id) => Some(*id),
                Line::Note(_) => None,
            });
            inner.chosen = ids.collect();
            inner.selected = id;
        })
    }

    /// Adds this one to the chosen ones, or takes it out. One always stays.
    pub fn select_also(&self, id: u32) -> i32 {
        self.change_choice(id, |inner, _| {
            if !inner.chosen.remove(&id) {
                inner.chosen.insert(id);
            } else if inner.chosen.is_empty() {
                return inner.choose_only(id);
            }
            inner.anchor = id;
            inner.selected = if inner.chosen.contains(&id) {
                id
            } else {
                let still = |line: &Line| match line {
                    Line::File(id) => inner.chosen.contains(id).then_some(*id),
                    Line::Note(_) => None,
                };
                inner.lines.iter().find_map(still).unwrap_or(id)
            };
        })
    }

    /// Draws again only the rows for which the change makes a difference.
    fn change_choice(&self, id: u32, change: impl FnOnce(&mut Inner, usize)) -> i32 {
        let (place, rows) = {
            let mut inner = self.inner.borrow_mut();
            let Some(place) = inner.place(id) else {
                return -1;
            };
            let before = inner.chosen.clone();
            change(&mut inner, place);
            let differs = |line: &Line| match line {
                Line::File(id) => before.contains(id) != inner.chosen.contains(id),
                Line::Note(_) => false,
            };
            let rows = (inner.lines.iter().enumerate())
                .filter_map(|(row, line)| differs(line).then_some(row))
                .collect::<Vec<_>>();
            (place, rows)
        };
        for row in rows {
            self.notify.row_changed(row);
        }
        place as i32
    }

    /// What an action on this file is for: all chosen ones if it is one of them, or else it alone.
    /// What is in a chosen folder goes with the folder.
    pub fn targets(&self, id: u32) -> Vec<u32> {
        let inner = self.inner.borrow();
        if !inner.chosen.contains(&id) {
            return Vec::from_iter(inner.nodes.contains_key(&id).then_some(id));
        }
        let is_covered = |id: u32| {
            let above = std::iter::successors(Some(id), |id| Some(inner.nodes.get(id)?.parent));
            above.skip(1).any(|above| inner.chosen.contains(&above))
        };
        let ids = inner.lines.iter().filter_map(|line| match line {
            Line::File(id) if inner.chosen.contains(id) && !is_covered(*id) => Some(*id),
            _ => None,
        });
        ids.collect()
    }

    /// The folder these can be moved into when they are dropped on this file.
    pub fn new_place(&self, ids: &[u32], on: u32) -> Option<u32> {
        let folder = self.folder_of(on)?;
        let inner = self.inner.borrow();
        let to = inner.path(folder);
        let fits = |id: &u32| {
            let node = &inner.nodes[id];
            node.parent != folder
                && !(node.entry.folder && is_inside(&to, &inner.path(*id)))
                && inner.can_remove(*id)
        };
        (!ids.is_empty() && ids.iter().all(fits)).then_some(folder)
    }

    pub fn home(&self) -> Vec<u8> {
        self.inner.borrow().home()
    }

    /// The file with this path, if it is in sight.
    pub fn find(&self, path: &[u8]) -> Option<u32> {
        let inner = self.inner.borrow();
        let name = files::split(path).1;
        inner.lines.iter().find_map(|line| match line {
            Line::File(id) if inner.nodes[id].entry.name == name && inner.path(*id) == path => {
                Some(*id)
            }
            _ => None,
        })
    }

    pub fn selected(&self) -> Option<About> {
        let inner = self.inner.borrow();
        let id = inner.selected;
        let entry = inner.nodes.get(&id)?.entry.clone();
        Some(About {
            id,
            path: readable(&inner.path(id)),
            entry,
        })
    }

    /// Its row, or -1 when it is out of sight in a closed folder.
    pub fn selected_row(&self) -> i32 {
        let inner = self.inner.borrow();
        inner.place(inner.selected).map_or(-1, |row| row as i32)
    }

    /// Where a file is on the server, and what is known about it.
    pub fn file(&self, id: u32) -> Option<(Vec<u8>, Entry)> {
        let inner = self.inner.borrow();
        let entry = inner.nodes.get(&id)?.entry.clone();
        Some((inner.path(id), entry))
    }

    /// The folder itself, or the one a file is in.
    pub fn folder_of(&self, id: u32) -> Option<u32> {
        let inner = self.inner.borrow();
        let node = inner.nodes.get(&id)?;
        Some(if node.entry.folder { id } else { node.parent })
    }

    pub fn is_closed(&self, id: u32) -> bool {
        let inner = self.inner.borrow();
        let node = inner.nodes.get(&id);
        node.is_some_and(|node| node.entry.folder && !node.open)
    }

    /// Opens a folder without reading it, for those who are about to do so anyway.
    pub fn open(&self, id: u32) {
        let opened = match self.inner.borrow_mut().nodes.get_mut(&id) {
            Some(node) if node.entry.folder && !node.open => {
                node.open = true;
                true
            }
            _ => false,
        };
        if opened {
            self.update(id, &HashSet::new());
        }
    }

    /// The file a key leads to, and whether its folder has to be opened or closed instead.
    pub fn target(&self, key: FileMove, page: usize) -> Option<(u32, bool)> {
        let inner = self.inner.borrow();
        let is_file = |line: &Line| match line {
            Line::File(id) => Some(*id),
            Line::Note(_) => None,
        };
        let first = inner.lines.iter().find_map(is_file)?;
        // A closed folder above can hide the chosen file; then the folder stands for it.
        let mut id = inner.selected;
        let place = loop {
            match inner.place(id) {
                Some(place) => break place,
                None => match inner.nodes.get(&id) {
                    Some(node) => id = node.parent,
                    None => return Some((first, false)),
                },
            }
        };
        let node = &inner.nodes[&id];
        let after = |from: usize| inner.lines.iter().skip(from).find_map(is_file);
        let before = |to: usize| inner.lines[..to].iter().rev().find_map(is_file);
        let next = match key {
            FileMove::Down => after(place + 1),
            FileMove::Up => before(place),
            FileMove::PageDown => after(place + page).or_else(|| before(inner.lines.len())),
            FileMove::PageUp => before((place + 1).saturating_sub(page)).or(Some(first)),
            FileMove::First => Some(first),
            FileMove::Last => before(inner.lines.len()),
            FileMove::Into if node.entry.folder && !node.open => return Some((id, true)),
            FileMove::Into => after(place + 1).filter(|next| inner.nodes[next].parent == id),
            FileMove::Out if node.open => return Some((id, true)),
            FileMove::Out => Some(node.parent).filter(|parent| *parent != 0),
        };
        Some((next.unwrap_or(id), false))
    }

    /// The next file in sight whose name starts like this. A longer text may stay where it is.
    pub fn search(&self, text: &str) -> Option<u32> {
        let inner = self.inner.borrow();
        let text = text.to_lowercase();
        let start = inner.place(inner.selected).unwrap_or(0);
        let skip = start + usize::from(text.chars().count() == 1);
        let count = inner.lines.len();
        (0..count).find_map(|step| match inner.lines[(skip + step) % count] {
            Line::File(id) => {
                let name = String::from_utf8_lossy(&inner.nodes[&id].entry.name);
                name.to_lowercase().starts_with(&text).then_some(id)
            }
            Line::Note(_) => None,
        })
    }
}

impl Model for Tree {
    type Data = FileRow;

    fn row_count(&self) -> usize {
        self.inner.borrow().lines.len()
    }

    fn row_data(&self, row: usize) -> Option<FileRow> {
        let inner = self.inner.borrow();
        inner.lines.get(row).map(|line| inner.row(*line))
    }

    fn model_tracker(&self) -> &dyn ModelTracker {
        &self.notify
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, folder: bool) -> Entry {
        Entry {
            name: name.into(),
            folder,
            link: false,
            special: false,
            size: 1,
            modified: None,
        }
    }

    fn names(tree: &Tree) -> Vec<String> {
        let rows = (0..tree.row_count()).filter_map(|row| tree.row_data(row));
        rows.map(|row| {
            format!(
                "{}{}{:?}",
                " ".repeat(row.depth as usize),
                row.name,
                row.kind
            )
        })
        .collect()
    }

    /// Answers every question with the same content.
    fn answer(tree: &Tree, wanted: Vec<Wanted>, entries: &[Entry]) {
        for Wanted { id, asked, .. } in wanted {
            tree.listed(id, asked, Ok(entries.to_vec()));
        }
    }

    #[test]
    fn refresh_keeps_what_is_open_and_chosen() {
        let tree = Tree::default();
        tree.start(b"/home/me".to_vec());
        tree.show_system(true);
        assert_eq!(names(&tree), ["/home/meFolder", " Loading", "/Folder"]);
        answer(
            &tree,
            tree.refresh(),
            &[entry("a", true), entry("f", false)],
        );
        let a = tree.row_data(1).unwrap().id as u32;
        let wanted = tree.toggle(a).unwrap();
        assert_eq!(wanted.path, b"/home/me/a");
        tree.listed(a, wanted.asked, Ok(vec![entry("inner", false)]));
        let inner = tree.row_data(2).unwrap().id as u32;
        assert_eq!(tree.select(inner), 2);

        // Something new above and nothing else: the folder stays open, the choice stays.
        let mut wanted = tree.refresh();
        assert_eq!(wanted.len(), 2);
        let home = wanted.remove(0);
        let now = vec![entry("0", true), entry("a", true)];
        tree.listed(home.id, home.asked, Ok(now));
        assert_eq!(
            names(&tree),
            [
                "/home/meFolder",
                " 0Folder",
                " aFolder",
                "  innerFile",
                "/Folder"
            ]
        );
        assert_eq!(tree.selected().unwrap().path, "/home/me/a/inner");

        // The chosen file is gone, and so is its folder's content.
        answer(&tree, wanted, &[]);
        assert_eq!(tree.selected().unwrap().path, "/home/me/a");
        assert_eq!(names(&tree)[3], "  Empty");
        assert!(!tree.busy());
    }

    #[test]
    fn outdated_answers_and_problems() {
        let tree = Tree::default();
        tree.start(b"/".to_vec());
        let old = tree.refresh().remove(0);
        let new = tree.refresh().remove(0);
        tree.listed(old.id, old.asked, Ok(vec![entry("old", false)]));
        assert_eq!(names(&tree), ["/Folder", " Loading"]);
        tree.listed(new.id, new.asked, Err(Problem::Denied));
        assert_eq!(names(&tree), ["/Folder", " Denied"]);
        answer(&tree, tree.refresh(), &[entry("x", false)]);
        assert_eq!(names(&tree), ["/Folder", " xFile"]);
        // Without an answer the last known content stays.
        let lost = tree.refresh().remove(0);
        tree.listed(lost.id, lost.asked, Err(Problem::Gone(String::new())));
        assert_eq!(names(&tree), ["/Folder", " xFile"]);
        answer(&tree, tree.refresh(), &[]);
        assert_eq!(names(&tree), ["/Folder", " Empty"]);
    }

    #[test]
    fn keys() {
        let tree = Tree::default();
        tree.start(b"/".to_vec());
        let top = tree.selected().unwrap().id;
        let many: Vec<_> = (0..50).map(|n| entry(&format!("f{n:02}"), false)).collect();
        answer(&tree, tree.refresh(), &many);
        let go = |key| {
            let (id, toggles) = tree.target(key, 10).unwrap();
            tree.select(id);
            (readable(&tree.selected().unwrap().entry.name), toggles)
        };
        assert_eq!(go(FileMove::Into), ("f00".into(), false));
        assert_eq!(go(FileMove::PageDown), ("f10".into(), false));
        assert_eq!(go(FileMove::PageUp), ("f00".into(), false));
        assert_eq!(go(FileMove::Up), ("/".into(), false));
        assert_eq!(go(FileMove::Up), ("/".into(), false));
        assert_eq!(go(FileMove::Last), ("f49".into(), false));
        assert_eq!(go(FileMove::PageDown), ("f49".into(), false));
        assert_eq!(go(FileMove::Out), ("/".into(), false));
        assert_eq!(go(FileMove::Out), ("/".into(), true));
        let found = tree.search("F2").unwrap();
        tree.select(found);
        assert_eq!(readable(&tree.selected().unwrap().entry.name), "f20");
        assert_eq!(tree.search("f20"), Some(found));
        assert_eq!(tree.search("nothing"), None);
        tree.toggle(top);
        assert_eq!(tree.target(FileMove::Down, 1), Some((top, false)));
    }

    #[test]
    fn several() {
        let tree = Tree::default();
        tree.start(b"/".to_vec());
        let many = [entry("a", true), entry("b", true), entry("c", false)];
        answer(&tree, tree.refresh(), &many);
        let id = |row| tree.row_data(row).unwrap().id as u32;
        let (a, b, c) = (id(1), id(2), id(3));
        let wanted = tree.toggle(a).unwrap();
        tree.listed(a, wanted.asked, Ok(vec![entry("x", false)]));
        let x = id(2);
        tree.select(x);
        tree.select_also(c);
        assert_eq!(tree.targets(c), [x, c]);
        assert_eq!(tree.targets(b), [b]);
        assert_eq!(tree.new_place(&[x, c], b), Some(b));
        assert_eq!(tree.new_place(&[x, c], a), None, "x is there already");
        assert_eq!(tree.new_place(&[a], x), None, "a would go into itself");
        assert_eq!(tree.new_place(&[c], x), Some(a), "beside x");
        // A folder covers what is in it.
        tree.select_also(a);
        assert_eq!(tree.targets(a), [a, c]);
        tree.select_also(a);
        assert_eq!(tree.targets(x), [x, c]);
        tree.select(a);
        tree.select_to(c);
        assert_eq!(tree.targets(a), [a, b, c]);
        assert!(tree.row_data(2).unwrap().chosen);
        // One that is gone is not chosen any more.
        let wanted = tree.refresh().remove(0);
        tree.listed(
            wanted.id,
            wanted.asked,
            Ok(vec![entry("a", true), entry("c", false)]),
        );
        assert_eq!(tree.targets(a), [a, c]);
        assert_eq!(tree.find(b"/a/x"), Some(x));
        tree.select_also(a);
        tree.select_also(c);
        assert_eq!(tree.targets(c), [c], "one always stays");
    }

    #[test]
    fn the_system_is_hidden() {
        let tree = Tree::default();
        tree.show_system(true);
        assert!(tree.is_empty(), "there is no server yet");
        tree.start(b"/home/me".to_vec());
        answer(&tree, tree.refresh(), &[entry("a", false)]);
        assert_eq!(names(&tree), ["/home/meFolder", " aFile"]);
        tree.show_system(true);
        assert_eq!(names(&tree), ["/home/meFolder", " aFile", "/Folder"]);
        let whole = tree.row_data(2).unwrap().id as u32;
        let wanted = tree.toggle(whole).unwrap();
        answer(&tree, vec![wanted], &[entry("etc", true)]);
        tree.select(tree.find(b"/etc").unwrap());
        tree.show_system(false);
        assert_eq!(names(&tree), ["/home/meFolder", " aFile"]);
        assert_eq!(tree.selected().unwrap().path, "/home/me");
    }

    #[test]
    fn sizes() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(9_999), "9999 B");
        assert_eq!(size(10_240), "10 KB");
        assert_eq!(size(5 << 20), "5120 KB");
        assert_eq!(size(u64::MAX), "16777216 TB");
    }
}
