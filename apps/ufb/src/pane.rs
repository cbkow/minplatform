//! A pane: one place, its listing, its history (canon rows 447, 449, 451, 463). The LIST is min-ui's table with
//! folders that open in place; the GRID its tiles. The pane owns the model and hands the views what each row shows.
//!
//! The file system is never asked on this thread: a navigation starts a worker (`lister`) and takes its chunks as
//! they come; whatever arrives for a reading the pane no longer waits for is dropped (its request number is unknown).
//! No watcher and no polling (a ruling): the listing is read again on navigation, on Refresh, and when the window
//! becomes active - then only if the folder's own modification time changed.
use crate::format::{self, Civil};
use crate::history::{History, Look};
use crate::icons::{bucket, Icons};
use crate::lister::{self, Msg, Port};
use crate::model::{Kids, Model, SortBy, TOP};
use crate::thumbs::{self, Thumbs};
use kurbo::{Affine, Rect};
use min_theme::tokens as t;
use min_ui::{fonts::draw_layout, grid::Grid, paint, selection::Selection, table::{self, Column, RowInfo, Table, TableSource}, Event, Family, Fonts, GridSource, KeyEvent, Mods, ViewEvent};
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;
use vello::Scene;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode { List, Grid }
#[derive(Clone, Debug, PartialEq)]
pub enum Load { Loading, Ready, Failed(String) }

/// A folder looked into is shown open when it comes to this many rows at most (row 601).
const TIDY: usize = 8;
/// A root of more folders than this is not looked into; so many are read at a time.
const PEEKED: usize = 64; const PEEKS_AT_ONCE: usize = 4;

pub struct Pane {
    /// the folder this pane does not leave upward (a job's chosen item, row 486): Up stops there; none in the browser
    pub root: Option<PathBuf>,
    /// the folder this pane was given without the user going there, or the one noted last (row 668): a second pane's folder
    /// is remembered when it is another than this
    pub given: Option<PathBuf>,
    /// the columns shown (their numbers), what was set for them, and which kind of panel that was set for (the window's)
    pub cols: Vec<usize>, pub col_layout: ColLayout, pub col_kind: Option<usize>,
    pub history: History, pub model: Model, pub table: Table, pub grid: Grid, pub mode: Mode, pub load: Load,
    /// the room left on the folder's volume; the folder's own modification time at the last reading
    pub free: Option<u64>, mtime: Option<i64>,
    /// the folders opened in place, each with its own modification time as it was read (a file taken out of one of them changes that, not the folder in view's)
    inner: Vec<(PathBuf, Option<i64>)>,
    /// the readings waited for: request -> the entry they are for ([`TOP`]: the folder itself), each with its way to call it off
    reqs: HashMap<u64, (u32, Arc<AtomicBool>)>, probe: Option<u64>,
    /// what to put back when the reading is over: the choice and the scroll (back / forward / up / refresh), the folders to open in place again (refresh)
    restore: Option<Look>, reopen: Vec<Vec<String>>,
    /// (how many are chosen, the bytes of the chosen files)
    chosen: (usize, u64),
    /// the folder whose remembered view was looked up last (row 526), and the view as it was then - a view that is
    /// another now was changed by the user here, and is kept for the folder
    viewed: Option<PathBuf>, view_was: String,
    /// what was searched for below this folder, while the pane shows what was found (none: the folder itself is shown)
    found: Option<String>,
    /// the search field's text for this pane (it filters the folder in view; a navigation clears it)
    pub search: String,
    /// set when the folder itself has just been read to its end (the window tells the thumbnails' cache)
    pub listed: bool,
    /// a context menu was asked for: on a row (already chosen) or on the empty part, at this point (the window shows it)
    pub menu_at: Option<(Option<usize>, (f64, f64))>,
    /// a press on a chosen entry was moved: the window starts the system's drag of what is chosen
    pub drag_out: bool,
    /// what a hand said of this pane's sequences (row 475): those to be shown as separate files (by their entry's place and name),
    /// and files to be one sequence whatever the rules say; said again when their folder is read again
    split: Vec<PathBuf>, forced: Vec<Vec<PathBuf>>,
    /// a double click on a file (the row): the lightbox, or the default application (the window decides); "Open" on a file: the default application
    pub preview: Option<usize>, pub open_default: Option<PathBuf>,
    /// the folders of this pane's ROOT are opened in place where that stays tidy (a 3D item's renders, row 601): each is
    /// read, and shown open when it comes to [`TIDY`] rows at most. Those being read for it, those waiting their turn,
    /// and the ones a hand closed (by name: they stay closed until the pane is given to another folder)
    tidy: bool, peeked: std::collections::HashSet<u32>, peek_next: std::collections::VecDeque<u32>, shut: std::collections::HashSet<String>,
    pub rect: Rect, scale: f64,
}

/// The table's rows as the model has them.
struct Rows<'a> { model: &'a Model, icons: &'a Icons, px: u32, today: Civil,
    /// the pictures of single files: the numbers they are looked up by, for the rows in view from `first` on
    thumbs: &'a Thumbs, keys: &'a [Option<u64>], first: usize, /// the folder in view (an entry that was cut is shown dimmed)
    root: &'a Path, /// the columns shown, by their number (0 the name, 1 the date, 2 the size, 3 the kind)
    cols: &'a [usize] }
impl Rows<'_> {
    /// A row's own picture (a thumbnail, the icon of that very file) when it has come; else its type's icon.
    fn picture(&self, i: usize) -> Option<&peniko::ImageBrush> {
        // (a web link's file keeps its link glyph: the picture the system has for that very file - the browser's icon
        // on Windows, a page's preview on macOS - is not taken; seen on Windows 2026-11-19)
        if let Some(ext) = self.model.row(i).map(|id| self.model.ext(id)).filter(|e| *e == "url" || *e == "webloc") { return self.icons.peek(ext, self.px) }
        i.checked_sub(self.first).and_then(|k| self.keys.get(k)).copied().flatten().and_then(|k| self.thumbs.peek(k)).or_else(|| self.icons.peek(self.model.ext(self.model.row(i)?), self.px))
    }
}
impl TableSource for Rows<'_> {
    fn len(&self) -> usize { self.model.len() }
    fn row(&self, i: usize) -> RowInfo {
        match self.model.row(i) { Some(id) => { let n = self.model.node(id); RowInfo { indent: n.depth, expandable: n.dir, expanded: self.model.is_expanded(id), dim: n.hidden || is_cut(self.model, self.root, id), plain: false } }
            None => RowInfo { indent: self.model.note(i).map(|n| n.0).unwrap_or(0), expandable: false, expanded: false, dim: true, plain: true } }
    }
    fn text(&self, i: usize, col: usize) -> Cow<'_, str> {
        let Some(id) = self.model.row(i) else { return if col == 0 { Cow::Owned(self.model.note(i).map(|n| n.1).unwrap_or_default()) } else { Cow::Borrowed("") } };
        let n = self.model.node(id);
        match self.cols.get(col).copied().unwrap_or(0) { 0 => Cow::Borrowed(&*n.name), 1 => Cow::Owned(format::date_text(n.mtime, self.today)), 2 => if n.dir || n.package { Cow::Borrowed("--") } else { Cow::Owned(format::size_text(n.size, format::DECIMAL)) }, _ => Cow::Borrowed(self.model.kind(id)) }
    }
    fn icon(&self, i: usize) -> Option<&peniko::ImageBrush> { self.picture(i) }
}
impl GridSource for Rows<'_> {
    fn len(&self) -> usize { self.model.len() }
    fn name(&self, i: usize) -> Cow<'_, str> { match self.model.row(i) { Some(id) => Cow::Borrowed(&*self.model.node(id).name), None => Cow::Borrowed("") } }
    fn image(&self, i: usize) -> Option<&peniko::ImageBrush> { self.picture(i) }
    fn dim(&self, i: usize) -> bool { self.model.row(i).is_some_and(|id| self.model.node(id).hidden || is_cut(self.model, self.root, id)) }
}
/// The rows' names alone: what the keys need (type-ahead, the triangle), with no icons in hand.
struct Names<'a>(&'a Model);
impl TableSource for Names<'_> {
    fn len(&self) -> usize { self.0.len() }
    fn row(&self, i: usize) -> RowInfo { match self.0.row(i) { Some(id) => { let n = self.0.node(id); RowInfo { indent: n.depth, expandable: n.dir, expanded: self.0.is_expanded(id), dim: n.hidden, plain: false } } None => RowInfo { indent: self.0.note(i).map(|n| n.0).unwrap_or(0), plain: true, ..Default::default() } } }
    fn text(&self, i: usize, col: usize) -> Cow<'_, str> { match (self.0.row(i), col) { (Some(id), 0) => Cow::Borrowed(&*self.0.node(id).name), _ => Cow::Borrowed("") } }
}
impl GridSource for Names<'_> { fn len(&self) -> usize { self.0.len() } fn name(&self, i: usize) -> Cow<'_, str> { match self.0.row(i) { Some(id) => Cow::Borrowed(&*self.0.node(id).name), None => Cow::Borrowed("") } } }

/// Which of a list's columns are shown and how wide each is (row 488): by column number - 0 the name (always shown,
/// its width is what the others leave), 1 the date, 2 the size, 3 the kind. Hidden columns keep their width.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColLayout { pub show: [bool; 4], pub width: [f64; 4] }
impl ColLayout {
    pub fn all() -> ColLayout { let c = columns(); ColLayout { show: [true; 4], width: [c[0].width, c[1].width, c[2].width, c[3].width] } }
    /// As a setting: `1,0,0|150,86,150` (the date, the size, the kind: shown; their widths).
    pub fn to_text(&self) -> String { format!("{}|{}", (1..4).map(|i| if self.show[i] { "1" } else { "0" }).collect::<Vec<_>>().join(","), (1..4).map(|i| format!("{:.0}", self.width[i])).collect::<Vec<_>>().join(",")) }
    pub fn parse(text: &str) -> Option<ColLayout> {
        let (a, b) = text.split_once('|')?; let (flags, widths): (Vec<&str>, Vec<f64>) = (a.split(',').collect(), b.split(',').filter_map(|w| w.trim().parse().ok()).collect());
        if flags.len() != 3 || widths.len() != 3 { return None } let base = columns(); let mut l = ColLayout::all();
        for i in 1..4 { l.show[i] = flags[i - 1].trim() == "1"; l.width[i] = widths[i - 1].clamp(base[i].min, 800.0); }
        Some(l)
    }
}
pub const COLUMN_NAMES: [&str; 4] = ["Name", "Date Modified", "Size", "Kind"];
pub fn columns() -> Vec<Column> { vec![Column::new("Name", 0.0, 160.0), Column::new("Date Modified", 150.0, 70.0), Column::new("Size", 86.0, 54.0).right(), Column::new("Kind", 150.0, 60.0)] }

/// The files that were CUT (and wait for a paste): shown dimmed in every window, as the system's own browser shows
/// them (row 478). The application's, set by the shell with the clipboard.
static CUT: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static CUT_ANY: AtomicBool = AtomicBool::new(false);
/// This entry was cut and waits for a paste (a sequence: its first file was).
fn is_cut(model: &Model, root: &Path, id: u32) -> bool { CUT_ANY.load(std::sync::atomic::Ordering::Relaxed) && { let cut = CUT.lock().unwrap(); let first = model.files_of(id).first().copied().unwrap_or(id); cut.contains(&model.path_of(first, root)) } }
pub fn set_cut(paths: &[PathBuf]) { *CUT.lock().unwrap() = paths.to_vec(); CUT_ANY.store(!paths.is_empty(), std::sync::atomic::Ordering::Relaxed); }

impl Pane {
    pub fn new(path: PathBuf, port: &Port) -> Pane {
        let mut p = Pane { viewed: None, view_was: String::new(), found: None, root: None, given: None, cols: vec![0, 1, 2, 3], col_layout: ColLayout::all(), col_kind: None, history: History::new(path), model: Model::new(), table: Table::new(columns()), grid: Grid::new(96.0), mode: Mode::List, load: Load::Loading, free: None, mtime: None, inner: vec![], reqs: HashMap::new(), probe: None, restore: None, reopen: vec![], chosen: (0, 0), search: String::new(), listed: false, menu_at: None, drag_out: false, split: vec![], forced: vec![], preview: None, open_default: None, tidy: false, peeked: Default::default(), peek_next: Default::default(), shut: Default::default(), rect: Rect::ZERO, scale: 1.0 };
        p.read(port, None, vec![]); p
    }
    pub fn path(&self) -> &Path { self.history.current() }
    /// The pane shows this folder itself, not what a search below it found.
    pub fn shows(&self, dir: &Path) -> bool { self.found.is_none() && crate::places::same_folder(self.path(), dir) }
    /// The folder's name, as a title.
    pub fn title(&self) -> String { if let Some(f) = &self.found { return format!("\u{201c}{f}\u{201d} in {} and below", self.folder_name()) } self.folder_name() }
    fn folder_name(&self) -> String { self.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| self.path().to_string_lossy().into_owned()) }
    pub fn sel(&self) -> &Selection { if self.mode == Mode::List { &self.table.sel } else { &self.grid.sel } }
    fn sel_mut(&mut self) -> &mut Selection { if self.mode == Mode::List { &mut self.table.sel } else { &mut self.grid.sel } }
    fn scroll(&self) -> f64 { if self.mode == Mode::List { self.table.bar.offset } else { self.grid.bar.offset } }
    pub fn loading(&self) -> bool { !self.reqs.is_empty() }

    /// How the pane looks now, to come back to: the chosen entries of the folder itself, the scroll.
    fn look(&self) -> Look {
        let selected = self.sel().iter().filter_map(|i| self.model.row(i)).filter(|id| self.model.node(*id).depth == 0).map(|id| self.model.node(id).name.to_string()).collect();
        Look { selected, scroll: self.scroll() }
    }
    /// Read the current folder anew. `restore`: what to choose and where to scroll once it is read.
    fn read(&mut self, port: &Port, restore: Option<Look>, reopen: Vec<Vec<String>>) {
        for (_, (_, cancel)) in self.reqs.drain() { cancel.store(true, Ordering::Relaxed); }
        self.recall_view(); self.peeked.clear(); self.peek_next.clear();
        self.model.clear(); self.model.tree = self.mode == Mode::List; self.model.rebuild();
        self.table.sel.reset(); self.grid.sel.reset(); self.table.sel.resize(0); self.grid.sel.resize(0); self.table.bar.offset = 0.0; self.grid.bar.offset = 0.0;
        self.free = None; self.inner.clear(); self.load = Load::Loading; self.restore = restore; self.reopen = reopen; self.chosen = (0, 0); self.probe = None; self.search.clear(); self.found = None;
        let (req, cancel) = (lister::next_req(), Arc::new(AtomicBool::new(false)));
        self.reqs.insert(req, (TOP, cancel.clone())); lister::list(port, req, self.path().to_path_buf(), cancel);
    }
    /// The view as text: list or grid, the tiles' size, what it is sorted by and which way, sequences as one entry.
    fn view_now(&self) -> String { format!("{}|{}|{}|{}|{}", if self.mode == Mode::Grid { "grid" } else { "list" }, self.grid.tile.round(), self.model.sort.column(), self.model.ascending as u8, self.model.sequences as u8) }
    /// Coming to another folder (row 526): one that was given a view of its own is shown that way again; any other is
    /// shown as the pane is now (as Finder's windows do).
    fn recall_view(&mut self) {
        if self.viewed.as_deref() == Some(self.path()) { return } self.viewed = Some(self.path().to_path_buf());
        // (a pane made by a test asks no database: the tests' panes must not open this build's own)
        let kept = if cfg!(test) { None } else { crate::db::with(|d| d.folder_view(self.path())).flatten() };
        if let Some(v) = kept { let p: Vec<&str> = v.split('|').collect(); if p.len() == 5 {
            self.mode = if p[0] == "grid" { Mode::Grid } else { Mode::List }; if let Ok(t) = p[1].parse::<f64>() { self.grid.tile = t.clamp(min_ui::grid::TILE_MIN, min_ui::grid::TILE_MAX); }
            let by = SortBy::of_column(p[2].parse().unwrap_or(0)); let asc = p[3] != "0"; self.table.sort = (self.cols.iter().position(|c| *c == by.column()).unwrap_or(usize::MAX), asc); self.model.sort = by; self.model.ascending = asc; self.model.sequences = p[4] != "0"; } }
        self.view_was = self.view_now();
    }
    /// The folder in view was given a view of its own.
    pub fn has_own_view(&self) -> bool { !cfg!(test) && crate::db::with(|d| d.folder_view(self.path())).flatten().is_some() }
    /// The view is taken as it stands, without being kept for the folder (the settings were applied, not this folder changed).
    pub fn view_synced(&mut self) { self.view_was = self.view_now(); }
    /// The view was changed in this folder: it is kept for it. (Not while a search's finds are shown.)
    pub fn keep_view(&mut self) {
        let now = self.view_now(); if now == self.view_was { return } self.view_was = now.clone();
        if self.found.is_some() || self.viewed.is_none() { return } let dir = self.path().to_path_buf(); let _ = crate::db::with(|d| d.set_folder_view(&dir, &now));
    }
    /// Search below the folder in view (rows 508 points 13-15, 514): the pane shows what is found, as it is found -
    /// a flat listing of this folder whose entries are named by their paths from it, so everything a listing can do
    /// (sort, choose, open, preview, copy, drag, the menu) is done to them as to any entry. Going anywhere, or
    /// changing the search's words, leaves it.
    pub fn search_below(&mut self, port: &Port, text: &str) {
        let text = text.trim(); if text.is_empty() { return }
        self.read_found(port, text, None);
    }
    fn read_found(&mut self, port: &Port, text: &str, restore: Option<Look>) {
        for (_, (_, cancel)) in self.reqs.drain() { cancel.store(true, Ordering::Relaxed); }
        self.model.clear(); self.model.tree = self.mode == Mode::List; self.model.set_filter(""); self.model.rebuild();
        self.table.sel.reset(); self.grid.sel.reset(); self.table.sel.resize(0); self.grid.sel.resize(0); self.table.bar.offset = 0.0; self.grid.bar.offset = 0.0;
        self.free = None; self.inner.clear(); self.load = Load::Loading; self.restore = restore; self.reopen = vec![]; self.chosen = (0, 0); self.probe = None;
        self.search = text.to_string(); self.found = Some(text.to_string());
        let (req, cancel) = (lister::next_req(), Arc::new(AtomicBool::new(false)));
        self.reqs.insert(req, (TOP, cancel.clone())); lister::find(port, req, self.path().to_path_buf(), text.to_string(), self.model.show_hidden, cancel);
    }
    /// Back to the folder itself (the search's words were changed or taken away).
    pub fn leave_found(&mut self, port: &Port) { if self.found.is_some() { self.found = None; self.read(port, None, vec![]); } }
    /// What was searched for, while the pane shows what was found.
    pub fn found(&self) -> Option<&str> { self.found.as_deref() }
    /// There is a folder above that this pane may go to: not above its root, when it has one.
    pub fn can_up(&self) -> bool { self.history.parent().is_some() && self.root.as_ref().is_none_or(|r| self.path() != r && self.path().starts_with(r)) }
    /// The pane is given to a folder it does not leave upward, and starts at `at` inside it with a history of its own:
    /// Back cannot lead out of it (row 486).
    /// `tidy`: its folders are opened in place where each comes to a few rows (row 601).
    pub fn rooted(&mut self, port: &Port, root: PathBuf, at: PathBuf, tidy: bool) { self.tidy = tidy; self.shut.clear(); self.root = Some(root); self.history = History::new(at); self.read(port, None, vec![]); }
    pub fn go(&mut self, port: &Port, path: PathBuf) { let look = self.look(); if self.history.go(path, look) { self.read(port, None, vec![]); } }
    /// To a folder, with one of its entries chosen and in view once it is read (a link to a file, row 503).
    pub fn go_select(&mut self, port: &Port, dir: PathBuf, name: String) {
        let look = self.look(); let want = Look { selected: vec![name], scroll: 0.0 };
        if self.history.go(dir, look) { self.read(port, Some(want), vec![]); } else if matches!(self.load, Load::Loading) { self.restore = Some(want); } else { self.choose(&want.selected); if let Some(c) = self.sel().cursor { self.reveal_later(c); } }
    }
    pub fn back(&mut self, port: &Port) { let look = self.look(); if let Some(stop) = self.history.back(look) { self.read(port, Some(stop.look), vec![]); } }
    pub fn forward(&mut self, port: &Port) { let look = self.look(); if let Some(stop) = self.history.forward(look) { self.read(port, Some(stop.look), vec![]); } }
    /// To the enclosing folder; the folder left is the one chosen there.
    pub fn up(&mut self, port: &Port) { if !self.can_up() { return } let look = self.look(); if let Some(stop) = self.history.up(look) { self.read(port, Some(stop.look), vec![]); } }
    /// Read again what is shown: the choice, the scroll and the folders opened in place are kept as far as they still exist.
    pub fn refresh(&mut self, port: &Port) { if let Some(text) = self.found.clone() { let look = self.look(); self.read_found(port, &text, Some(look)); return } let (look, open, search) = (self.look(), self.model.expanded(), self.search.clone()); self.read(port, Some(look), open); self.model.set_filter(&search); self.search = search; }
    /// Read again and, once read, choose the entries with these names (what an operation made).
    pub fn refresh_choosing(&mut self, port: &Port, names: Vec<String>) {
        if let Some(text) = self.found.clone() { let look = self.look(); self.read_found(port, &text, Some(look)); return }
        let (mut look, open, search) = (self.look(), self.model.expanded(), self.search.clone()); if !names.is_empty() { look.selected = names; }
        self.read(port, Some(look), open); self.model.set_filter(&search); self.search = search;
    }
    /// How many entries are chosen.
    pub fn chosen_count(&self) -> usize { self.chosen.0 }
    /// The entry at `path`, when it is in this pane's listing (the folder's own, or one opened in place).
    fn id_at(&self, path: &Path) -> Option<u32> { let rel: Vec<String> = path.strip_prefix(self.path()).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect(); self.model.id_of(&rel) }
    /// Where the name of the entry at `path` is written now: the place of the field that renames it.
    pub fn name_rect(&self, path: &Path) -> Option<Rect> {
        let id = self.id_at(path)?; let row = self.model.row_of(id)?;
        Some(if self.mode == Mode::List { let n = self.model.node(id); self.table.name_rect(row, &RowInfo { indent: n.depth, expandable: n.dir, expanded: false, dim: false, plain: false }) } else { self.grid.label_rect(row) })
    }
    /// Another entry beside the one at `path` already has `name` (letters' case apart).
    pub fn name_taken(&self, path: &Path, name: &str) -> bool {
        let Some(id) = self.id_at(path) else { return false };
        self.model.find_ci(self.model.node(id).parent, name).is_some_and(|other| other != id)
    }
    /// The window became active: ask (off this thread) whether the folder changed since it was read.
    pub fn activated(&mut self, port: &Port) { if self.load == Load::Loading || self.probe.is_some() || self.found.is_some() { return } let req = lister::next_req(); self.probe = Some(req); lister::probe(port, req, self.path().to_path_buf(), self.inner.clone()); }

    /// Change the model (its entries, its options) and keep what is chosen, by entry, across the new rows.
    fn keep(&mut self, change: impl FnOnce(&mut Model)) {
        let (ids, cursor, anchor): (Vec<u32>, Option<u32>, Option<u32>) = { let s = self.sel(); (s.iter().filter_map(|i| self.model.row(i)).collect(), s.cursor.and_then(|c| self.model.row(c)), s.anchor.and_then(|a| self.model.row(a))) };
        change(&mut self.model); self.model.rebuild();
        let n = self.model.len(); let rows: Vec<usize> = ids.iter().filter_map(|id| self.model.row_of(*id)).collect();
        let (cursor, anchor) = (cursor.and_then(|c| self.model.row_of(c)), anchor.and_then(|a| self.model.row_of(a)));
        self.table.sel.resize(n); self.grid.sel.resize(n);
        let s = self.sel_mut(); s.set(rows); s.cursor = cursor; s.anchor = anchor;
        self.count();
    }
    fn count(&mut self) { let (mut n, mut bytes) = (0, 0u64); for i in self.sel().iter() { n += 1; if let Some(id) = self.model.row(i) { let e = self.model.node(id); if !e.dir { bytes += e.size; } } } self.chosen = (n, bytes); }
    /// Choose the entries of the folder with these names (what a stop of the history kept); the first is brought into view.
    fn choose(&mut self, names: &[String]) {
        let rows: Vec<usize> = self.model.find_tops(names).into_iter().filter_map(|id| self.model.row_of(id)).collect();
        let first = rows.iter().copied().min(); let s = self.sel_mut(); s.set(rows); s.cursor = first; s.anchor = first; self.count();
    }
    /// The root's folders are looked into (row 601): in the list, at the root itself, as many as [`PEEKED`] - a root of
    /// more folders is left as it is. A few are read at a time; each is shown open when it is read, if it is tidy.
    fn peek_folders(&mut self, port: &Port) {
        if !self.tidy || self.mode != Mode::List || self.found.is_some() || self.root.as_deref() != Some(self.path()) { return }
        let dirs: Vec<u32> = (0..self.model.len()).filter_map(|i| self.model.row(i)).filter(|id| { let n = self.model.node(*id); n.depth == 0 && n.dir && !n.package && !self.shut.contains(&*n.name) }).collect();
        if dirs.len() > PEEKED { return }
        self.peek_next = dirs.into(); self.peek_more(port);
    }
    fn peek_more(&mut self, port: &Port) {
        while self.peeked.len() < PEEKS_AT_ONCE { let Some(id) = self.peek_next.pop_front() else { break }; if self.model.peek(id) { self.peeked.insert(id); self.read_inside(port, id); } }
    }
    /// Start reading a folder opened in place.
    fn read_inside(&mut self, port: &Port, id: u32) { let (req, cancel) = (lister::next_req(), Arc::new(AtomicBool::new(false))); self.reqs.insert(req, (id, cancel.clone())); lister::list(port, req, self.model.path_of(id, self.path()), cancel); }
    /// After a refresh: open again, as their parents are read, the folders that were open.
    fn reopen(&mut self, port: &Port) {
        let wanted = std::mem::take(&mut self.reopen); let mut later = vec![];
        for path in wanted {
            // walk the names down through what is read so far
            let mut at = TOP; let mut found = true;
            for name in &path { match self.model.find_in(at, name) { Some(id) => at = id, None => { found = false; break } } }
            if found && at != TOP { if self.model.expand(at) { self.read_inside(port, at); } } else if self.model.waits(&path) { later.push(path); }
        }
        self.reopen = later;
    }
    /// Something came from a worker. True when it was this pane's.
    pub fn on_msg(&mut self, port: &Port, m: &mut Option<Msg>) -> bool {
        let req = match m { Some(Msg::Chunk { req, .. } | Msg::Done { req, .. } | Msg::Failed { req, .. } | Msg::Probed { req, .. }) => *req, _ => return false };
        if self.probe == Some(req) {
            if let Some(Msg::Probed { mtime, inner_changed, .. }) = m.take() { self.probe = None; if self.load == Load::Ready && ((mtime.is_some() && mtime != self.mtime) || inner_changed) { self.refresh(port); } else if matches!(self.load, Load::Failed(_)) && mtime.is_some() { self.refresh(port); } }
            return true
        }
        let Some((parent, _)) = self.reqs.get(&req).map(|(p, c)| (*p, c.clone())) else { return false };
        match m.take() {
            Some(Msg::Chunk { entries, .. }) => self.keep(|model| model.add(parent, entries)),
            Some(Msg::Done { mtime, free, .. }) => {
                self.reqs.remove(&req); self.keep(|model| model.set_state(parent, Kids::Loaded)); self.reapply_sequences(parent); self.keep(|_| {});
                if parent != TOP { let at = self.model.path_of(parent, self.path()); self.inner.retain(|(p, _)| *p != at); self.inner.push((at, mtime)); }
                if parent == TOP {
                    self.load = Load::Ready; self.mtime = mtime; self.free = free; self.listed = true;
                    if let Some(look) = self.restore.take() { self.choose(&look.selected); if self.mode == Mode::List { self.table.bar.offset = look.scroll; } else { self.grid.bar.offset = look.scroll; } if look.scroll == 0.0 { if let Some(c) = self.sel().cursor { self.reveal_later(c); } } }
                }
                self.reopen(port);
                // a folder looked into is read: open, when it is tidy - it holds something, and a few rows at most
                if parent == TOP { self.peek_folders(port); } else if self.peeked.remove(&parent) { if self.model.rows_inside(parent).is_some_and(|n| (1..=TIDY).contains(&n)) { self.model.expand(parent); } self.peek_more(port); }
                self.keep(|_| {});
            }
            Some(Msg::Failed { why, .. }) => { self.reqs.remove(&req); if self.peeked.remove(&parent) { self.peek_more(port); } if parent == TOP { self.load = Load::Failed(why.clone()); } self.keep(|model| model.set_state(parent, Kids::Failed(why))); }
            _ => {}
        }
        true
    }
    /// A row to bring into view at the next layout (the views know their size only then).
    fn reveal_later(&mut self, row: usize) { let rh = table::ROW_HEIGHT * self.scale; if self.mode == Mode::List { self.table.bar.offset = (row as f64 * rh - 2.0 * rh).max(0.0); } else { let g = self.grid.geometry(); self.grid.bar.offset = (g.cell(row).y0 - g.top).max(0.0); } }

    pub fn set_mode(&mut self, mode: Mode) {
        if mode == self.mode { return }
        // the choice goes with the entries from one view to the other
        let (ids, cursor): (Vec<u32>, Option<u32>) = { let s = self.sel(); (s.iter().filter_map(|i| self.model.row(i)).collect(), s.cursor.and_then(|c| self.model.row(c))) };
        self.sel_mut().reset(); self.mode = mode; self.model.tree = mode == Mode::List; self.model.rebuild();
        let n = self.model.len(); self.table.sel.resize(n); self.grid.sel.resize(n);
        let rows: Vec<usize> = ids.iter().filter_map(|id| self.model.row_of(*id)).collect(); let cursor = cursor.and_then(|c| self.model.row_of(c)).or(rows.first().copied());
        let s = self.sel_mut(); s.set(rows); s.cursor = cursor; s.anchor = cursor; self.count();
        if let Some(c) = cursor { self.reveal_later(c); }
    }
    /// The columns shown and their widths are set (the sort's mark goes to where its column now is; none when it is hidden).
    pub fn set_columns(&mut self, l: ColLayout) {
        let base = columns(); self.cols = (0..4).filter(|i| *i == 0 || l.show[*i]).collect();
        self.table.columns = self.cols.iter().map(|i| { let mut c = base[*i].clone(); if *i > 0 { c.width = l.width[*i]; } c }).collect();
        self.table.sort = (self.cols.iter().position(|c| *c == self.model.sort.column()).unwrap_or(usize::MAX), self.model.ascending); self.col_layout = l;
    }
    /// The columns as they are now: what was set, with the widths the dividers were dragged to.
    pub fn columns_now(&self) -> ColLayout { let mut l = self.col_layout; for (k, i) in self.cols.iter().enumerate() { if *i > 0 { if let Some(c) = self.table.columns.get(k) { l.width[*i] = c.width; } } } l }
    /// The field the list is sorted by, when its column is not shown (the window says it: a narrow pane, row 488).
    pub fn hidden_sort(&self) -> Option<&'static str> { let c = self.model.sort.column(); (self.mode == Mode::List && !self.cols.contains(&c)).then(|| COLUMN_NAMES[c]) }
    pub fn set_sort(&mut self, by: SortBy, ascending: bool) { self.table.sort = (self.cols.iter().position(|c| *c == by.column()).unwrap_or(usize::MAX), ascending); self.keep(|m| { m.sort = by; m.ascending = ascending; }); }
    pub fn set_hidden(&mut self, on: bool) { self.keep(|m| m.show_hidden = on); }
    pub fn set_folders_first(&mut self, on: bool) { self.keep(|m| m.folders_first = on); }
    /// The search field's text filters the folder in view.
    pub fn set_search(&mut self, text: &str) { self.search = text.to_string(); if self.found.is_some() { return } if self.model.filter() != text.to_lowercase() { self.keep(|m| m.set_filter(text)); } }
    pub fn select_all(&mut self) { self.sel_mut().select_all(); self.count(); }
    /// Rows a..=b are chosen (the scripted looks).
    pub fn select_rows(&mut self, a: usize, b: usize) { let n = self.model.len(); if n == 0 { return } let s = self.sel_mut(); s.resize(n); s.select_only(a.min(n - 1)); s.extend_to(b.min(n - 1)); self.count(); }
    pub fn scroll_to(&mut self, row: usize) { self.reveal_later(row); }

    /// Open a folder in place (the list).
    pub fn expand(&mut self, port: &Port, row: usize) { let Some(id) = self.model.row(row) else { return }; self.shut.remove(&*self.model.node(id).name); self.peeked.remove(&id); let mut read = false; self.keep(|m| read = m.expand(id)); if read { self.read_inside(port, id); } }
    pub fn collapse(&mut self, row: usize) { if let Some(id) = self.model.row(row) { if self.tidy && self.model.node(id).depth == 0 { self.shut.insert(self.model.node(id).name.to_string()); } self.keep(|m| m.collapse(id)); } }
    /// A double click, the open key: a folder is gone into. A file: nothing yet (the lightbox is a later slice; the system is NOT asked to open it).
    pub fn activate(&mut self, port: &Port, row: usize) { if let Some(id) = self.model.row(row) { if self.model.node(id).dir { let p = self.model.path_of(id, self.path()); self.go(port, p); } else { self.preview = Some(row); } } }
    /// The Open command: the entry under the cursor, when it is chosen - a folder is gone into, a file is opened in its default application (row 473, point 2).
    pub fn open_chosen(&mut self, port: &Port) { if let Some(c) = self.sel().cursor.filter(|c| self.sel().is_selected(*c)) { match self.model.row(c) { Some(id) if !self.model.node(id).dir => self.open_default = Some(self.model.path_of(id, self.path())), _ => self.activate(port, c) } } }
    /// What row `row` is, for the lightbox: (where, its name, its size, its kind, whether it is a folder).
    pub fn entry(&self, row: usize) -> Option<(PathBuf, String, u64, String, bool)> { let id = self.model.row(row)?; let n = self.model.node(id); Some((self.model.path_of(self.model.rep(id), self.path()), n.name.to_string(), n.size, self.model.kind(id).to_string(), n.dir)) }
    /// The sequence at a row, as the player opens it: the pattern of its frames' names (`dir/shot_010.%04d.exr`), its
    /// first and last frame. None: no sequence, or one made by hand whose names are no such pattern.
    pub fn sequence_at(&self, row: usize) -> Option<(String, i64, i64)> {
        let id = self.model.row(row)?; if !self.model.is_sequence(id) { return None } let files = self.model.files_of(id);
        let parse = |f: u32| min_paths::sequence::parse_frame(&self.model.node(f).name).map(|(b, s, d, e)| (b, s, d, e.to_string()));
        let (base, sep, digits, ext) = parse(*files.first()?)?; let (b2, s2, last, e2) = parse(*files.last()?)?;
        if (b2.to_lowercase(), s2, e2.to_lowercase(), last.len()) != (base.to_lowercase(), sep.clone(), ext.to_lowercase(), digits.len()) { return None }
        let dir = self.model.path_of(*files.first()?, self.path()).parent()?.to_path_buf(); let esc = |t: &str| t.replace('%', "%%");
        Some((dir.join(format!("{}{}%0{}d.{}", esc(&base), esc(&sep), digits.len(), esc(&ext))).to_string_lossy().into_owned(), digits.parse().ok()?, last.parse().ok()?))
    }
    /// The row under the cursor, when it is chosen.
    pub fn cursor_row(&self) -> Option<usize> { self.sel().cursor.filter(|c| self.sel().is_selected(*c)) }
    /// The row the entry at `path` is shown at.
    pub fn row_at_path(&self, path: &Path) -> Option<usize> { self.model.row_of(self.model.shown_as(self.id_at(path)?)) }
    /// The next row (`step` 1) or the one before (-1) that is not a folder.
    pub fn next_file(&self, from: usize, step: i32) -> Option<usize> { let n = self.model.len() as i64; let mut i = from as i64 + step as i64; while i >= 0 && i < n { if self.model.row(i as usize).is_some_and(|id| !self.model.node(id).dir) { return Some(i as usize) } i += step as i64; } None }
    /// Choose this row alone and bring it into view (the lightbox moved on to it).
    pub fn choose_row(&mut self, row: usize) { self.select_rows(row, row); if self.mode == Mode::List { self.table.reveal(row); } else { self.grid.reveal(row); } }

    /// The folder shown at a point of the pane, if one is.
    pub fn folder_at(&self, x: f64, y: f64) -> Option<PathBuf> {
        let row = if self.mode == Mode::List { self.table.row_at(x, y) } else { self.grid.tile_at(x, y) }?;
        let id = self.model.row(row)?; self.model.node(id).dir.then(|| self.model.path_of(id, self.path()))
    }
    /// The chosen entries, for a menu: (where, it is a folder, it is a package). No more than `max`.
    /// (A sequence shown as one entry is given by the frame that stands for it - its middle one: what a menu's "Open"
    /// hands to an application. For everything that acts on FILES see [`Pane::chosen_files`].)
    pub fn chosen_entries(&self, max: usize) -> Vec<(PathBuf, bool, bool)> {
        self.sel().iter().filter_map(|i| self.model.row(i)).take(max).map(|id| { let n = self.model.node(id); (self.model.path_of(self.model.rep(id), self.path()), n.dir, n.package) }).collect()
    }
    /// The chosen entries as what can be transcoded: a video file, or a sequence shown as one entry (at the rate
    /// remembered for it). None when one of them is neither.
    pub fn chosen_media(&self) -> Option<Vec<crate::transcode::Source>> {
        let rows: Vec<usize> = self.sel().iter().collect(); if rows.is_empty() { return None }
        rows.into_iter().map(|row| { let id = self.model.row(row)?; let n = self.model.node(id);
            if let Some((pattern, start, end)) = self.sequence_at(row) { let rate = crate::settings::sequence_rate(&pattern); return Some(crate::transcode::Source::Sequence { pattern, start, end, rate }) }
            (!n.dir && !self.model.is_sequence(id) && crate::transcode::is_video(&n.name)).then(|| crate::transcode::Source::File(self.model.path_of(id, self.path()))) }).collect()
    }
    /// Every file and folder the chosen entries stand for: a sequence is all of its frames (copy, move, trash, a drag).
    pub fn chosen_files(&self) -> Vec<PathBuf> { self.sel().iter().filter_map(|i| self.model.row(i)).flat_map(|id| self.model.files_of(id)).map(|id| self.model.path_of(id, self.path())).collect() }
    /// The chosen entries for Duplicate: the plain files and folders; and each chosen sequence as its frames - (the
    /// file, the sequence's base, what follows the base in the frame's name) - so that it is duplicated AS a sequence.
    /// A sequence made by hand whose names the detector cannot read goes with the plain files.
    pub fn chosen_for_duplicate(&self) -> (Vec<PathBuf>, Vec<Vec<(PathBuf, String, String)>>) {
        let (mut plain, mut seqs) = (vec![], vec![]);
        for id in self.sel().iter().filter_map(|i| self.model.row(i)) {
            let files = self.model.files_of(id);
            let frames: Option<Vec<(PathBuf, String, String)>> = self.model.is_sequence(id).then(|| files.iter().map(|f| { let name = &*self.model.node(*f).name; let (base, ..) = min_paths::sequence::parse_frame(name)?; Some((self.model.path_of(*f, self.path()), base.clone(), name[base.len()..].to_string())) }).collect()).flatten();
            match frames { Some(fr) => seqs.push(fr), None => plain.extend(files.iter().map(|f| self.model.path_of(*f, self.path()))) }
        }
        (plain, seqs)
    }
    /// The one chosen entry is a sequence shown as one.
    pub fn chosen_sequence(&self) -> bool { let mut it = self.sel().iter().filter_map(|i| self.model.row(i)); matches!((it.next(), it.next()), (Some(id), None) if self.model.is_sequence(id)) }
    /// Sequences are shown as one entry each, or every file by itself (row 475).
    pub fn set_sequences(&mut self, on: bool) { self.keep(|m| m.sequences = on); }
    /// The chosen sequence is shown as its separate files after all; remembered for this folder while the pane lives.
    pub fn split_chosen(&mut self) {
        let ids: Vec<u32> = self.sel().iter().filter_map(|i| self.model.row(i)).filter(|id| self.model.is_sequence(*id)).collect(); if ids.is_empty() { return }
        for id in &ids { let at = self.model.path_of(*id, self.path()); if !self.split.contains(&at) { self.split.push(at); } }
        self.keep(|m| for id in &ids { m.split(*id); });
    }
    /// The chosen files become one sequence, whatever the rules say. False: their names differ in more than a number.
    pub fn group_chosen(&mut self) -> bool {
        let ids: Vec<u32> = self.sel().iter().filter_map(|i| self.model.row(i)).collect(); let paths: Vec<PathBuf> = ids.iter().map(|id| self.model.path_of(*id, self.path())).collect();
        let mut made = None; self.keep(|m| made = m.force_sequence(&ids));
        match made { Some(id) => { self.forced.push(paths); if let Some(row) = self.model.row_of(id) { self.choose_row(row); } true } None => false }
    }
    /// After a folder was read: what a hand said of its sequences before is said again (split ones, forced ones).
    fn reapply_sequences(&mut self, parent: u32) {
        let dir = if parent == TOP { self.path().to_path_buf() } else { self.model.path_of(parent, self.path()) };
        let rel = |p: &Path| -> Option<Vec<String>> { Some(p.strip_prefix(self.history.current()).ok()?.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect()) };
        let split: Vec<u32> = self.split.iter().filter(|p| p.parent() == Some(&dir)).filter_map(|p| self.model.id_of(&rel(p)?)).collect();
        let forced: Vec<Vec<u32>> = self.forced.iter().filter(|g| g.first().and_then(|p| p.parent()) == Some(&dir)).filter_map(|g| g.iter().map(|p| self.model.id_of(&rel(p)?)).collect::<Option<Vec<u32>>>()).collect();
        for id in split { self.model.split(id); } for g in forced { self.model.force_sequence(&g); }
    }
    /// The folders in view, each with where its row or tile is: a drop on one goes INTO it.
    pub fn folder_zones(&self) -> Vec<(Rect, PathBuf)> {
        let n = self.model.len(); let list = self.mode == Mode::List;
        let (a, b) = if list { table::visible_rows(self.table.bar.offset, self.table.body().height(), table::ROW_HEIGHT * self.scale, n) } else { self.grid.geometry().visible(self.grid.bar.offset, self.rect.height(), n) };
        let clip = if list { self.table.body() } else { self.rect };
        (a..b).filter_map(|i| { let id = self.model.row(i)?; if !self.model.node(id).dir { return None } let r = if list { self.table.row_rect(i) } else { self.grid.cell_rect(i) }.intersect(clip); (r.width() > 0.0 && r.height() > 0.0).then(|| (r, self.model.path_of(id, self.path()))) }).collect()
    }
    /// The middle of a row, as the pointer would find it (the scripted looks).
    pub fn row_point(&self, row: usize) -> Option<(f64, f64)> { if row >= self.model.len() { return None } let r = if self.mode == Mode::List { self.table.row_rect(row) } else { self.grid.cell_rect(row) }; Some(((r.x0 + r.x1) / 2.0, (r.y0 + r.y1) / 2.0)) }

    fn handle(&mut self, port: &Port, events: Vec<ViewEvent>) {
        for e in events { match e {
            ViewEvent::Activated(row) => { self.activate(port, row); return }
            ViewEvent::SelectionChanged => self.count(),
            ViewEvent::SortChanged(col, asc) => self.set_sort(SortBy::of_column(self.cols.get(col).copied().unwrap_or(0)), asc),
            ViewEvent::Expand(row) => self.expand(port, row),
            ViewEvent::Collapse(row) => self.collapse(row),
            ViewEvent::ContextMenu(row, at) => self.menu_at = Some((row, at)),
            ViewEvent::DragStart(_) => self.drag_out = true,
        } }
    }
    /// A pointer event. True when a repaint is needed.
    pub fn pointer(&mut self, e: &Event, mods: Mods, now: Instant, port: &Port) -> bool {
        let (events, repaint) = if self.mode == Mode::List { self.table.event(e, &Names(&self.model), mods, now) } else { self.grid.event(e, mods, now) };
        let any = !events.is_empty(); self.handle(port, events); repaint || any
    }
    /// A key for the view. True when it was the view's.
    pub fn key(&mut self, k: &KeyEvent, now: Instant, port: &Port) -> bool {
        let (events, taken) = if self.mode == Mode::List { self.table.key(k, &Names(&self.model), now) } else { self.grid.key(k, &Names(&self.model), now) };
        self.handle(port, events); taken
    }
    pub fn wheel(&mut self, dy: f64, now: Instant) -> bool { if self.mode == Mode::List { self.table.wheel(dy, now) } else { self.grid.wheel(dy, now) } }
    pub fn animating(&self, now: Instant) -> bool { self.table.animating(now) || self.grid.animating(now) }
    pub fn resizing(&self) -> bool { self.mode == Mode::List && self.table.resizing() }

    /// Place the views (before the events and the paint of a frame).
    pub fn layout(&mut self, rect: Rect, scale: f64, active: bool) {
        self.rect = rect; self.scale = scale; let n = self.model.len();
        self.table.focused = active; self.grid.focused = active;
        if self.mode == Mode::List { self.table.layout(rect, n, scale); } else { self.grid.layout(rect, n, scale); }
    }
    pub fn paint(&mut self, scene: &mut Scene, fonts: &mut Fonts, icons: &mut Icons, thumbs: &mut Thumbs, scale: f64, now: Instant) {
        let rect = self.rect; if rect.width() <= 1.0 || rect.height() <= 1.0 { return }
        let today = format::local(format::now_secs());
        // the icons of what is in view are asked for (they come later, on their own thread)
        let px = if self.mode == Mode::List { bucket(16.0 * scale) } else { bucket(self.grid.tile * scale) };
        let (a, b) = if self.mode == Mode::List { table::visible_rows(self.table.bar.offset, self.table.body().height(), table::ROW_HEIGHT * scale, self.model.len()) } else { self.grid.geometry().visible(self.grid.bar.offset, rect.height(), self.model.len()) };
        // ... and so are the pictures of single files, made in the helpers; only what is in view is asked for
        let grid = self.mode == Mode::Grid; let tpx = if grid { thumbs::picture_px(self.grid.tile * scale) } else { 32 };
        let mut keys: Vec<Option<u64>> = Vec::with_capacity(b.saturating_sub(a));
        for i in a..b {
            let mut key = None;
            if let Some(id) = self.model.row(i) {
                icons.get(self.model.ext(id), px);
                // (a sequence has ONE picture: its middle frame's - row 456, point 2)
                let src = self.model.rep(id); let n = self.model.node(src);
                if let Some(kind) = thumbs::plan(self.model.ext(src), n.package, n.dir, n.size, grid) { key = Some(thumbs.want(&self.model.path_of(src, self.history.current()), self.model.ext(src), n.size, n.mtime, tpx, kind)); }
            }
            keys.push(key);
        }
        let rows = Rows { model: &self.model, icons, px, today, thumbs, keys: &keys, first: a, root: self.history.current(), cols: &self.cols };
        if self.mode == Mode::List { self.table.paint(scene, fonts, &rows, now); } else { self.grid.paint(scene, fonts, &rows, now); }
        // an empty pane says why
        if self.model.len() == 0 {
            let (text, bad) = match &self.load { Load::Loading => ("Loading\u{2026}".to_string(), false), Load::Failed(why) => (format!("This folder cannot be read: {why}"), true),
                Load::Ready => (if self.model.filter().is_empty() { if self.model.counts().1 > 0 { "Only hidden items here".to_string() } else { "This folder is empty".to_string() } } else { "Nothing here matches the search".to_string() }, false) };
            let top = if self.mode == Mode::List { self.table.body().y0 } else { rect.y0 }; let size = t::BODY_SIZE_M * scale as f32;
            let icon = if bad { fonts.icon("warning", size * 1.2, paint::color(t::NOTICE_VISUAL_COLOR)) } else { None }; let iw = icon.as_ref().map(|i| i.width() as f64 + 8.0 * scale).unwrap_or(0.0);
            let l = fonts.layout_fit(&text, Family::Sans, size, t::FONT_WEIGHT_REGULAR as f32, paint::color(if bad { t::NEUTRAL_CONTENT_COLOR_DEFAULT } else { t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT }), rect.width() - 32.0 * scale - iw);
            let x = rect.x0 + (rect.width() - l.width() as f64 - iw) / 2.0; let y = top + 28.0 * scale;
            if let Some(i) = &icon { draw_layout(scene, i, Affine::translate((x, y + (l.height() as f64 - i.height() as f64) / 2.0))); }
            draw_layout(scene, &l, Affine::translate((x + iw, y)));
        }
    }
    /// The status bar's left: the items, the hidden ones, the chosen ones and their size.
    pub fn status(&self) -> String {
        if let Load::Failed(_) = self.load { return String::new() }
        let (shown, hidden) = self.model.counts(); let mut s = if self.found.is_some() { format!("{} found", group(shown)) } else if shown == 1 { "1 item".to_string() } else { format!("{} items", group(shown)) };
        if hidden > 0 { s.push_str(&format!(", {} hidden", group(hidden))); }
        if self.loading() { s.push_str(if self.found.is_some() && self.load == Load::Loading { "  \u{b7}  searching\u{2026}" } else { "  \u{b7}  reading\u{2026}" }); }
        let (n, bytes) = self.chosen; if n > 0 { s.push_str(&format!("  \u{b7}  {} selected, {}", group(n), format::size_text(bytes, format::DECIMAL))); }
        // one sequence chosen: how many frames it has, and how many of its range are not there
        if n == 1 { if let Some((frames, missing)) = self.sel().iter().next().and_then(|i| self.model.row(i)).and_then(|id| self.model.frames(id)) { s.push_str(&format!("  \u{b7}  {} frames", group(frames))); if missing > 0 { s.push_str(&format!(", {} missing", group(missing))); } } }
        s
    }
}
/// 20000 as "20,000".
pub fn group(n: usize) -> String { let s = n.to_string(); let mut out = String::new(); for (i, c) in s.chars().enumerate() { if i > 0 && (s.len() - i) % 3 == 0 { out.push(','); } out.push(c); } out }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lister::tests::Temp;
    use std::sync::mpsc::{channel, Receiver};
    use std::time::Duration;
    fn port() -> (Port, Receiver<Msg>) { let (tx, rx) = channel(); (Port { tx, wake: Arc::new(|| {}) }, rx) }
    /// Take what the workers send until the pane waits for nothing more.
    fn settle(p: &mut Pane, port: &Port, rx: &Receiver<Msg>) { while p.loading() { let m = rx.recv_timeout(Duration::from_secs(30)).expect("the worker answers"); let mut m = Some(m); p.on_msg(port, &mut m); } }
    fn names(p: &Pane) -> Vec<String> { (0..p.model.len()).map(|i| match p.model.row(i) { Some(id) => format!("{}{}", "  ".repeat(p.model.node(id).depth as usize), p.model.node(id).name), None => "  <note>".into() }).collect() }
    fn chosen(p: &Pane) -> Vec<String> { p.sel().iter().filter_map(|i| p.model.row(i)).map(|id| p.model.node(id).name.to_string()).collect() }
    fn tree() -> Temp { let t = Temp::new("pane"); for f in ["shot_10.exr", "shot_2.exr", "notes.pdf"] { t.file(f, 10); } t.hidden_file(".secret", 10); t.file("renders/beauty_2.exr", 100); t.file("renders/beauty_10.exr", 100); t.file("renders/v002/a.txt", 1); t.dir("assets"); t }

    #[test]
    fn a_folder_is_listed_sorted_and_opened_in_place() {
        let t = tree(); let (port, rx) = port(); let mut p = Pane::new(t.0.clone(), &port);
        assert_eq!(p.load, Load::Loading); settle(&mut p, &port, &rx); assert_eq!(p.load, Load::Ready);
        assert_eq!(names(&p), ["assets", "renders", "notes.pdf", "shot_2.exr", "shot_10.exr"]); assert_eq!(p.status(), "5 items, 1 hidden"); assert!(p.free.is_some());
        p.expand(&port, 1); assert_eq!(names(&p)[2], "  <note>", "\"Loading\" under the folder until its entries come"); settle(&mut p, &port, &rx);
        assert_eq!(names(&p), ["assets", "renders", "  v002", "  beauty_2.exr", "  beauty_10.exr", "notes.pdf", "shot_2.exr", "shot_10.exr"]);
        // the choice stays on its entries when rows move: choose shot_2 and a file inside, then close the folder
        p.select_rows(6, 6); p.table.sel.click(3, Mods { shift: false, cmd: true }); p.count(); assert_eq!(chosen(&p), ["beauty_2.exr", "shot_2.exr"]); assert_eq!(p.chosen, (2, 110));
        p.collapse(1); assert_eq!(names(&p).len(), 5); assert_eq!(chosen(&p), ["shot_2.exr"]); assert_eq!(p.status(), "5 items, 1 hidden  \u{b7}  1 selected, 10 bytes");
        p.set_sort(SortBy::Name, false); assert_eq!(names(&p), ["renders", "assets", "shot_10.exr", "shot_2.exr", "notes.pdf"]); assert_eq!(chosen(&p), ["shot_2.exr"]);
        p.set_hidden(true); assert_eq!(names(&p).len(), 6); assert_eq!(p.status(), "6 items  \u{b7}  1 selected, 10 bytes");
        p.set_search("SHOT"); assert_eq!(names(&p), ["shot_10.exr", "shot_2.exr"]); p.set_search(""); assert_eq!(names(&p).len(), 6);
        // the grid shows the folder's own entries, and the choice goes with it
        p.set_sort(SortBy::Name, true); p.set_hidden(false); p.expand(&port, 1); settle(&mut p, &port, &rx); assert_eq!(names(&p).len(), 8);
        p.set_mode(Mode::Grid); assert_eq!(names(&p).len(), 5); assert_eq!(chosen(&p), ["shot_2.exr"]); p.set_mode(Mode::List); assert_eq!(names(&p).len(), 8); assert_eq!(chosen(&p), ["shot_2.exr"]);
    }
    #[test]
    fn navigation_history_and_what_comes_back() {
        let t = tree(); let (port, rx) = port(); let mut p = Pane::new(t.0.clone(), &port); settle(&mut p, &port, &rx);
        // into "renders" by its row; folders opened in place are forgotten by a navigation
        p.expand(&port, 0); settle(&mut p, &port, &rx); p.select_rows(3, 4); assert_eq!(chosen(&p), ["shot_2.exr", "shot_10.exr"]);
        p.activate(&port, 1); assert_eq!(p.path(), t.0.join("renders")); assert_eq!(p.model.len(), 0, "the old rows are gone at once"); settle(&mut p, &port, &rx);
        assert_eq!(names(&p), ["v002", "beauty_2.exr", "beauty_10.exr"]); assert!(p.history.can_back() && !p.history.can_forward());
        p.activate(&port, 1); assert_eq!(p.path(), t.0.join("renders"), "a file is not gone into"); assert_eq!(p.preview.take(), Some(1), "a double click on a file is the lightbox's (or the default application's): the window decides");
        assert_eq!(p.next_file(0, 1), Some(1)); assert_eq!(p.next_file(1, 1), Some(2)); assert_eq!(p.next_file(2, 1), None); assert_eq!(p.next_file(1, -1), None, "the folder before it is stepped over, and there is nothing before that");
        assert_eq!(p.entry(1).map(|e| (e.1, e.4)), Some(("beauty_2.exr".to_string(), false))); assert_eq!(p.row_at_path(&t.0.join("renders/beauty_10.exr")), Some(2));
        // back: the choice is put back; nothing is open in place any more
        p.back(&port); settle(&mut p, &port, &rx); assert_eq!(p.path(), t.0); assert_eq!(chosen(&p), ["shot_2.exr", "shot_10.exr"]); assert_eq!(names(&p).len(), 5); assert!(p.history.can_forward());
        p.forward(&port); settle(&mut p, &port, &rx); assert_eq!(p.path(), t.0.join("renders"));
        // up: the folder left is the one chosen
        p.up(&port); settle(&mut p, &port, &rx); assert_eq!(p.path(), t.0); assert_eq!(chosen(&p), ["renders"]);
        p.go(&port, t.0.join("renders").join("v002")); settle(&mut p, &port, &rx); assert_eq!(names(&p), ["a.txt"]); assert_eq!(p.title(), "v002");
        p.up(&port); settle(&mut p, &port, &rx); assert_eq!(chosen(&p), ["v002"]);
    }
    #[test]
    fn a_reading_nobody_waits_for_is_dropped_and_a_bad_folder_says_so() {
        let t = tree(); let (port, rx) = port(); let mut p = Pane::new(t.0.clone(), &port);
        // gone elsewhere before the first reading was taken in: its chunks are not this pane's any more
        let first = rx.recv_timeout(Duration::from_secs(30)).unwrap(); p.go(&port, t.0.join("renders"));
        let mut m = Some(first); assert!(!p.on_msg(&port, &mut m), "the first reading's answer is dropped"); assert_eq!(p.model.len(), 0);
        settle(&mut p, &port, &rx); assert_eq!(names(&p), ["v002", "beauty_2.exr", "beauty_10.exr"]);
        p.go(&port, t.0.join("nowhere")); settle(&mut p, &port, &rx); assert_eq!(p.load, Load::Failed("it does not exist".into())); assert_eq!(p.model.len(), 0); assert_eq!(p.status(), "");
        p.back(&port); settle(&mut p, &port, &rx); assert_eq!(p.load, Load::Ready, "the pane still goes back");
    }
    #[test]
    fn refresh_keeps_the_choice_and_what_is_open_and_sees_what_changed() {
        let t = tree(); let (port, rx) = port(); let mut p = Pane::new(t.0.clone(), &port); settle(&mut p, &port, &rx);
        p.expand(&port, 1); settle(&mut p, &port, &rx); p.expand(&port, 2); settle(&mut p, &port, &rx); assert_eq!(names(&p)[2..4], ["  v002", "    a.txt"]);
        p.select_rows(7, 7); assert_eq!(chosen(&p), ["shot_2.exr"]);
        t.file("renders/v002/b.txt", 1); t.file("added.mov", 5);
        p.refresh(&port); settle(&mut p, &port, &rx); settle(&mut p, &port, &rx);
        assert_eq!(names(&p), ["assets", "renders", "  v002", "    a.txt", "    b.txt", "  beauty_2.exr", "  beauty_10.exr", "added.mov", "notes.pdf", "shot_2.exr", "shot_10.exr"]); assert_eq!(chosen(&p), ["shot_2.exr"]);
        // the window becomes active: nothing changed - nothing is read again; something changed - it is
        p.activated(&port); let mut m = Some(rx.recv_timeout(Duration::from_secs(30)).unwrap()); assert!(p.on_msg(&port, &mut m)); assert!(!p.loading(), "unchanged: not read again");
        // (no second has to pass: the folder's time is compared as finely as the system keeps it)
        t.file("later.txt", 1);
        p.activated(&port); let mut m = Some(rx.recv_timeout(Duration::from_secs(30)).unwrap()); assert!(p.on_msg(&port, &mut m)); assert!(p.loading(), "the folder's own time changed: read again"); settle(&mut p, &port, &rx);
        assert!(names(&p).contains(&"later.txt".to_string()));
        // a file taken out of a folder OPENED IN PLACE changes that folder's time, not the one in view's: seen too
        assert!(names(&p).contains(&"    b.txt".to_string())); std::fs::remove_file(t.0.join("renders/v002/b.txt")).unwrap();
        p.activated(&port); let mut m = Some(rx.recv_timeout(Duration::from_secs(30)).unwrap()); assert!(p.on_msg(&port, &mut m)); assert!(p.loading(), "read again"); settle(&mut p, &port, &rx); settle(&mut p, &port, &rx);
        assert!(!names(&p).contains(&"    b.txt".to_string()) && names(&p).contains(&"    a.txt".to_string()));
        assert_eq!(group(20000), "20,000"); assert_eq!(group(999), "999"); assert_eq!(group(1234567), "1,234,567");
    }
}
