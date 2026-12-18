//! The window: one list of batches, each with its files, and beside it what is made of the chosen batch. A file's player opens
//! over the list when it is asked for, and only then (the owner, 2026-12-17: "Not everything is going to need prep").
//! Everything is drawn here, from `min-ui`'s parts and QCView's bars; what it means is `model.rs`'s and `queue.rs`'s.
use crate::{editor::{Editor, Example, Out}, shelf::{self, Imported, Shelf}, model::{self, Files, Look, Tone}, player::{Play, Shows, Sound, View}, queue::Queue, settings as set};
use kurbo::{Affine, Rect};
use min_present::{Output, Presenter};
use min_theme::tokens as t;
use min_ui::{checkbox, paint, Dialog, Menu, MenuItem, progress, selection::Mods, ActionButton, Event, Family, Fonts, KeyEvent, NumberField, Picker, Response, ScrollBar, ScrubCmd, ScrubState, Scrubber, Switch, TextButton, Toast, ToastKind, UiLayer, Variant};
use mt_encode::Facts;
use mt_task::{delivery::{Codec, Delivery, Import, Pad, Size}, sound::SoundChoice, task::{self, Item, Look as Tint, State, Task, Trim}, Rate};
use qcv_bars::{clip_bar::{BarCmd, ClipBar, Zone}, color_drawer::{self as drawer, ColorDrawer}, transport_bar::{Cmd, TransportBar}};
use qcv_color::model::{ClipChain, Library, OcioChain, Preset, Stored};
use qcv_player::{Action, HwDevice, TimecodeFormatter};
use std::{collections::{HashMap, HashSet}, path::{Path, PathBuf}, sync::{mpsc, Arc, Mutex}, time::Instant};
use vello::Scene;
use winit31::{cursor::{Cursor, CursorIcon}, window::Window};

const RIGHT: f64 = 312.0; const TOP: f64 = 44.0; const HEAD: f64 = 44.0; const ROW: f64 = 48.0; const PAD: f64 = 16.0;
const CARD: f64 = 70.0; const FILE: f64 = 34.0; const OUT: f64 = 28.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit { Tick(usize), Show(usize), /// a batch by its place: itself, its triangle, its buttons
    Card(usize), Fold(usize), Start(usize), Stop(usize), Remove(usize), Folder(usize), /// a file of a batch
    File(usize, usize), Unfold(usize, usize), Trim(usize, usize), /// an output of a batch
    Reveal(usize, usize), Out(usize, usize), Again(usize), Clear, /// the presets: their menu, the editor
    More, Edit(usize) }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Act { BatchAgain, BatchCopy, BatchRemove, FileAgain, FileTrim, FileRemove, OutAgain(usize), OutReveal(usize), New, Import, ShowAll, Edit, Duplicate, Export, Hide, Delete, Nothing }
/// A question the window waits for.
#[derive(Clone, Debug)]
enum Modal { Import(String), Allow { batch: String, preset: String }, Delete(String) }
/// What the window wants from the shell: things that stop the loop for a moment.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ask { AddFiles, AddFolder, /// for a batch, which starts when it has one
    ChooseFolder { batch: String, start: bool }, Fullscreen, ImportPreset, /// its file's name, and what goes into it
    ExportPreset { name: String, text: String }, ChooseLut, /// for the open file's OCIO chain
    SceneLut, OcioConfig }
/// A row of the color picker.
#[derive(Clone, Debug, PartialEq)]
enum Shade { Mixed, AsItIs, Known(usize), Own, Lut }
pub const LUTS: [&str; 6] = ["cube", "3dl", "csp", "spi1d", "spi3d", "lut"];
type Passed = Result<Box<dyn min_present::ColorPass + Send>, String>;
fn reveal(file: &str) {
    let r = if cfg!(target_os = "macos") { std::process::Command::new("/usr/bin/open").args(["-R", file]).spawn() } else { std::process::Command::new("explorer").arg(format!("/select,{file}")).spawn() }; if let Err(e) = r { log::warn!("{e}"); }
}
fn name_of(path: &str) -> &str { path.rsplit(['/', '\\']).next().unwrap_or(path) }

type Walked = (Vec<model::Found>, String, Option<String>);
pub struct Ui {
    pub window: Arc<Box<dyn Window>>, pub presenter: Presenter, layer: UiLayer, fonts: Fonts, hw: Option<HwDevice>, pub line: Queue, files: Files, pub settings: min_settings::Settings,
    /// every delivery there is, as it is when it is not in a batch
    shelf: Shelf, /// changed beside a batch that does not make them, by batch and preset
    aside: HashMap<(String, String), Delivery>, editor: Option<Editor>, menu: Menu, acts: Vec<Act>, modal: Option<(Modal, Dialog)>, /// presets that were dropped, one question at a time
    arriving: Vec<String>, /// the list of presets moves to the one shown
    find: bool, rows: ScrollBar, rows_at: Rect, wake: Arc<dyn Fn() + Send + Sync>, /// the chosen batch, its chosen files, and the one whose player is open
    batch: Option<String>, chosen: Vec<String>, open: Option<String>, view: View, shown: usize, play: Option<Play>, trouble: Option<String>,
    read: mpsc::Sender<String>, looked: mpsc::Receiver<(String, Result<Facts, String>)>, tried: mpsc::Receiver<(bool, bool)>,
    /// folders that are being looked through, and what was in them
    walking: usize, walked: mpsc::Receiver<Walked>, walk: mpsc::Sender<Walked>, add_folder: TextButton, add: TextButton, back: ActionButton, prev: ActionButton, next: ActionButton, views: [ActionButton; 2], same: TextButton, choose: TextButton, bar: TransportBar, clips: ClipBar, scrub: Scrubber,
    /// the colors there are to choose from, the picker's rows, and the pass the player shows: the one it has, the one being set up
    colors: Library, presets: Vec<Preset>, drawer: ColorDrawer, tone: ActionButton,
    looks: Vec<Tint>, color: Picker, shades: Vec<Shade>, apply: Switch, tint: Option<String>, tinting: Option<(String, mpsc::Receiver<Passed>)>, tint_bad: Option<String>,
    sound: Picker, head: NumberField, tail: NumberField, dither: Switch, toast: Toast, hits: Vec<(Rect, Hit)>, hover: Option<Hit>, list: ScrollBar, folded: HashSet<String>, unfolded: HashSet<String>, last_click: Option<(String, Instant)>,
    area: Rect, viewport: Rect, pub mods: Mods, pub alt: bool, pub pointer: (f64, f64), cursor: CursorIcon, pub fullscreen: bool, drop: Option<(f64, f64)>, /// where a drop would go: a batch, or a new one
    aim: Option<Option<String>>, pub dirty: bool, drawn: (i32, bool), pub asks: Vec<Ask>,
}

fn label(icon: &'static str, text: &str, tip: &str) -> ActionButton { let mut b = ActionButton::new(icon, tip).size_s(); b.label = Some(text.into()); b.corners = min_ui::Corners::all(t::CORNER_RADIUS_MEDIUM_SIZE_SMALL as f64); b }
/// QCView's settings file, for the colors saved there. A scripted run or a walk reads it only when told where (`MT_QCVIEW_SETTINGS`).
fn qcview() -> Option<PathBuf> { match std::env::var_os("MT_QCVIEW_SETTINGS") { Some(d) => Some(PathBuf::from(d)), None if std::env::var_os("MT_SETTINGS_DIR").is_none() => min_settings::Settings::dir_for("QCView", "QCV"), None => None }.map(|d| d.join("settings.json")) }
pub const SOUNDS: [(SoundChoice, &str); 4] = [(SoundChoice::AsIs, "As it is"), (SoundChoice::Stereo, "Stereo from the file"), (SoundChoice::MixDown51, "Mix 5.1 to stereo"), (SoundChoice::Silent, "None")];

impl Ui {
    pub fn new(window: Arc<Box<dyn Window>>, line: Queue, wake: Arc<dyn Fn() + Send + Sync>) -> Option<Ui> {
        let instance = Presenter::instance(); let surface = instance.create_surface(window.clone()).ok()?; let size = window.surface_size();
        #[cfg(target_os = "macos")] let view = { use raw_window_handle::{HasWindowHandle, RawWindowHandle}; match window.window_handle().ok()?.as_raw() { RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr()), _ => None } };
        #[cfg(not(target_os = "macos"))] let view = None;
        let mut presenter = Presenter::new(&instance, surface, (size.width.max(1), size.height.max(1)), Output::Auto, view).ok()?; presenter.engine.set_ui_scale(window.scale_factor() as f32);
        let layer = UiLayer::new(&presenter.engine.device, size.width.max(1), size.height.max(1)).ok()?; presenter.engine.set_overlay(Some(layer.view()));
        #[cfg(windows)] let dev = presenter.engine.dx12_device_raw(); #[cfg(not(windows))] let dev = None;
        // four files are read at a time, however many are dropped
        let (read, ask) = mpsc::channel::<String>(); let (tell, looked) = mpsc::channel(); let ask = Arc::new(Mutex::new(ask));
        for _ in 0..4 { let (ask, tell, wake) = (ask.clone(), tell.clone(), wake.clone()); std::thread::spawn(move || loop { let p = ask.lock().unwrap().recv(); let Ok(p) = p else { return }; let r = mt_encode::probe(&p); if tell.send((p, r)).is_err() { return } wake(); }); }
        // the computer's own encoders are started once, on nothing, beside the window
        let (can, tried) = mpsc::channel(); { let wake = wake.clone(); std::thread::spawn(move || { let _ = can.send(mt_encode::faster()); wake(); }); }
        let (walk, walked) = mpsc::channel(); let mut me = Ui { tried, walking: 0, walk, walked, add_folder: TextButton::new("Add Folder\u{2026}", Variant::Secondary).size_s(), window, presenter, layer, fonts: Fonts::new(), hw: HwDevice::platform(dev), line, files: Files::default(), settings: set::open(), shelf: Shelf::open(set::folder().map(|d| d.join("presets"))), aside: HashMap::new(), editor: None, menu: Menu::new(), acts: vec![], modal: None, arriving: vec![], find: false, rows: ScrollBar::default(), rows_at: Rect::ZERO, wake, batch: None, chosen: vec![], open: None, view: View::Source, shown: 0, play: None, trouble: None, read, looked,
            add: TextButton::new("Add Files\u{2026}", Variant::Secondary).size_s(), back: label("arrow-left", "Back", "Back to the list (Esc)"), prev: ActionButton::new("caret-left", "The file before").size_s(), next: ActionButton::new("caret-right", "The file after").size_s(),
            views: [label("", "Source", "The whole file, with its in and out points (Tab)"), label("", "Result", "What will be made, black included (Tab)")], same: TextButton::new("", Variant::Secondary).size_s(), choose: TextButton::new("Choose\u{2026}", Variant::Secondary).size_s(), bar: TransportBar::for_trimming(), clips: ClipBar::new(), scrub: Scrubber::new(),
            colors: Library::load(None), presets: vec![], drawer: ColorDrawer::new(false, 300.0, (None, 1000.0, false)), tone: label("", "Color", if cfg!(target_os = "macos") { "This file's color, in full (\u{2318}3)" } else { "This file's color, in full (Ctrl+3)" }),
            looks: vec![], color: Picker::new(vec!["As it is".into()], 0), shades: vec![Shade::AsItIs], apply: Switch::new(true), tint: None, tinting: None, tint_bad: None,
            sound: Picker::new(SOUNDS.iter().map(|s| s.1.to_string()).collect(), 0), head: NumberField::new(0, 0, 14_400, 1), tail: NumberField::new(0, 0, 14_400, 1), dither: Switch::new(true), toast: Toast::new(), hits: vec![], hover: None, list: ScrollBar::default(), folded: HashSet::new(), unfolded: HashSet::new(), last_click: None,
            area: Rect::ZERO, viewport: Rect::ZERO, mods: Mods::default(), alt: false, pointer: (0.0, 0.0), cursor: CursorIcon::Default, fullscreen: false, drop: None, aim: None, dirty: true, drawn: (-1, false), asks: vec![] };
        let paths: Vec<String> = me.line.tasks.iter().flat_map(|t| t.items.iter().map(|i| i.path.clone())).collect(); for p in paths { me.look_at(&p); } me.batch = me.line.tasks.first().map(|t| t.id.clone()); me.settle_shelf();
        me.colors = Library::load(me.settings.path()); me.refresh_colors(); me.drawer = ColorDrawer::new(me.settings.bool(set::DRAWER), me.settings.int(set::DRAWER_HEIGHT) as f64, (None, 1000.0, false)); me.drawer.lean = true; me.drawer.name_apply_all("Apply to All Files"); Some(me)
    }
    fn scale(&self) -> f64 { self.window.scale_factor() }
    pub fn resize(&mut self, w: u32, h: u32) { if w == 0 || h == 0 { return } self.presenter.resize(w, h); self.presenter.engine.set_ui_scale(self.window.scale_factor() as f32); self.layer.resize(&self.presenter.engine.device, w, h); self.presenter.engine.set_overlay(Some(self.layer.view())); self.dirty = true; }
    pub fn say(&mut self, text: &str, kind: ToastKind) { self.toast.show(text, kind, Instant::now()); self.dirty = true; }

    // ---- batches and files --------------------------------------------------------------------------------------------
    fn look_at(&mut self, p: &str) { if !self.files.looks.contains_key(p) { self.files.looks.insert(p.into(), Look::Looking); let _ = self.read.send(p.into()); } }
    fn at(&self) -> Option<usize> { self.line.place(self.batch.as_ref()?) }
    fn task(&self) -> Option<&Task> { self.at().map(|i| &self.line.tasks[i]) }
    fn item(&self) -> Option<&Item> { self.task()?.item(self.open.as_ref()?) }
    fn locked(&self) -> bool { self.task().is_some_and(|t| t.started) }
    /// Files for a batch, or a new one, which takes the deliveries and the folder used last.
    pub fn add_files(&mut self, paths: Vec<String>, into: Option<String>) {
        let (presets, paths): (Vec<String>, Vec<String>) = paths.into_iter().partition(|p| p.to_lowercase().ends_with(&format!(".{}", shelf::ENDING))); if !presets.is_empty() { self.import_files(&presets); if paths.is_empty() { return } }
        let (luts, paths): (Vec<String>, Vec<String>) = paths.into_iter().partition(|p| Path::new(p).extension().is_some_and(|e| LUTS.contains(&e.to_string_lossy().to_lowercase().as_str()))); if let Some(l) = luts.first() { if let Some(b) = into.clone().filter(|b| self.line.place(b).is_some()) && self.batch.as_ref() != Some(&b) { self.batch = Some(b); self.chosen.clear(); } self.set_color(Some(Tint::lut(l))); if paths.is_empty() { return } }
        let not = into.as_ref().and_then(|b| self.line.place(b)).map(|i| self.line.tasks[i].folder.clone()).filter(|f| !f.is_empty()).unwrap_or_else(|| self.settings.string(set::FOLDER));
        // a folder can be deep, and on a slow disk: it is looked through beside the window
        if paths.iter().any(|p| Path::new(p).is_dir()) { self.walking += 1; self.dirty = true; let (tell, wake) = (self.walk.clone(), self.wake.clone()); std::thread::spawn(move || { let (v, n) = model::videos(&paths, &not); let _ = tell.send((v, n, into)); wake(); }); return }
        let (v, name) = model::videos(&paths, &not); self.take_files(v, name, into);
    }
    fn take_files(&mut self, v: Vec<model::Found>, name: String, into: Option<String>) {
        if v.is_empty() { return self.say("There are no video files in that.", ToastKind::Notice) } for p in &v { self.look_at(&p.path); }
        match into.and_then(|b| self.line.place(&b)) {
            Some(i) => { let files = &self.files; let before = self.line.tasks[i].items.len(); self.line.edit(i, |t| { for p in &v { t.add_below(&p.path, &p.sub); } files.plan(t); }); if self.line.tasks[i].items.len() == before { self.say("These files are in the batch already.", ToastKind::Notice); } self.batch = Some(self.line.tasks[i].id.clone()); }
            None => {
                let last: Vec<Delivery> = serde_json::from_str(&self.settings.string(set::LAST)).ok().filter(|v: &Vec<Delivery>| !v.is_empty()).unwrap_or_else(|| self.shelf.list.iter().filter(|d| ["builtin-prores-422hq", "builtin-h264"].contains(&d.id.as_str())).cloned().collect());
                let mut t = Task::new(&name, &self.settings.string(set::FOLDER), vec![], last, Pad::Frames(self.settings.int(set::OWN_TAIL).max(0) as u32)); for p in &v { t.add_below(&p.path, &p.sub); } self.files.plan(&mut t); self.batch = Some(t.id.clone()); self.chosen.clear(); self.line.add(t); self.close(); self.list.offset = f64::MAX;
            }
        }
        self.dirty = true;
    }
    /// The batch a drop at this place goes to: the one under it, the one whose player is open, else a new one.
    pub fn drop_target(&self) -> Option<String> {
        if self.open.is_some() { return self.batch.clone() } let (x, y) = self.drop?; let k = self.hits.iter().find_map(|(r, h)| match h { Hit::Card(i) if r.contains(kurbo::Point::new(x, y)) => Some(*i), _ => None })?; self.line.tasks.get(k).map(|t| t.id.clone())
    }
    /// (looked up while the rows of the last drawing are still known)
    pub fn set_drop(&mut self, at: Option<(f64, f64)>) { if self.drop != at { self.drop = at; self.aim = at.map(|_| self.drop_target()); self.dirty = true; } }
    fn choose_batch(&mut self, i: usize) { let id = self.line.tasks[i].id.clone(); if self.batch.as_ref() != Some(&id) { self.blur(); self.batch = Some(id); self.chosen.clear(); } self.dirty = true; }
    fn start(&mut self, i: usize) {
        self.choose_batch(i); self.blur(); let t = &self.line.tasks[i]; if t.deliveries.is_empty() { return self.say("Tick what is to be made of these files first.", ToastKind::Notice) }
        if let Some(d) = t.deliveries.iter().find(|d| self.shelf.is_held(d)).cloned() { let b = t.id.clone(); return self.ask_to_allow(b, &d) }
        if t.folder.is_empty() { self.asks.push(Ask::ChooseFolder { batch: t.id.clone(), start: true }); return }
        self.settings.set_str(set::LAST, &serde_json::to_string(&t.deliveries).expect("plain data")); self.settings.set_str(set::FOLDER, &t.folder.clone()); let _ = self.settings.save_if_dirty();
        let files = &self.files; self.line.edit(i, |t| files.plan(t)); self.line.start_batch(i); self.dirty = true;
    }
    /// Outputs that were made are made once more, as new versions. The files are read afresh: they may have been made anew.
    fn again(&mut self, i: usize, which: impl Fn(&mt_task::task::Output) -> bool) {
        if self.line.tasks[i].started { return } let t = &self.line.tasks[i]; let files: HashSet<String> = t.outputs.iter().filter(|o| which(o)).filter_map(|o| t.item(&o.item)).map(|x| x.path.clone()).collect(); if files.is_empty() { return } self.close();
        for p in &files { self.files.looks.remove(p); self.look_at(p); } self.line.edit(i, |t| t.again_for(which)); self.start(i);
    }
    fn item_act(&mut self, a: Act) {
        let Some(i) = self.at() else { return };
        match a {
            Act::BatchAgain => self.again(i, |_| true), Act::BatchRemove => self.remove_batch(i), Act::FileAgain => { let c = self.chosen.clone(); self.again(i, move |o| c.contains(&o.item)); } Act::OutAgain(j) => { let id = self.line.tasks[i].outputs[j].id.clone(); self.again(i, move |o| o.id == id); }
            Act::BatchCopy => { let t = self.line.tasks[i].another(); let id = t.id.clone(); self.line.add_after(i, t); self.close(); self.chosen.clear(); self.batch = Some(id); }
            Act::FileTrim => if let Some(k) = self.chosen.last().and_then(|c| self.line.tasks[i].items.iter().position(|x| x.id == *c)) { self.open_file(i, k); }, Act::FileRemove => self.remove_files(), Act::OutReveal(j) => self.pressed(Hit::Reveal(i, j), Instant::now()), _ => {}
        }
        self.dirty = true;
    }
    /// The menu of what is under the pointer in the list.
    fn list_menu(&mut self, x: f64, y: f64) {
        let Some(h) = self.hits.iter().find(|(r, h)| matches!(h, Hit::Card(_) | Hit::File(..) | Hit::Out(..)) && r.contains(kurbo::Point::new(x, y))).map(|h| h.1) else { return }; let made = |o: &mt_task::task::Output| matches!(o.state, State::Done { .. } | State::Failed { .. }); let mut v = vec![];
        match h {
            Hit::Card(i) => { self.choose_batch(i); self.chosen.clear(); let t = &self.line.tasks[i]; if !t.started && t.outputs.iter().any(made) { v.push((Act::BatchAgain, "Run Again")); } v.extend([(Act::BatchCopy, "Duplicate"), (Act::BatchRemove, "Remove")]); }
            Hit::File(i, k) => { let id = self.line.tasks[i].items[k].id.clone(); if self.batch.as_ref() != Some(&self.line.tasks[i].id) || !self.chosen.contains(&id) { self.choose_batch(i); self.chosen = vec![id]; } let t = &self.line.tasks[i]; if !t.started { if t.outputs.iter().any(|o| made(o) && self.chosen.contains(&o.item)) { v.push((Act::FileAgain, "Run Again")); } if self.chosen.len() == 1 { v.push((Act::FileTrim, "Trim\u{2026}")); } } v.push((Act::FileRemove, "Remove from Batch")); }
            Hit::Out(i, j) => { self.choose_batch(i); let t = &self.line.tasks[i]; let o = &t.outputs[j]; if !t.started && made(o) { v.push((Act::OutAgain(j), "Run Again")); } if matches!(o.state, State::Done { .. }) { v.push((Act::OutReveal(j), if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Explorer" })); } }
            _ => {}
        }
        if !v.is_empty() { self.open_menu(v, x, y); }
    }
    pub fn set_folder(&mut self, p: PathBuf, batch: &str, start: bool) { self.settings.set_str(set::FOLDER, &p.to_string_lossy()); let _ = self.settings.save_if_dirty(); if let Some(i) = self.line.place(batch) { self.line.edit(i, |t| t.folder = p.to_string_lossy().into_owned()); if start { self.start(i); } } self.dirty = true; }
    fn remove_batch(&mut self, i: usize) { let id = self.line.tasks[i].id.clone(); self.line.remove(i); if self.batch.as_ref() == Some(&id) { self.close(); self.chosen.clear(); self.batch = self.line.tasks.get(i.min(self.line.tasks.len().saturating_sub(1))).map(|t| t.id.clone()); } self.dirty = true; }
    fn remove_files(&mut self) { let (Some(i), gone) = (self.at(), std::mem::take(&mut self.chosen)) else { return }; if gone.is_empty() { return } if self.line.tasks[i].items.iter().all(|x| gone.contains(&x.id)) { return self.remove_batch(i) } self.line.edit(i, |t| t.items.retain(|x| !gone.contains(&x.id))); self.dirty = true; }
    fn choose_file(&mut self, i: usize, k: usize) {
        self.choose_batch(i); let ids: Vec<String> = self.line.tasks[i].items.iter().map(|x| x.id.clone()).collect(); let id = ids[k].clone();
        if self.mods.cmd { if let Some(p) = self.chosen.iter().position(|c| *c == id) { self.chosen.remove(p); } else { self.chosen.push(id); } }
        else if self.mods.shift && let Some(a) = self.chosen.first().and_then(|f| ids.iter().position(|x| x == f)) { let first = ids[a].clone(); self.chosen = ids[a.min(k)..=a.max(k)].iter().filter(|x| **x != first).cloned().collect(); self.chosen.insert(0, first); }
        else { self.chosen = vec![id]; }
    }
    fn open_file(&mut self, i: usize, k: usize) { self.choose_batch(i); let id = self.line.tasks[i].items[k].id.clone(); self.chosen = vec![id.clone()]; self.open = Some(id); self.dirty = true; }
    /// The file before or after the open one.
    fn neighbour(&mut self, by: i64) { let (Some(i), Some(o)) = (self.at(), self.open.clone()) else { return }; let n = self.line.tasks[i].items.len() as i64; if let Some(k) = self.line.tasks[i].items.iter().position(|x| x.id == o) { self.open_file(i, (k as i64 + by).rem_euclid(n) as usize); } }
    pub fn close(&mut self) { if self.open.take().is_some() { self.play = None; self.presenter.engine.clear_picture(); self.trouble = None; self.dirty = true; } }

    // ---- color ----------------------------------------------------------------------------------------------------------
    /// The files a color is chosen for: the chosen ones, else all of the batch.
    fn tinted(&self) -> Vec<&Item> { let Some(t) = self.task() else { return vec![] }; t.items.iter().filter(|i| self.chosen.is_empty() || self.chosen.contains(&i.id)).collect() }
    /// A color for the chosen files, or for the whole batch and what is added to it later. What was made is made again at the next Start.
    pub fn set_color(&mut self, look: Option<Tint>) {
        let Some(i) = self.at() else { return self.say("Add files first: a color is set on files.", ToastKind::Notice) }; if self.locked() { return self.say("This batch is running. Stop it to change a color.", ToastKind::Notice) }
        let of = (!self.chosen.is_empty()).then(|| self.chosen.clone()); let files = &self.files; self.line.edit(i, |t| { t.set_color(of.as_deref(), look); files.plan(t); }); self.tint_bad = None; self.dirty = true;
    }
    /// The picker's rows for the files it speaks for.
    fn sync_color(&mut self) {
        if self.color.is_open() { return } let of = self.tinted(); let first = of.first().map(|i| i.color.clone()); let mixed = of.iter().any(|i| Some(&i.color) != first.as_ref()); let now = first.flatten();
        let mut rows = vec![]; if mixed { rows.push((Shade::Mixed, "Different colors".to_string())); } rows.push((Shade::AsItIs, "As it is".into())); for (k, l) in self.looks.iter().enumerate() { rows.push((Shade::Known(k), l.name.clone())); }
        let at = if mixed { 0 } else { match &now { None => rows.iter().position(|r| r.0 == Shade::AsItIs).unwrap_or(0), Some(n) => match self.looks.iter().position(|l| mt_encode::color::key(l) == mt_encode::color::key(n)) { Some(k) => rows.iter().position(|r| r.0 == Shade::Known(k)).unwrap_or(0), None => { rows.push((Shade::Own, n.name.clone())); rows.len() - 1 } } } };
        rows.push((Shade::Lut, "LUT\u{2026}".into())); self.color.options = rows.iter().map(|r| r.1.clone()).collect(); self.color.selected = at; self.shades = rows.into_iter().map(|r| r.0).collect(); self.color.enabled = !self.locked();
    }
    fn pick_color(&mut self, row: usize) { match self.shades.get(row).cloned() { Some(Shade::AsItIs) => self.set_color(None), Some(Shade::Known(k)) => { let l = self.looks[k].clone(); self.set_color(Some(l)); } Some(Shade::Lut) => self.asks.push(Ask::ChooseLut), _ => {} } self.dirty = true; }
    /// The player shows the open file's color: in Source always, in Result where the delivery applies it. The pass is set up
    /// beside the window (OCIO's shader takes a moment), and the picture keeps the one before until it is there.
    fn sync_tint(&mut self) {
        let want = self.item().and_then(|i| { let l = i.color.as_ref()?; (self.view == View::Source || task::colors(i, &self.delivery(self.shown))).then(|| l.clone()) }).filter(|_| self.play.is_some()); let key = want.as_ref().map(mt_encode::color::key);
        if let Some((k, rx)) = self.tinting.take() { match rx.try_recv() {
            Ok(Ok(p)) => { if Some(&k) == key.as_ref() { let p: Box<dyn min_present::ColorPass> = p; self.presenter.engine.set_color_pass(Some(p)); self.tint = Some(k); if let Some(p) = self.play.as_mut() { p.t.idle_refresh(); } } self.dirty = true; }
            Ok(Err(e)) => { self.tint_bad = Some(k); self.say(&e, ToastKind::Negative); } Err(mpsc::TryRecvError::Empty) => self.tinting = Some((k, rx)), Err(_) => {} } }
        if key == self.tint { return }
        match (want, key) {
            (Some(l), Some(k)) => { if self.tinting.as_ref().is_some_and(|t| t.0 == k) || self.tint_bad.as_ref() == Some(&k) { return } let (tx, rx) = mpsc::channel(); let (d, q, wake) = (self.presenter.engine.device.clone(), self.presenter.engine.queue.clone(), self.wake.clone()); self.tinting = Some((k, rx));
                std::thread::spawn(move || { let r = mt_encode::color::of(&l).and_then(|c| mt_encode::color::pass(&d, &q, &c)); let _ = tx.send(r); wake(); }); }
            _ => { self.presenter.engine.set_color_pass(None); self.tint = None; self.dirty = true; }
        }
    }

    // ---- the Color drawer: QCView's, for the open file ----------------------------------------------------------------
    fn refresh_colors(&mut self) { self.presets = mt_encode::color::presets(&self.colors, qcview().as_deref()); self.looks = self.presets.iter().map(mt_encode::color::look_of).collect(); }
    /// What the drawer shows of the open file. A file without a color shows Rec.709 video, switched off; a LUT alone has no chain to show.
    fn color_view(&self) -> Option<drawer::View> {
        let i = self.item()?; let lut = i.color.as_ref().filter(|l| l.chain.get("engine").and_then(|v| v.as_str()) == Some("lut")); let chain = i.color.as_ref().filter(|_| lut.is_none()).and_then(|l| Stored::from_map(&l.chain));
        let on = chain.is_some(); let stored = chain.unwrap_or(Stored { chain: qcv_color::model::fallback_default().chain, preset: String::new() });
        let custom = on && self.presets.iter().find(|p| p.name == stored.preset).is_none_or(|p| p.stored.chain != stored.chain);
        let ocio = if let ClipChain::Ocio(o) = &stored.chain { mt_encode::color::config(&o.config).ok().map(|c| { let mut configs: Vec<(String, String)> = mt_encode::color::BUNDLED.iter().map(|(k, l)| (k.to_string(), l.to_string())).collect(); if !configs.iter().any(|(k, _)| *k == o.config) { configs.push((o.config.clone(), Path::new(&o.config).parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| o.config.clone()))); } drawer::OcioLists { configs, inputs: c.inputs(), looks: c.looks(), views: c.views() } }) } else { None };
        let target = match lut { Some(l) => format!("{}  \u{b7}  LUT {}", name_of(&i.path), l.name), None => name_of(&i.path).to_string() };
        Some(drawer::View { target, side: None, has_clip: true, own: true, stored, custom, on, presets: self.presets.clone(), file_peak: (0, 0.0), ocio, hdr_source: false, clip_warn: false, video: false, video_state: 0, lut_error: String::new(), export_ok: false })
    }
    /// A chain for the open file, under the name people will see beside it.
    fn write_chain(&mut self, mut st: Stored) {
        if let ClipChain::Ocio(o) = st.chain { st.chain = ClipChain::Ocio(mt_encode::color::fitted(o)); }
        let known = self.presets.iter().any(|p| p.name == st.preset && p.stored.chain == st.chain);
        let name = if known { st.preset.clone() } else { match &st.chain { ClipChain::Ocio(o) => format!("{} \u{2192} {}", o.input, o.view), ClipChain::MinColor(_) if st.preset.is_empty() => "Custom".into(), _ => format!("Custom (from {})", st.preset) } };
        self.set_color(Some(Tint { name, chain: st.to_map() }));
    }
    fn open_chain(&self) -> Option<Stored> { self.color_view().filter(|v| v.on).map(|v| v.stored) }
    fn color_cmd(&mut self, c: drawer::Cmd) {
        use drawer::Cmd as C; self.dirty = true;
        match c {
            C::Pick(st) | C::Edit(st) => self.write_chain(st),
            C::NewOcio => self.write_chain(Stored { chain: ClipChain::Ocio(OcioChain { config: mt_encode::color::BUNDLED[0].0.into(), input: String::new(), look: String::new(), view: String::new(), scene_lut: String::new(), ccc_id: String::new(), knee: qcv_color::Knee::default() }), preset: String::new() }),
            C::PickLut => self.asks.push(Ask::SceneLut), C::OpenConfig => self.asks.push(Ask::OcioConfig),
            C::SetOn(false) => self.set_color(None), C::SetOn(true) => { let p = self.presets.first().cloned(); if let Some(p) = p { self.write_chain(Stored { preset: p.name.clone(), ..p.stored }); } }
            // the open file's color for every file of the batch, and for those that come
            C::ApplyToAll => { let l = self.item().and_then(|i| i.color.clone()); let keep = std::mem::take(&mut self.chosen); self.set_color(l); self.chosen = keep; if !self.locked() { self.say("Every file in the batch has this color now.", ToastKind::Positive); } }
            C::SavePreset(name) => if let Some(st) = self.open_chain() { let name = self.colors.unique(&name); let name = if self.presets.iter().any(|p| p.name == name) { format!("{name} 2") } else { name }; self.colors.user.push(Preset { name: name.clone(), stored: Stored { chain: st.chain.clone(), preset: name.clone() }, builtin: false }); self.colors.save(); self.refresh_colors(); self.write_chain(Stored { chain: st.chain, preset: name }); },
            C::RenamePreset(old, new) => { if self.presets.iter().any(|p| p.name == new) { return } if !self.colors.user.iter().any(|p| p.name == old) { return self.say("This one was saved in QCView. It is renamed there.", ToastKind::Notice) } if let Some(p) = self.colors.user.iter_mut().find(|p| p.name == old) { p.name = new.clone(); p.stored.preset = new.clone(); } self.colors.save(); self.refresh_colors(); if let Some(st) = self.open_chain().filter(|s| s.preset == old) { self.write_chain(Stored { preset: new, ..st }); } }
            C::UpdatePreset(name) => { let Some(st) = self.open_chain() else { return }; match self.colors.user.iter_mut().find(|p| p.name == name) { Some(p) => { p.stored.chain = st.chain.clone(); self.colors.save(); self.refresh_colors(); if st.preset == name { self.write_chain(st); } } None => self.say("This one was saved in QCView. It is changed there.", ToastKind::Notice) } }
            C::DeletePreset(name) => { if self.colors.user.iter().any(|p| p.name == name) { self.colors.user.retain(|p| p.name != name); self.colors.save(); self.refresh_colors(); } else { self.say("This one was saved in QCView. It is deleted there.", ToastKind::Notice); } }
            C::Height(h) => { self.settings.set_int(set::DRAWER_HEIGHT, h.round() as i64); let _ = self.settings.save_if_dirty(); }
            C::Toggle | C::Tab => { self.drawer.toggle(Instant::now()); if std::env::var_os("MT_DEMO").is_none() { self.settings.set_bool(set::DRAWER, self.drawer.open); let _ = self.settings.save_if_dirty(); } }
            _ => {}
        }
    }
    /// What a dialog brought back for the open file's OCIO chain.
    pub fn set_scene_lut(&mut self, p: &str) { if let Some(Stored { chain: ClipChain::Ocio(o), preset }) = self.open_chain() { self.write_chain(Stored { chain: ClipChain::Ocio(OcioChain { scene_lut: p.into(), ccc_id: String::new(), ..o }), preset }); } }
    pub fn set_ocio_config(&mut self, p: &str) { if let Some(Stored { chain: ClipChain::Ocio(o), preset }) = self.open_chain() { if let Err(e) = mt_encode::color::config(p) { return self.say(&e, ToastKind::Negative) } self.write_chain(Stored { chain: ClipChain::Ocio(OcioChain { config: p.into(), ..o }), preset }); } }

    // ---- the player ----------------------------------------------------------------------------------------------------
    /// The player that the open file, the view and the delivery ask for.
    fn sync_player(&mut self) {
        let Some(item) = self.item().cloned() else { if self.open.is_some() { self.close(); } return }; let own = self.task().map_or(Pad::NONE, |t| t.own_tail);
        let Some(facts) = self.files.facts(&item.path) else { if self.play.as_ref().is_some_and(|p| p.shows.path != item.path) { self.play = None; self.presenter.engine.clear_picture(); } self.trouble = if let Some(Look::Failed(e)) = self.files.looks.get(&item.path) { Some(e.clone()) } else { None }; return };
        let outcome = if self.view == View::Result { match self.files.outcome(&item, &self.delivery(self.shown), own) { Ok(o) => Some(o), Err(e) => { if self.trouble.as_deref() != Some(&e) { self.trouble = Some(e); self.play = None; self.presenter.engine.clear_picture(); self.dirty = true; } return } } } else { None };
        let (trim, points) = (model::trim(&item, facts), model::points(&item, facts)); let want = Shows { path: item.path.clone(), view: self.view, delivery: if outcome.is_some() { self.shown } else { 0 }, black: outcome.as_ref().map_or((0, 0), |o| (o.lengths.head, o.lengths.tail)) };
        if let Some(p) = self.play.as_mut() && p.shows == want { if let Some(o) = &outcome { p.retrim(trim, o); } self.trouble = None; return }
        // the same file in the other view goes on where it was
        let old = self.play.take().filter(|p| p.shows.path == want.path).map(|p| (p.frame_of_file(), p.t.is_playing()));
        // a scripted run makes no sound, whatever was set
        let s = Sound { looping: self.settings.bool(set::LOOP), muted: self.settings.bool(set::MUTED) || std::env::var_os("MT_DEMO").is_some(), volume: self.settings.float(set::VOLUME) as f32 };
        let r = match &outcome { Some(o) => Play::result(want, trim, o, self.hw.clone(), &s), None => Play::source(want, trim, points, self.hw.clone(), &s) };
        match r {
            Ok(mut p) => { if let Some((at, playing)) = old { p.go_to(at); if playing { p.t.play(); } } self.clips.only_ends_of = p.program.clone(); self.clips.selected = None; self.scrub.fit(); self.play = Some(p); self.trouble = None; }
            Err(e) => { self.presenter.engine.clear_picture(); self.trouble = Some(format!("This file cannot be played: {e}.")); }
        }
        self.dirty = true;
    }
    /// The open file's new trim. What was made of the file is made again at the next Start.
    fn set_trim(&mut self, t: Trim) {
        let Some(item) = self.item().cloned() else { return }; let Some(f) = self.files.facts(&item.path) else { return }; let (n, p) = (model::cut(t, f), model::points(&item, f)); if n == item.trim { return }
        if self.locked() { self.say("This batch is running. Stop it to change a trim.", ToastKind::Notice); if let Some(x) = self.play.as_mut() { x.t.set_in_out_points(p.0 as i32, p.1 as i32); } return }
        let Some(i) = self.at() else { return }; let files = &self.files; self.line.edit(i, |t| { if let Some(x) = t.items.iter_mut().find(|x| x.id == item.id) { x.trim = n; } t.again_for(|o| o.item == item.id); files.plan(t); }); self.dirty = true;
    }
    fn act(&mut self, a: Action) {
        if a == Action::ToggleFullscreen { self.asks.push(Ask::Fullscreen); return }
        if matches!(a, Action::Screenshot | Action::ScreenshotToClipboard | Action::CycleBackground | Action::AnnotationUndo | Action::AnnotationRedo) { return }
        let Some((now, whole)) = self.item().and_then(|i| { let f = self.files.facts(&i.path)?; Some((model::trim(i, f), f.source.frames)) }) else { return }; let Some(p) = self.play.as_mut() else { return };
        match (a, p.shows.view) {
            // in Result the points are the program's ends: the frame under the playhead becomes the first or the last
            (Action::SetInPoint | Action::SetOutPoint | Action::ClearInOut, View::Result) => { let n = p.frame_of_file(); self.set_trim(match a { Action::SetInPoint => Trim { first: n, end: now.end }, Action::SetOutPoint => Trim { first: now.first, end: n + 1 }, _ => Trim { first: 0, end: whole } }) }
            _ => { p.act(a); if matches!(a, Action::SetInPoint | Action::SetOutPoint | Action::ClearInOut) { let (a, b) = p.points(); self.set_trim(Trim { first: a.unwrap_or(0), end: b.map_or(whole, |l| l + 1) }); } }
        }
        if let Some(p) = self.play.as_ref() && std::env::var_os("MT_DEMO").is_none() { let (l, m, v) = (p.t.loop_enabled(), p.t.audio.is_muted(), p.t.audio.volume() as f64); self.settings.set_bool(set::LOOP, l); self.settings.set_bool(set::MUTED, m); self.settings.set_float(set::VOLUME, v); let _ = self.settings.save_if_dirty(); }
        self.dirty = true;
    }
    fn state(&self) -> ScrubState { let Some(p) = &self.play else { return Default::default() }; let t = &p.t; ScrubState { frames: t.frame_count(), fps: t.rate().as_f64(), current: t.current_frame(), in_point: t.in_point(), out_point: t.out_point(), playing: t.is_playing(), scrubbing: t.is_scrubbing(), cached: None } }
    pub fn set_view(&mut self, v: View) { if self.view != v { self.view = v; self.dirty = true; } }

    // ---- the deliveries ------------------------------------------------------------------------------------------------
    fn is_on(&self, k: usize) -> bool { self.task().is_some_and(|t| t.delivery(&self.shelf.list[k].id).is_some()) }
    /// A delivery as the chosen batch has it, else as it is on the shelf.
    fn delivery(&self, k: usize) -> Delivery { let d = &self.shelf.list[k]; self.task().and_then(|t| t.delivery(&d.id).or_else(|| self.aside.get(&(t.id.clone(), d.id.clone())))).unwrap_or(d).clone() }
    /// The presets a person sees for the chosen batch, by their places.
    fn seen(&self) -> Vec<usize> { (0..self.shelf.list.len()).filter(|&k| self.shelf.is_listed(&self.shelf.list[k].id) || self.is_on(k)).collect() }
    fn settle_shelf(&mut self) { let id = self.shelf.list.get(self.shown).map(|d| d.id.clone()); self.shelf.settle(&self.line.tasks); self.shown = id.and_then(|i| self.shelf.place(&i)).unwrap_or(0); let seen = self.seen(); if !seen.contains(&self.shown) { self.shown = seen.first().copied().unwrap_or(0); } }
    fn told(&mut self, r: Result<(), String>) { if let Err(e) = r { self.say(&e, ToastKind::Negative); } }
    fn edit(&mut self, k: usize) { self.show_delivery(k); let d = self.delivery(k); let own = self.task().map_or(Pad::NONE, |t| t.own_tail); self.editor = Some(Editor::new(&d, self.shelf.is_own(&d.id), self.shelf.is_held(&d), self.rate().unwrap_or(Rate::new(24, 1)), own, self.wake.clone())); }
    /// What the editor holds becomes a preset, and the chosen batch's, if it made the one that was edited.
    fn save_preset(&mut self, new: bool) {
        let Some(e) = &self.editor else { return }; let (from, d) = (e.from.id.clone(), match e.draft() { Ok(d) => d, Err(w) => return self.say(&w, ToastKind::Negative) });
        let d = match if new { self.shelf.another(&d, &d.name) } else { self.shelf.put(&d).map(|_| d) } { Ok(d) => d, Err(w) => return self.say(&w, ToastKind::Negative) }; self.editor = None; self.aside.retain(|k, _| k.1 != d.id);
        // the next batch takes those used last: as they are now
        if !new { let mut l: Vec<Delivery> = serde_json::from_str(&self.settings.string(set::LAST)).unwrap_or_default(); if let Some(x) = l.iter_mut().find(|x| x.id == d.id) { *x = d.clone(); self.settings.set_str(set::LAST, &serde_json::to_string(&l).expect("plain data")); let _ = self.settings.save_if_dirty(); } }
        if let Some(i) = self.at() && self.line.tasks[i].delivery(&from).is_some() { if self.locked() { self.say("Saved. The batch that is running keeps the settings it has.", ToastKind::Positive); } else { let files = &self.files; let n = d.clone(); self.line.edit(i, |t| { if new { if let Some(x) = t.deliveries.iter_mut().find(|x| x.id == from) { *x = n; } t.settle(); } else { t.set_delivery(n); } files.plan(t); }); } }
        if let Some(k) = self.shelf.place(&d.id) { self.shown = k; self.find = true; } self.settle_shelf(); self.dirty = true;
    }
    fn import_files(&mut self, paths: &[String]) { for p in paths { match std::fs::read_to_string(p) { Ok(t) => self.arriving.push(t), Err(e) => self.say(&format!("{}: {e}", name_of(p)), ToastKind::Negative) } } self.take_in(None); }
    /// The next preset that arrived.
    fn take_in(&mut self, mut answer: Option<Import>) {
        while !self.arriving.is_empty() && self.modal.is_none() { let t = self.arriving.remove(0); match self.shelf.import(&t, answer.take()) {
            Ok(Imported::Took(id)) => { if let Some(k) = self.shelf.place(&id) { self.shown = k; self.find = true; let d = self.shelf.list[k].clone(); self.say(&if self.shelf.is_held(&d) { format!("\u{201c}{}\u{201d} was added. You will be asked before it runs FFmpeg.", d.name) } else { format!("\u{201c}{}\u{201d} was added.", d.name) }, ToastKind::Positive); } }
            Ok(Imported::Ask(d)) => { self.modal = Some((Modal::Import(t), Dialog::new(&format!("\u{201c}{}\u{201d} is here already", d.name), "It has other settings than the one that was sent.", vec![("Cancel", Variant::Secondary), ("Keep Both", Variant::Secondary), ("Replace", Variant::Primary)]))); }
            Err(e) => self.say(&e, ToastKind::Negative) } } if let Some((_, d)) = self.modal.as_mut() { d.show(); } self.dirty = true;
    }
    fn ask_to_allow(&mut self, batch: String, d: &Delivery) {
        let Codec::Command { lines, extension } = &d.encode else { return }; let cut: String = lines.chars().take(900).collect(); let more = if cut.len() < lines.len() { "\u{2026}\n\nThere is more of it: read all of it with Edit." } else { "" };
        let mut q = Dialog::new(&format!("Allow \u{201c}{}\u{201d} to run FFmpeg?", d.name), &format!("Somebody else wrote this preset. Its settings can name other files on this computer, to read or to write over.\n\n{cut}{more}\n\nFile type: {extension}"), vec![("Don\u{2019}t Allow", Variant::Secondary), ("Allow", Variant::Primary)]); q.show(); self.modal = Some((Modal::Allow { batch, preset: d.id.clone() }, q)); self.dirty = true;
    }
    fn answered(&mut self, button: usize) {
        let Some((m, _)) = self.modal.take() else { return }; self.dirty = true;
        match (m, button) { (Modal::Import(t), 1) => { self.arriving.insert(0, t); self.take_in(Some(Import::KeepBoth)); } (Modal::Import(t), 2) => { self.arriving.insert(0, t); self.take_in(Some(Import::Replace)); } (Modal::Import(_), _) => self.take_in(None),
            (Modal::Allow { batch, preset }, 1) => { let r = self.shelf.allow(&preset); self.told(r); if let Some(i) = self.line.place(&batch) { self.start(i); } } (Modal::Delete(id), 1) => { let r = self.shelf.delete(&id); self.told(r); self.settle_shelf(); } _ => {} }
    }
    fn open_menu(&mut self, items: Vec<(Act, &str)>, x: f64, y: f64) { let z = self.window.surface_size(); let s = self.scale(); self.acts = items.iter().map(|i| i.0).collect(); self.menu.open_at(items.iter().map(|i| MenuItem::action(i.1, true)).collect(), &mut self.fonts, x, y, Rect::new(0.0, 0.0, z.width as f64, z.height as f64), s); self.dirty = true; }
    fn preset_act(&mut self, a: Act) {
        if matches!(a, Act::BatchAgain | Act::BatchCopy | Act::BatchRemove | Act::FileAgain | Act::FileTrim | Act::FileRemove | Act::OutAgain(_) | Act::OutReveal(_)) { return self.item_act(a) }
        let k = self.shown; let Some(d) = self.shelf.list.get(k).map(|_| self.delivery(k)) else { return };
        match a {
            Act::New => { let d = Delivery { id: "builtin-new".into(), name: self.shelf.free_name("New Preset"), ..self.shelf.list.iter().find(|d| d.id == "builtin-h264").cloned().expect("it comes with the application") }; self.blur(); let own = self.task().map_or(Pad::NONE, |t| t.own_tail); self.editor = Some(Editor::new(&d, false, false, self.rate().unwrap_or(Rate::new(24, 1)), own, self.wake.clone())); }
            Act::Import => self.asks.push(Ask::ImportPreset), Act::ShowAll => { let r = self.shelf.show_all(); self.told(r); } Act::Edit => self.edit(k), Act::Duplicate => match self.shelf.another(&d, &d.name) { Ok(n) => { if let Some(k) = self.shelf.place(&n.id) { self.edit(k); } } Err(e) => self.say(&e, ToastKind::Negative) },
            Act::Export => self.asks.push(Ask::ExportPreset { name: format!("{}.{}", mt_task::name::clean(&d.name), shelf::ENDING), text: d.to_json() }), Act::Hide => { let r = self.shelf.hide(&d.id); self.told(r); self.settle_shelf(); }
            Act::Delete => { let mut q = Dialog::new(&format!("Delete \u{201c}{}\u{201d}?", d.name), "Batches that use it keep their copy of it.", vec![("Cancel", Variant::Secondary), ("Delete", Variant::Negative)]); q.show(); self.modal = Some((Modal::Delete(d.id), q)); } _ => {}
        }
        self.dirty = true;
    }
    pub fn import(&mut self, paths: Vec<String>) { self.import_files(&paths); }
    fn tick(&mut self, k: usize) {
        let Some(i) = self.at() else { return }; if self.locked() { return self.say("This batch is running. Stop it to change what is made.", ToastKind::Notice) } let (d, on) = (self.delivery(k), self.is_on(k)); let key = (self.line.tasks[i].id.clone(), d.id.clone()); if on { self.aside.insert(key, d.clone()); } else { self.aside.remove(&key); } let order: Vec<String> = self.shelf.list.iter().map(|d| d.id.clone()).collect(); let files = &self.files;
        self.line.edit(i, |t| { if on { t.deliveries.retain(|x| x.id != d.id); } else { t.deliveries.push(d); t.deliveries.sort_by_key(|x| order.iter().position(|o| *o == x.id)); } t.settle(); files.plan(t); }); self.dirty = true;
    }
    fn change(&mut self, f: impl FnOnce(&mut Delivery)) { let mut d = self.delivery(self.shown); f(&mut d); if self.is_on(self.shown) { let i = self.at().expect("a batch is chosen"); let files = &self.files; self.line.edit(i, |t| { t.set_delivery(d); files.plan(t); }); } else if let Some(b) = self.batch.clone() { self.aside.insert((b, d.id.clone()), d); } self.dirty = true; }
    fn show_delivery(&mut self, k: usize) { self.blur(); self.shown = k; self.sync_fields(); self.dirty = true; }
    fn rate(&self) -> Option<Rate> { let t = self.task()?; let i = self.item().or(t.items.first())?; self.files.facts(&i.path).map(|f| f.source.rate) }
    /// The settings of the delivery shown, into their controls.
    fn sync_fields(&mut self) {
        let d = self.delivery(self.shown); let r = self.rate().unwrap_or(Rate::new(24, 1)); let own = self.task().map_or(Pad::NONE, |t| t.own_tail); self.sound.selected = SOUNDS.iter().position(|s| s.0 == d.sound).unwrap_or(0);
        self.head.set(d.head.frames(r)); self.tail.set(d.tail.unwrap_or(own).frames(r)); if self.dither.on != d.dither { self.dither = Switch::new(d.dither); } if self.apply.on != d.color { self.apply = Switch::new(d.color); } let free = !self.locked() && !d.is_whole_command(); self.sound.enabled = free; self.head.enabled = free; self.tail.enabled = free;
    }
    fn set_black(&mut self, head: Option<i64>, tail: Option<i64>) { self.change(|d| { if let Some(n) = head { d.head = Pad::Frames(n as u32); } if let Some(n) = tail { d.tail = Some(Pad::Frames(n as u32)); } }); }
    fn blur(&mut self) { let (a, b) = (self.head.blur(), self.tail.blur()); if a.is_some() || b.is_some() { self.set_black(a, b); } }

    // ---- input -----------------------------------------------------------------------------------------------------------
    fn pressed(&mut self, h: Hit, now: Instant) {
        match h {
            Hit::More => { let r = self.hits.iter().find(|x| x.1 == Hit::More).map_or(Rect::ZERO, |x| x.0); let mut v = vec![(Act::New, "New Preset\u{2026}"), (Act::Import, "Import\u{2026}")]; if self.shelf.any_hidden() { v.push((Act::ShowAll, "Show Hidden Presets")); } self.open_menu(v, r.x0, r.y1 + 4.0); } Hit::Edit(k) => self.edit(k),
            Hit::Tick(k) => self.tick(k), Hit::Show(k) => self.show_delivery(k), Hit::Card(i) => { self.choose_batch(i); self.chosen.clear(); } Hit::Fold(i) => { self.choose_batch(i); let id = self.line.tasks[i].id.clone(); if !self.folded.remove(&id) { self.folded.insert(id); } }
            Hit::Out(i, _) => self.choose_batch(i), Hit::Again(i) => { self.choose_batch(i); self.again(i, |_| true); }
            Hit::Start(i) => self.start(i), Hit::Stop(i) => { self.choose_batch(i); self.line.stop(i) } Hit::Remove(i) => self.remove_batch(i), Hit::Clear => { self.line.clear_finished(); if self.at().is_none() { self.batch = self.line.tasks.first().map(|t| t.id.clone()); } }
            Hit::Folder(i) => { let f = self.line.tasks[i].folder.clone(); if Path::new(&f).is_dir() { let _ = std::process::Command::new(if cfg!(target_os = "macos") { "/usr/bin/open" } else { "explorer" }).arg(&f).spawn(); } else { self.say("The folder is not there any more.", ToastKind::Notice); } }
            Hit::File(i, k) => { let id = self.line.tasks[i].items[k].id.clone(); if self.last_click.take().is_some_and(|(l, at)| l == id && now.duration_since(at).as_millis() < 400) { self.open_file(i, k); } else { self.choose_file(i, k); self.last_click = Some((id, now)); } }
            Hit::Unfold(i, k) => { let id = self.line.tasks[i].items[k].id.clone(); if !self.unfolded.remove(&id) { self.unfolded.insert(id); } } Hit::Trim(i, k) => self.open_file(i, k),
            Hit::Reveal(i, j) => if let State::Done { file, .. } = &self.line.tasks[i].outputs[j].state { if Path::new(file).exists() { reveal(file); } else { self.say("The file is not there any more.", ToastKind::Notice); } },
        }
        self.hover = None; self.dirty = true;
    }
    pub fn pointer_event(&mut self, e: &Event) {
        let now = Instant::now(); let s = self.scale(); if let Some(p) = e.pos() { self.pointer = p; } self.dirty = true; let primary = matches!(e, Event::Down { button: min_ui::Button::Primary, .. });
        let size = self.window.surface_size(); let bounds = Rect::new(0.0, 0.0, size.width as f64, size.height as f64); self.toast.event(e);
        if self.fullscreen { if primary { self.act(Action::TogglePlayback); } return }
        if let Some((_, d)) = self.modal.as_mut() { d.pointer(e, &mut self.fonts); if let (Some(b), _) = d.event(e, now) { self.answered(b); } return }
        if self.menu.is_open() { if let (Some(i), _, _) = self.menu.event(e) { self.menu.close(); let a = self.acts.get(i).copied().unwrap_or(Act::Nothing); self.preset_act(a); } return }
        // the editor has the panel, and the pointer while one of its menus is open
        let right = self.batch.is_some() && e.pos().is_some_and(|(x, _)| x >= self.area.x1);
        if let Some(ed) = self.editor.as_mut() { match ed.event(e, now, &mut self.fonts, bounds, s) { Out::None => {} Out::Cancel => self.editor = None, Out::Save => self.save_preset(false), Out::SaveNew => self.save_preset(true) } if self.editor.as_ref().is_none_or(|e| e.has_menu()) || right && !matches!(e, Event::Move { .. } | Event::Up { .. }) { self.hover = None; return } }
        // an open menu has the pointer to itself
        if self.sound.is_open() { let (c, _, _) = self.sound.event(e, now, &mut self.fonts, bounds, s); if let Some(i) = c { self.change(|d| d.sound = SOUNDS[i].0); } return }
        // the drawer: its menu and the name being typed have the pointer to themselves; a press elsewhere takes a typed number
        if self.open.is_some() && !self.scrub.is_pressed() && !self.bar.is_pressed() && !self.clips.is_pressed() {
            let mut cmds = vec![]; if matches!(e, Event::Down { .. }) && self.drawer.has_focus() && !e.pos().is_some_and(|(x, y)| self.drawer.rect.contains(kurbo::Point::new(x, y))) { cmds.extend(self.drawer.blur()); }
            let modal = self.drawer.is_modal(); let (c, _, used) = self.drawer.event(e, now, &mut self.fonts, bounds); cmds.extend(c); for c in cmds { self.color_cmd(c); } if used || modal { self.hover = None; return }
        }
        if self.color.is_open() { let (c, _, _) = self.color.event(e, now, &mut self.fonts, bounds, s); if let Some(i) = c { self.pick_color(i); } return }
        if let Event::Down { x, y, .. } = *e && !self.head.hit(x, y) && !self.tail.hit(x, y) { self.blur(); }
        // what holds the pointer keeps it: a drag over another panel is still that drag
        let grabbed = self.scrub.is_pressed() || self.scrub.is_panning() || self.bar.is_pressed() || self.clips.is_pressed();
        if !grabbed {
            if self.open.is_none() { if self.list.event(e, now).1 { return } if let Event::Down { x, y, button: min_ui::Button::Secondary } = *e && self.area.contains(kurbo::Point::new(x, y)) { return self.list_menu(x, y) } }
            if self.open.is_some() {
                if self.back.event(e, now) == Response::Clicked { return self.close() } if self.prev.event(e, now) == Response::Clicked { return self.neighbour(-1) } if self.next.event(e, now) == Response::Clicked { return self.neighbour(1) }
                for (i, v) in [View::Source, View::Result].into_iter().enumerate() { if self.views[i].event(e, now) == Response::Clicked { self.set_view(v); } }
                if self.tone.event(e, now) == Response::Clicked { return self.color_cmd(drawer::Cmd::Toggle) }
                if self.same.event(e, now).0 && let (Some(i), Some(o)) = (self.at(), self.open.clone()) { let mut short = vec![]; let files = &self.files; self.line.edit(i, |t| { short = files.trim_like(t, &o); files.plan(t); }); if short.is_empty() { self.say("Every file in the batch has this trim now.", ToastKind::Positive); } else { self.say(&format!("Too short for this trim, left as they were: {}", short.join(", ")), ToastKind::Notice); } }
            } else if self.add.event(e, now).0 { self.asks.push(Ask::AddFiles); return } else if self.add_folder.event(e, now).0 { self.asks.push(Ask::AddFolder); return }
            if self.batch.is_some() && self.editor.is_none() {
                if self.rows.event(e, now).1 { return }
                if let Event::Down { x, y, button: min_ui::Button::Secondary } = *e && let Some(k) = self.hits.iter().find_map(|(r, h)| match h { Hit::Show(k) if r.contains(kurbo::Point::new(x, y)) => Some(*k), _ => None }) { self.show_delivery(k); let id = self.shelf.list[k].id.clone(); let mut v = vec![(Act::Edit, "Edit\u{2026}"), (Act::Duplicate, "Duplicate\u{2026}"), (Act::Export, "Export\u{2026}")]; if self.shelf.is_own(&id) { v.push((Act::Delete, "Delete\u{2026}")); } else if self.shelf.is_listed(&id) { v.push((Act::Hide, "Hide")); } return self.open_menu(v, x, y) }
                if self.choose.event(e, now).0 && let Some(b) = self.batch.clone() { self.asks.push(Ask::ChooseFolder { batch: b, start: false }); return }
                let (c, _, _) = self.sound.event(e, now, &mut self.fonts, bounds, s); if let Some(i) = c { self.change(|d| d.sound = SOUNDS[i].0); }
                let (h, _) = self.head.event(e, &mut self.fonts); let (l, _) = self.tail.event(e, &mut self.fonts); if h.is_some() || l.is_some() { self.set_black(h, l); } if self.dither.enabled && let (Some(on), _) = self.dither.event(e, now) { self.change(|d| d.dither = on); } if self.apply.enabled && let (Some(on), _) = self.apply.event(e, now) { self.change(|d| d.color = on); }
                let (c, _, _) = self.color.event(e, now, &mut self.fonts, bounds, s); if let Some(i) = c { self.pick_color(i); } if self.color.is_open() { return }
            }
            self.hover = e.pos().and_then(|(x, y)| self.hits.iter().find(|h| h.0.contains(kurbo::Point::new(x, y))).map(|h| h.1)); if primary && let Some(h) = self.hover { return self.pressed(h, now) }
            if let Event::Down { x, y, button: min_ui::Button::Primary } = *e { let p = kurbo::Point::new(x, y); if self.open.is_some() { if self.viewport.contains(p) { self.act(Action::TogglePlayback); } } else if self.line.tasks.is_empty() && self.area.contains(p) { self.asks.push(Ask::AddFiles); } }
        }
        if self.open.is_none() { return self.point_at(None) }
        self.bar.set_shift(self.mods.shift); let (cmds, _) = self.bar.event(e, now); for c in cmds { match c { Cmd::Act(a) => self.act(a), Cmd::Volume(v) => { if let Some(p) = self.play.as_mut() { p.t.audio.set_volume(v); } self.settings.set_float(set::VOLUME, v as f64); let _ = self.settings.save_if_dirty(); } _ => {} } }
        if self.play.is_none() { return self.point_at(None) }
        let st = self.state();
        match *e { Event::Down { x, y, button: min_ui::Button::Middle } if self.scrub.hit(x, y) || self.clips.hit(x, y) => { self.scrub.begin_pan(x); return } Event::Move { x, .. } if self.scrub.is_panning() => { self.scrub.pan_to(x, &st); return } Event::Up { button: min_ui::Button::Middle, .. } => { self.scrub.end_pan(); return } _ => {} }
        if self.view == View::Result && !self.scrub.is_pressed() {
            let Some(tl) = self.play.as_ref().map(|p| p.t.timeline.clone()) else { return }; let (cmds, _) = self.clips.event(e, now, false, &tl, &self.scrub, &st, s);
            if matches!(e, Event::Move { .. }) && let Some((clip, src)) = self.clips.edit_preview(&tl, &self.scrub, &st, s) && let Some(p) = self.play.as_mut() { let last_kept = self.clips.hover_zone() == Some(Zone::Tail); p.t.edit_preview(&clip, if last_kept { src - 1 } else { src }); }   // at the end: the last frame that stays
            for c in cmds { self.clip_cmd(c); }
            let zone = self.clips.hover_zone(); self.point_at(match zone { Some(Zone::Head | Zone::Tail) => Some(CursorIcon::ColResize), _ => None }); if self.clips.is_pressed() { return }
        } else { self.point_at(None); }
        let (cmds, _) = self.scrub.event(e, now, &st, s); if let Some(p) = self.play.as_mut() { for c in cmds { match c { ScrubCmd::Begin => p.t.begin_scrub(), ScrubCmd::To(f) | ScrubCmd::Note(f) => p.t.scrub_to_frame(f), ScrubCmd::End => p.t.end_scrub() } } }
    }
    fn point_at(&mut self, c: Option<CursorIcon>) { let c = c.unwrap_or(CursorIcon::Default); if c != self.cursor { self.cursor = c; self.window.set_cursor(Cursor::Icon(c)); } }
    fn clip_cmd(&mut self, c: BarCmd) {
        let Some(now) = self.item().and_then(|i| Some(model::trim(i, self.files.facts(&i.path)?))) else { return };
        match c { BarCmd::TrimHead { new_source_in, .. } => self.set_trim(Trim { first: new_source_in, ..now }), BarCmd::TrimTail { new_source_out, .. } => self.set_trim(Trim { end: new_source_out, ..now }), BarCmd::Seek(n) => if let Some(p) = self.play.as_mut() { p.t.seek_to_frame(n as i32); }, _ => {} }
        if let Some(p) = self.play.as_mut() { p.t.end_edit_preview(); }
    }
    pub fn wheel(&mut self, dy: f64) { let now = Instant::now(); let (x, y) = self.pointer; self.dirty = true; if self.modal.is_some() || self.menu.is_open() { return } if self.color.is_open() { self.color.wheel(-dy); return } if self.open.is_some() && self.drawer.rect.contains(kurbo::Point::new(x, y)) { if self.alt || self.mods.shift { self.drawer.hwheel(x, y, -dy); } else { self.drawer.wheel(x, y, -dy); } return } if x >= self.area.x1 { if let Some(e) = self.editor.as_mut() { e.wheel(x, y, dy, &mut self.fonts, now); } else if self.rows_at.contains(kurbo::Point::new(x, y)) { self.rows.wheel(-dy, now); } return } if self.open.is_none() { if self.area.contains(kurbo::Point::new(x, y)) { self.list.wheel(-dy, now); } } else if self.scrub.hit(x, y) || self.clips.hit(x, y) { let st = self.state(); let (s, pan) = (self.scale(), self.alt); self.scrub.wheel(x, dy, pan, &st, s); } }
    /// `raw`: the key as the transport's table takes it; keys are told both when they go down and when they come up.
    pub fn key(&mut self, k: &KeyEvent, raw: Option<qcv_player::Key>, down: bool, repeat: bool) {
        use min_ui::{Key, Named}; self.dirty = true;
        if self.modal.is_some() { if down { match &k.key { Key::Named(Named::Escape) => self.answered(0), Key::Named(Named::Enter) if !repeat && !matches!(self.modal, Some((Modal::Allow { .. }, _))) => { let n = self.modal.as_ref().map_or(0, |m| m.1.buttons.len() - 1); self.answered(n); } _ => {} } } return }
        if self.menu.is_open() { if down && k.key == Key::Named(Named::Escape) { self.menu.close(); } return }
        if let Some(e) = self.editor.as_mut() && (e.is_typed_in() || e.has_menu() || down && (matches!(k.key, Key::Named(Named::Escape | Named::Tab)) || k.cmd && k.key == Key::Char("s".into()))) {
            if !down { return } if k.cmd && let Key::Char(c) = &k.key { match c.to_lowercase().as_str() { "c" | "x" => { if let Some(t) = e.copy(c.eq_ignore_ascii_case("x"), &mut self.fonts) { crate::clipboard::set(&t); } return } "v" => { if let Some(t) = crate::clipboard::get() { e.paste(&t, &mut self.fonts); } return } _ => {} } }
            return match e.key(k, &mut self.fonts) { Out::None => {} Out::Cancel => self.editor = None, Out::Save => self.save_preset(false), Out::SaveNew => self.save_preset(true) }
        }
        if self.open.is_some() && (self.drawer.has_focus() || self.drawer.is_modal()) {
            if !down { return } if k.cmd && let Key::Char(c) = &k.key { match c.to_lowercase().as_str() { "c" | "x" => { if let Some(t) = self.drawer.copy(c.eq_ignore_ascii_case("x"), &mut self.fonts) { crate::clipboard::set(&t); } return } "v" => { if let Some(t) = crate::clipboard::get() { self.drawer.paste(&t, &mut self.fonts); } return } _ => {} } }
            let (cmds, _) = self.drawer.key(k, &mut self.fonts); for c in cmds { self.color_cmd(c); } return
        }
        if down && !repeat && k.cmd && self.open.is_some() && k.key == Key::Char("3".into()) { return self.color_cmd(drawer::Cmd::Toggle) }
        if down && (self.head.focused() || self.tail.focused()) {
            if k.cmd && let Key::Char(c) = &k.key { let f = if self.head.focused() { &mut self.head.field } else { &mut self.tail.field }; match c.to_lowercase().as_str() { "c" | "x" => { if let Some(t) = f.copy(c.eq_ignore_ascii_case("x"), &mut self.fonts) { crate::clipboard::set(&t); } return } "v" => { if let Some(t) = crate::clipboard::get() { f.paste(&t, &mut self.fonts); } return } "a" => { f.select_all(&mut self.fonts); return } _ => {} } }
            if self.head.focused() { if let Some(n) = self.head.key(k, &mut self.fonts) { self.set_black(Some(n), None); } } else if let Some(n) = self.tail.key(k, &mut self.fonts) { self.set_black(None, Some(n)); }
            return
        }
        if down && !repeat && k.cmd { match &k.key { Key::Char(c) if c.eq_ignore_ascii_case("o") => { self.asks.push(Ask::AddFiles); return } Key::Named(Named::Enter) => { if let Some(i) = self.at() && !self.line.tasks[i].started { self.start(i); } return } _ => {} } }
        if down && k.key == Key::Named(Named::Escape) { if self.fullscreen { self.asks.push(Ask::Fullscreen); } else if self.sound.is_open() { self.sound.close(); } else if self.color.is_open() { self.color.close(); } else { self.close(); } return }
        if self.open.is_none() {
            if !down { return } let Some(i) = self.at() else { return }; let n = self.line.tasks[i].items.len(); let last = self.chosen.last().and_then(|c| self.line.tasks[i].items.iter().position(|x| x.id == *c));
            match &k.key {
                Key::Named(Named::Up) if n > 0 => self.choose_file(i, last.map_or(0, |l| l.saturating_sub(1))), Key::Named(Named::Down) if n > 0 => self.choose_file(i, last.map_or(0, |l| (l + 1).min(n - 1))), Key::Named(Named::Enter) => if let Some(l) = last { self.open_file(i, l); },
                Key::Named(Named::Delete | Named::Backspace) => self.remove_files(), Key::Char(c) if k.cmd && c.eq_ignore_ascii_case("a") => self.chosen = self.line.tasks[i].items.iter().map(|x| x.id.clone()).collect(), _ => {}
            }
            return
        }
        if down && k.key == Key::Named(Named::Tab) { let v = if self.view == View::Source { View::Result } else { View::Source }; return self.set_view(v) }
        let m = qcv_player::Mods { shift: self.mods.shift, ctrl: self.mods.cmd, alt: self.alt, keypad: false }; if let Some(a) = raw.and_then(|r| qcv_player::map_key(r, m, down, repeat)) { self.act(a); }
    }

    // ---- drawing -----------------------------------------------------------------------------------------------------------
    /// What the workers said; called whenever one speaks, whether the window shows or not.
    pub fn work(&mut self) { if self.line.poll() { self.dirty = true; } }
    fn moving(&self, now: Instant) -> bool { self.toast.is_shown() || self.editor.as_ref().is_some_and(|e| e.animating(now)) || self.modal.as_ref().is_some_and(|m| m.1.animating(now)) || self.rows.animating(now) || self.list.animating(now) || self.sound.animating(now) || self.open.is_some() && (self.drawer.animating(now) || self.tone.animating(now)) || self.color.animating(now) || self.tinting.is_some() || [&self.views[0], &self.views[1], &self.back, &self.prev, &self.next].iter().any(|b| b.animating(now)) || [&self.add, &self.add_folder, &self.same, &self.choose].iter().any(|b| b.animating(now)) }
    pub fn animating(&self) -> bool { let now = Instant::now(); self.play.as_ref().is_some_and(|p| p.busy()) || self.moving(now) || self.open.is_some() && self.bar.next_change(now).is_some() }
    /// The picture of this moment, and the interface when something in it changed.
    pub fn redraw(&mut self) {
        let size = self.window.surface_size(); let (w, h) = (size.width as f64, size.height as f64); if w < 1.0 || h < 1.0 { return } let now = Instant::now(); let s = self.scale();
        while let Ok((p, r)) = self.looked.try_recv() { self.files.looks.insert(p.clone(), match r { Ok(f) => Look::Ready(Box::new(f)), Err(e) => Look::Failed(e) }); for i in 0..self.line.tasks.len() { if self.line.tasks[i].items.iter().any(|x| x.path == p) { self.files.plan(&mut self.line.tasks[i]); } } self.dirty = true; }
        if let Ok(f) = self.tried.try_recv() { self.files.fast = Some(f); for i in 0..self.line.tasks.len() { if !self.line.tasks[i].started { self.files.plan(&mut self.line.tasks[i]); } } self.dirty = true; }
        while let Ok((v, n, into)) = self.walked.try_recv() { self.walking = self.walking.saturating_sub(1); self.take_files(v, n, into); }
        self.sync_player(); self.sync_tint();
        if let Some(p) = self.play.as_mut() { match p.t.tick(now) { Some(f) => { if let Err(e) = self.presenter.engine.show(&f.frame) { log::warn!("{e}"); } p.landed = true; } None => p.t.idle_refresh() } }
        self.bar.points = if self.view == View::Result { self.item().and_then(|i| Some(model::points(i, self.files.facts(&i.path)?))).map(|(a, b)| (a >= 0, b >= 0)) } else { None };
        self.bar.sync(self.play.as_ref().map(|p| &p.t as &dyn qcv_player::Playback), now); let st = self.state();
        if self.bar.tick(now) | self.toast.tick(now) | (!self.fullscreen && self.scrub.follow(&st, s)) { self.dirty = true; }
        let shown = (st.current, st.playing); if self.drawn != shown { self.drawn = shown; self.dirty = true; }
        if self.editor.as_mut().is_some_and(|e| e.tick(now)) { self.dirty = true; } if self.open.is_some() && self.drawer.tick(now) { self.dirty = true; } if self.task().is_none() { self.editor = None; }
        if self.dirty || self.moving(now) {
            self.settle_shelf(); self.dirty = false; let mut scene = Scene::new(); let all = Rect::new(0.0, 0.0, w, h);
            if self.fullscreen { self.viewport = all; } else {
                self.hits.clear(); let rx = if self.task().is_some() { w - (RIGHT * s).min(w * 0.36) } else { w }; self.area = Rect::new(0.0, TOP * s, rx, h);
                if self.open.is_some() { self.paint_player(&mut scene, s, now, &st); } else { self.paint_list(&mut scene, s, now); }
                self.paint_top(&mut scene, w, s, now); if rx < w { self.paint_deliveries(&mut scene, rx, w, h, s, now); }
            }
            if self.open.is_some() { self.paint_frame_of_picture(&mut scene, s); } else { self.presenter.engine.set_place(Some([-10.0, -10.0, 1.0, 1.0])); }
            self.toast.paint(&mut scene, &mut self.fonts, if self.fullscreen { all } else { self.area }, s, now);
            if !self.fullscreen { self.sound.paint_menu(&mut scene, &mut self.fonts, s); self.color.paint_menu(&mut scene, &mut self.fonts, s); if let Some(e) = self.editor.as_mut() { e.paint_menus(&mut scene, &mut self.fonts, s); } self.menu.paint(&mut scene, &mut self.fonts, s); if let Some((_, d)) = self.modal.as_mut() { d.layout(&mut self.fonts, all, s); d.paint(&mut scene, &mut self.fonts, s, all, now); } if self.open.is_some() { self.drawer.paint_overlays(&mut scene, &mut self.fonts, all, now); self.bar.paint_tooltip(&mut scene, &mut self.fonts, s, all, now); } }
            *self.layer.scene_mut() = scene; self.layer.render(&self.presenter.engine.device, &self.presenter.engine.queue);
        }
        let win = self.window.clone(); self.presenter.draw(|| win.pre_present_notify());
    }
    fn text(&mut self, scene: &mut Scene, text: &str, x: f64, y: f64, size: f32, bold: bool, c: min_theme::Color, max: f64) -> f64 {
        let l = self.fonts.layout_fit(text, Family::Sans, size * self.scale() as f32, if bold { t::FONT_WEIGHT_BOLD } else { t::FONT_WEIGHT_REGULAR } as f32, paint::color(c), max.max(1.0)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, y - l.height() as f64 / 2.0))); l.width() as f64
    }
    /// Text over several lines; returns its height.
    fn lines(&mut self, scene: &mut Scene, text: &str, x: f64, y: f64, c: min_theme::Color, max: f64) -> f64 { let l = self.fonts.layout_width(text, Family::Sans, t::DETAIL_SIZE_M * self.scale() as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(c), Some(max as f32)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, y))); l.height() as f64 }

    /// A button in the list, its right end at `x1`; returns where the next one ends.
    fn chip(&mut self, scene: &mut Scene, text: &str, x1: f64, cy: f64, s: f64, hit: Hit, strong: bool) -> f64 {
        let ink = if strong { t::ACCENT_CONTENT_COLOR_ON_FILL } else { t::NEUTRAL_CONTENT_COLOR_DEFAULT }; let l = self.fonts.layout(text, Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_BOLD as f32, paint::color(ink)); let w = l.width() as f64 + 20.0 * s; let r = Rect::new(x1 - w, cy - 12.0 * s, x1, cy + 12.0 * s);
        let on = self.hover == Some(hit); let fill = match (strong, on) { (true, false) => t::ACCENT_BACKGROUND_COLOR_DEFAULT, (true, true) => t::ACCENT_BACKGROUND_COLOR_HOVER, (false, true) => t::NEUTRAL_SELECTED_BACKGROUND_COLOR_HOVER, _ => t::NEUTRAL_SUBTLE_BACKGROUND_COLOR_DEFAULT };
        paint::rounded(scene, r, 12.0 * s, fill); min_ui::fonts::draw_layout(scene, &l, Affine::translate((r.x0 + 10.0 * s, cy - l.height() as f64 / 2.0))); self.hits.insert(0, (r, hit)); r.x0 - 6.0 * s
    }
    fn caret(&mut self, scene: &mut Scene, open: bool, x: f64, cy: f64, s: f64) { if let Some(l) = self.fonts.icon(if open { "caret-down" } else { "caret-right" }, 12.0 * s as f32, paint::color(t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT)) { min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, cy - l.height() as f64 / 2.0))); } }
    fn middle(&mut self, scene: &mut Scene, text: &str, r: Rect, s: f64) { let l = self.fonts.layout_width(text, Family::Sans, t::HEADING_SIZE_S * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT), Some((r.width() * 0.7) as f32)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((r.center().x - l.width() as f64 / 2.0, r.center().y - l.height() as f64 / 2.0))); }

    fn paint_top(&mut self, scene: &mut Scene, w: f64, s: f64, now: Instant) {
        let (cy, pad, ink, sub) = (TOP * s / 2.0, PAD * s, t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT); paint::rect(scene, Rect::new(0.0, 0.0, w, TOP * s), t::BACKGROUND_LAYER_1_COLOR);
        if self.open.is_some() {
            let mut x = pad; let many = self.task().is_some_and(|t| t.items.len() > 1); self.prev.enabled = many; self.next.enabled = many;
            for b in [&mut self.back, &mut self.prev, &mut self.next] { let (bw, bh) = b.measure(&mut self.fonts, s); b.rect = Rect::new(x, cy - bh / 2.0, x + bw, cy + bh / 2.0); b.paint(scene, &mut self.fonts, s, now); x += bw + 4.0 * s; }
            let about = self.task().zip(self.item()).map(|(t, i)| (name_of(&i.path).to_string(), format!("{} of {} in {}", t.items.iter().position(|x| x.id == i.id).unwrap_or(0) + 1, t.items.len(), t.title()))); if let Some((n, of)) = about { x += 8.0 * s; x += self.text(scene, &n, x, cy, t::BODY_SIZE_M, true, ink, w * 0.3) + 14.0 * s; self.text(scene, &of, x, cy, t::DETAIL_SIZE_M, false, sub, w * 0.3); }
        } else { let (bw, bh) = self.add.measure(&mut self.fonts, s); self.add.rect = Rect::new(pad, cy - bh / 2.0, pad + bw, cy + bh / 2.0); self.add.paint(scene, &mut self.fonts, s, now); let x = pad + bw + 8.0 * s; let (fw, fh) = self.add_folder.measure(&mut self.fonts, s); self.add_folder.rect = Rect::new(x, cy - fh / 2.0, x + fw, cy + fh / 2.0); self.add_folder.paint(scene, &mut self.fonts, s, now); if self.walking > 0 { self.text(scene, "Looking for video files\u{2026}", x + fw + 14.0 * s, cy, t::DETAIL_SIZE_M, false, sub, 240.0 * s); } }
        // how far what runs is, wherever one is
        let (done, all) = self.line.count(); let mut x1 = w - pad;
        if all > 0 { let p = self.line.tasks.iter().filter(|t| t.started).map(|t| self.line.progress(t) * t.outputs.len() as f64).sum::<f64>() / all as f64; let bh = progress::height(s) / 2.0; progress::bar(scene, Rect::new(x1 - 160.0 * s, cy - bh, x1, cy + bh), p, progress::Tone::Neutral); x1 -= 172.0 * s;
            let l = self.fonts.layout(&format!("{done} of {all}"), Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub)); x1 -= l.width() as f64; min_ui::fonts::draw_layout(scene, &l, Affine::translate((x1, cy - l.height() as f64 / 2.0))); x1 -= 16.0 * s; }
        if self.open.is_none() && self.line.tasks.iter().any(|t| t.all_done()) { self.chip(scene, "Clear Finished", x1, cy, s, Hit::Clear, false); }
        paint::hline(scene, 0.0, w, TOP * s - s, s, t::DIVIDER_COLOR);
    }

    fn paint_list(&mut self, scene: &mut Scene, s: f64, now: Instant) {
        let v = self.area; let (ink, sub, bad) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT, t::NEGATIVE_CONTENT_COLOR_DEFAULT); let pad = PAD * s; paint::rect(scene, v, t::BACKGROUND_LAYER_1_COLOR); let n = self.line.tasks.len();
        if n == 0 { self.middle(scene, "Drop files or folders here", v, s); if self.drop.is_some() { self.frame(scene, v.inflate(-4.0 * s, -4.0 * s), s); } return }
        let target = self.aim.clone(); let rows = |me: &Ui, i: usize| -> f64 { let t = &me.line.tasks[i]; if me.folded.contains(&t.id) { return 0.0 } t.items.iter().map(|x| FILE * s + if t.deliveries.len() > 1 && me.unfolded.contains(&x.id) { t.deliveries.len() as f64 * OUT * s } else { 0.0 }).sum::<f64>() + 8.0 * s };
        let tall: f64 = (0..n).map(|i| (CARD + 10.0) * s + rows(self, i)).sum(); self.list.set(v, tall + pad + 40.0 * s, s); let mut y = v.y0 + pad - self.list.offset; scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &v);
        for i in 0..n {
            let body = rows(self, i); let card = Rect::new(pad, y, v.x1 - pad, y + CARD * s + body); y = card.y1 + 10.0 * s; if card.y1 < v.y0 || card.y0 > v.y1 { continue }
            let t = self.line.tasks[i].clone(); let mine = self.batch.as_ref() == Some(&t.id); let rad = t::CORNER_RADIUS_MEDIUM_DEFAULT as f64 * s;
            if mine { paint::rounded(scene, card.inflate(1.5 * s, 1.5 * s), rad + 1.5 * s, t::NEUTRAL_SUBDUED_BACKGROUND_COLOR_DEFAULT); } paint::rounded(scene, card, rad, t::BACKGROUND_LAYER_2_COLOR); self.hits.push((card.intersect(v), Hit::Card(i)));
            // the batch: its name, what it makes and where, how far it is
            let (cy, tx) = (card.y0 + 22.0 * s, card.x0 + 34.0 * s); let mut x1 = card.x1 - 12.0 * s; let count = |f: fn(&State) -> bool| t.outputs.iter().filter(|o| f(&o.state)).count(); let (done, failed, waiting) = (count(|s| matches!(s, State::Done { .. })), count(|s| matches!(s, State::Failed { .. })), count(|s| matches!(s, State::Waiting)));
            self.hits.insert(0, (Rect::new(card.x0, card.y0, tx, card.y0 + 44.0 * s), Hit::Fold(i))); self.caret(scene, !self.folded.contains(&t.id), card.x0 + 12.0 * s, cy, s);
            x1 = self.chip(scene, "Remove", x1, cy, s, Hit::Remove(i), false);
            if t.started { x1 = self.chip(scene, "Stop", x1, cy, s, Hit::Stop(i), false); } else if waiting > 0 || t.deliveries.is_empty() { x1 = self.chip(scene, if done + failed > 0 { "Continue" } else { "Start" }, x1, cy, s, Hit::Start(i), true); } else if failed > 0 { x1 = self.chip(scene, "Try Again", x1, cy, s, Hit::Start(i), true); } else { x1 = self.chip(scene, "Run Again", x1, cy, s, Hit::Again(i), false); }
            if done > 0 && !t.folder.is_empty() { x1 = self.chip(scene, "Open Folder", x1, cy, s, Hit::Folder(i), false); }
            let nw = self.text(scene, &t.title(), tx, cy, t::BODY_SIZE_M, true, ink, (x1 - tx) * 0.6); let mut what = if t.started || done > 0 { format!("{done} of {} done", t.outputs.len()) } else if t.items.len() == 1 { "1 file".into() } else { format!("{} files", t.items.len()) }; if failed > 0 { what += &format!("  \u{b7}  {failed} failed"); }
            self.text(scene, &what, tx + nw + 14.0 * s, cy, t::DETAIL_SIZE_M, false, if failed > 0 { bad } else { sub }, x1 - tx - nw - 28.0 * s);
            let makes = if t.deliveries.is_empty() { "Nothing is ticked".to_string() } else { t.deliveries.iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", ") }; let to = if t.folder.is_empty() { "no folder yet".into() } else { name_of(&t.folder).to_string() }; self.text(scene, &format!("{makes}  \u{2192}  {to}"), tx, card.y0 + 44.0 * s, t::DETAIL_SIZE_M, false, sub, card.x1 - tx - 12.0 * s);
            let by = card.y0 + 59.0 * s; if t.started || done + failed > 0 { progress::bar(scene, Rect::new(tx, by, card.x1 - 12.0 * s, by + progress::height(s)), self.line.progress(&t), if failed > 0 && !t.started { progress::Tone::Negative } else { progress::Tone::Neutral }); }
            if body > 0.0 { self.paint_files(scene, i, &t, card, v, s); }
            if target.as_ref().is_some_and(|b| b.as_ref() == Some(&t.id)) { self.frame(scene, card, s); }
        }
        let below = Rect::new(v.x0, y, v.x1, y + 40.0 * s); if !self.drop.is_some() || target == Some(None) { let l = "Drop files or folders here for another batch"; let lw = self.fonts.layout(l, Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub)).width() as f64; self.text(scene, l, below.center().x - lw / 2.0, below.y0 + 14.0 * s, t::DETAIL_SIZE_M, false, sub, v.width()); }
        if target == Some(None) { self.frame(scene, v.inflate(-4.0 * s, -4.0 * s), s); } scene.pop_layer(); self.list.paint(scene, now);
        // what is scrolled under the top strip cannot be pressed
        for (r, _) in &mut self.hits { if r.y0 < v.y0 { r.y0 = v.y0.min(r.y1); } }
    }
    fn frame(&mut self, scene: &mut Scene, v: Rect, s: f64) { for r in [Rect::new(v.x0, v.y0, v.x1, v.y0 + 2.0 * s), Rect::new(v.x0, v.y1 - 2.0 * s, v.x1, v.y1), Rect::new(v.x0, v.y0, v.x0 + 2.0 * s, v.y1), Rect::new(v.x1 - 2.0 * s, v.y0, v.x1, v.y1)] { paint::rect(scene, r, t::ACCENT_VISUAL_COLOR); } }
    /// A batch's files: each with its length, how far it is, and the way into its player.
    fn paint_files(&mut self, scene: &mut Scene, i: usize, b: &Task, card: Rect, v: Rect, s: f64) {
        let (ink, sub, bad) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT, t::NEGATIVE_CONTENT_COLOR_DEFAULT); let show = if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Explorer" }; let m = t::DETAIL_SIZE_M; let mut y = card.y0 + CARD * s; let wide = card.width() - 46.0 * s; let (x0, x1, end) = (card.x0 + 34.0 * s, card.x0 + 34.0 * s + wide * 0.36, card.x1 - 12.0 * s); let x2 = x1 + 104.0 * s;
        for (k, x) in b.items.iter().enumerate() {
            let r = Rect::new(card.x0, y, card.x1, y + FILE * s); let many = b.deliveries.len() > 1; let open = many && self.unfolded.contains(&x.id); y = r.y1 + if open { b.deliveries.len() as f64 * OUT * s } else { 0.0 }; if y < v.y0 || r.y0 > v.y1 { continue } let cy = r.center().y;
            if self.chosen.contains(&x.id) { paint::rect(scene, r, t::NEUTRAL_SELECTED_BACKGROUND_COLOR_DEFAULT); } else if self.hover == Some(Hit::File(i, k)) { paint::rect(scene, r, t::SELECTION_BACKGROUND_COLOR); } self.hits.insert(0, (r, Hit::File(i, k)));
            if many { self.hits.insert(0, (Rect::new(r.x0, r.y0, x0 - 2.0 * s, r.y1), Hit::Unfold(i, k))); self.caret(scene, open, r.x0 + 16.0 * s, cy, s); } let nm = if x.sub.is_empty() { name_of(&x.path).to_string() } else { format!("{}/{}", x.sub, name_of(&x.path)) }; self.text(scene, &nm, x0, cy, m, false, ink, x1 - x0 - 12.0 * s);
            let len = match self.files.looks.get(&x.path) { Some(Look::Ready(f)) => { let (n, r) = (f.source.frames, f.source.rate); if x.trim.is_some() { format!("{} of {}", model::short(model::trim(x, f).frames(), r), model::short(n, r)) } else { model::short(n, r) } } Some(Look::Failed(_)) => String::new(), _ => "\u{2026}".into() }; self.text(scene, &len, x1, cy, m, false, sub, x2 - x1 - 8.0 * s);
            let outs: Vec<(usize, &mt_task::task::Output)> = b.outputs.iter().enumerate().filter(|(_, o)| o.item == x.id).collect(); let running = outs.iter().any(|(_, o)| matches!(o.state, State::Running { .. })); let mut e = end;
            if !b.started && self.files.facts(&x.path).is_some() { e = self.chip(scene, "Trim", e, cy, s, Hit::Trim(i, k), false); } if let Some((j, _)) = outs.iter().find(|(_, o)| matches!(o.state, State::Done { .. })) && outs.iter().all(|(_, o)| matches!(o.state, State::Done { .. })) { e = self.chip(scene, show, e, cy, s, Hit::Reveal(i, *j), false); }
            let named = |o: &mt_task::task::Output, why: &str| if many { format!("{}: {why}", b.delivery(&o.delivery).map_or("", |d| &d.name)) } else { why.to_string() };
            if let Some(w) = outs.iter().find_map(|(_, o)| if let State::Failed { why } = &o.state { Some(named(o, why)) } else { None }) { self.text(scene, &w, x2, cy, m, false, bad, e - x2 - 12.0 * s); }
            else if running || (b.started && outs.iter().any(|(_, o)| matches!(o.state, State::Done { .. })) && outs.iter().any(|(_, o)| o.state == State::Waiting)) { let p = outs.iter().map(|(_, o)| self.part(o)).sum::<f64>() / outs.len().max(1) as f64; let h = progress::height(s) / 2.0; let bx = (e - 60.0 * s).max(x2 + 40.0 * s); progress::bar(scene, Rect::new(x2, cy - h, bx, cy + h), p, progress::Tone::Neutral); self.text(scene, &format!("{:.0} %", p * 100.0), bx + 12.0 * s, cy, m, false, ink, 50.0 * s); }
            else if outs.iter().all(|(_, o)| matches!(o.state, State::Done { .. })) && !outs.is_empty() { let n: u64 = outs.iter().map(|(_, o)| if let State::Done { bytes, .. } = &o.state { *bytes } else { 0 }).sum(); self.text(scene, &if n > 0 { format!("Done  \u{b7}  {}", model::bytes(n)) } else { "Done".into() }, x2, cy, m, false, sub, e - x2); } else if b.started { self.text(scene, "Waiting", x2, cy, m, false, sub, e - x2); }
            // before it is started: what could not be made
            else if let Some(w) = b.deliveries.iter().find_map(|d| self.files.notes(x, d, b.own_tail).into_iter().find(|n| n.0 == Tone::Wrong).map(|n| if matches!(self.files.looks.get(&x.path), Some(Look::Failed(_))) || !many { n.1 } else { format!("{}: {}", d.name, n.1) })) { self.text(scene, &w, x2, cy, m, false, bad, e - x2 - 12.0 * s); }
            else if let Some(l) = &x.color { self.text(scene, &format!("Color: {}", l.name), x2, cy, m, false, sub, e - x2 - 12.0 * s); }
            if !open { continue }
            for (n, (j, o)) in outs.iter().enumerate() {
                self.hits.insert(0, (Rect::new(r.x0, r.y1 + n as f64 * OUT * s, r.x1, r.y1 + (n as f64 + 1.0) * OUT * s), Hit::Out(i, *j))); let cy = r.y1 + (n as f64 + 0.5) * OUT * s; let dx = x0 + 20.0 * s; self.text(scene, &b.delivery(&o.delivery).map_or(String::new(), |d| d.name.clone()), dx, cy, m, false, sub, x1 - dx - 12.0 * s);
                match &o.state {
                    State::Waiting => if b.started { self.text(scene, "Waiting", x2, cy, m, false, sub, end - x2); }, State::Failed { why } => { self.text(scene, why, x2, cy, m, false, bad, end - x2); }
                    State::Running { .. } => { let p = self.part(o); let h = progress::height(s) / 2.0; let bx = end - 150.0 * s; progress::bar(scene, Rect::new(x2, cy - h, bx, cy + h), p, progress::Tone::Neutral); self.text(scene, &format!("{:.0} %{}", p * 100.0, self.line.left(o).map_or(String::new(), |l| format!("  \u{b7}  {}", model::left(l)))), bx + 12.0 * s, cy, m, false, ink, 138.0 * s); }
                    State::Done { file, bytes } => { let x = self.chip(scene, show, end, cy, s, Hit::Reveal(i, *j), false); let n = if *bytes > 0 { format!("{}  \u{b7}  {}", name_of(file), model::bytes(*bytes)) } else { name_of(file).into() }; self.text(scene, &n, x2, cy, m, false, ink, x - x2 - 12.0 * s); }
                }
            }
        }
    }
    fn part(&self, o: &mt_task::task::Output) -> f64 { match o.state { State::Done { .. } => 1.0, State::Running { frames } => self.line.running.get(&o.id).map_or(0.0, |r| if r.of > 0 { frames as f64 / r.of as f64 } else { 0.0 }), _ => 0.0 } }

    /// The file that speaks for the batch: the open one, or the one chosen.
    fn speaker(&self) -> Option<Item> { self.item().or_else(|| { let t = self.task()?; self.chosen.last().and_then(|c| t.item(c)).or(t.items.first()) }).cloned() }
    /// What is made of the chosen batch, the settings of the delivery shown, and where it goes.
    fn paint_deliveries(&mut self, scene: &mut Scene, rx: f64, w: f64, h: f64, s: f64, now: Instant) {
        let top = TOP * s; let pad = PAD * s; let (ink, sub) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT); paint::rect(scene, Rect::new(rx, top, w, h), t::BACKGROUND_LAYER_1_COLOR); paint::rect(scene, Rect::new(rx, top, rx + s, h), t::DIVIDER_COLOR); let locked = self.locked(); let Some(title) = self.task().map(|t| t.title()) else { return };
        if let Some(mut e) = self.editor.take() {
            self.text(scene, if e.from.id == "builtin-new" { "New Preset" } else { "Edit Preset" }, rx + pad, top + HEAD * s / 2.0, t::BODY_SIZE_S, true, ink, 240.0 * s); paint::hline(scene, rx, w, top + HEAD * s - s, s, t::DIVIDER_COLOR);
            let who = self.speaker(); let own = self.task().map_or(Pad::NONE, |t| t.own_tail); let (files, rate, date) = (&self.files, self.rate().unwrap_or(Rate::new(24, 1)), (self.line.date)()); let about = |d: &Delivery| { let made = who.as_ref().and_then(|i| files.outcome(i, d, own).ok()); let size = made.map(|o| (o.picked.width, o.picked.height)).unwrap_or(match d.size { Size::Fixed { width, height } => (width, height), _ => (1920, 1080) }); Example { name: who.as_ref().and_then(|i| Path::new(&i.path).file_stem().map(|n| n.to_string_lossy().into_owned())).unwrap_or("File".into()), size, rate, date: date.clone() } };
            e.paint(scene, &mut self.fonts, Rect::new(rx + s, top + HEAD * s, w, h), s, now, &about); self.editor = Some(e); self.color.rect = Rect::ZERO; return
        }
        let x1 = self.chip(scene, "Presets", w - pad, top + HEAD * s / 2.0, s, Hit::More, false); let dw = self.text(scene, "Make", rx + pad, top + HEAD * s / 2.0, t::BODY_SIZE_S, true, ink, 200.0 * s); self.text(scene, &format!("of {title}"), rx + pad + dw + 8.0 * s, top + HEAD * s / 2.0, t::BODY_SIZE_S, false, sub, x1 - rx - pad - dw - 16.0 * s); let y0 = top + HEAD * s;
        // the settings below keep their room; the presets scroll
        let seen = self.seen(); let tall = seen.len() as f64 * ROW * s; let view = Rect::new(rx + s, y0, w, (y0 + tall).min(h - 404.0 * s).max(y0 + 2.0 * ROW * s)); self.rows_at = view; self.rows.set(view, tall, s); if std::mem::take(&mut self.find) && let Some(n) = seen.iter().position(|k| *k == self.shown) { let at = n as f64 * ROW * s; self.rows.offset = self.rows.offset.clamp((at + ROW * s - view.height()).max(0.0), at); } let mut y = y0 - self.rows.offset; scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &view);
        for k in seen {
            let r = Rect::new(rx + s, y, w, y + ROW * s); if r.y1 <= view.y0 || r.y0 >= view.y1 { y = r.y1; continue } let d = self.delivery(k); let on = self.is_on(k);
            let hot = matches!(self.hover, Some(Hit::Show(i) | Hit::Tick(i)) if i == k); if k == self.shown { paint::rect(scene, r, t::NEUTRAL_SELECTED_BACKGROUND_COLOR_DEFAULT); } else if hot { paint::rect(scene, r, t::SELECTION_BACKGROUND_COLOR); }
            let c = checkbox::size(s); let b = Rect::new(rx + pad, r.center().y - c / 2.0, rx + pad + c, r.center().y + c / 2.0); checkbox::paint_box(scene, &mut self.fonts, b, Some(on), !locked, self.hover == Some(Hit::Tick(k)), s);
            let tx = b.x1 + 10.0 * s; let e = if k == self.shown { let e = self.chip(scene, "Edit", w - pad, r.center().y, s, Hit::Edit(k), false); if let Some(x) = self.hits.first_mut() { x.0 = x.0.intersect(view); } e } else { w - pad }; self.text(scene, &d.name, tx, r.y0 + 16.0 * s, t::BODY_SIZE_S, true, if on { ink } else { sub }, e - tx); self.text(scene, &model::summary(&d), tx, r.y0 + 33.0 * s, t::DETAIL_SIZE_S, false, sub, e - tx);
            self.hits.push((Rect::new(rx, r.y0, tx - 2.0 * s, r.y1).intersect(view), Hit::Tick(k))); self.hits.push((r.intersect(view), Hit::Show(k))); y = r.y1;
        }
        scene.pop_layer(); self.rows.paint(scene, now); let mut y = view.y1;
        paint::hline(scene, rx, w, y + 8.0 * s, s, t::DIVIDER_COLOR); y += 24.0 * s; self.sync_fields();
        let fx = rx + 124.0 * s; let fh = t::FIELD_HEIGHT_S as f64 * s; let step = 34.0 * s;
        self.text(scene, "Sound", rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); self.sound.rect = Rect::new(fx, y, w - pad, y + fh); self.sound.paint(scene, &mut self.fonts, s, now); y += step;
        for (name, head) in [("Black before", true), ("Black after", false)] { self.text(scene, name, rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); let f = if head { &mut self.head } else { &mut self.tail }; f.layout(&mut self.fonts, Rect::new(fx, y, fx + 84.0 * s, y + fh), s); f.paint(scene, &mut self.fonts, s); self.text(scene, "frames", fx + 94.0 * s, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 80.0 * s); y += step; }
        // the open file, or the one chosen, speaks for the batch
        let who = self.speaker(); let own = self.task().map_or(Pad::NONE, |t| t.own_tail); let d = self.delivery(self.shown);
        let eight = who.as_ref().and_then(|i| self.files.outcome(i, &d, own).ok()).is_some_and(|o| o.picked.to_8_bits); self.dither.enabled = eight && !locked;
        if eight { self.text(scene, "Dithering", rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); let (sw, sh) = Switch::size(s); self.dither.rect = Rect::new(fx, y + (fh - sh) / 2.0, fx + sw, y + (fh + sh) / 2.0); self.dither.paint(scene, s, now); y += step; } else { self.dither.rect = Rect::ZERO; }
        // a file with a color: this delivery applies it, or leaves the picture as the file has it
        let tinted = !d.is_whole_command() && self.tinted().iter().any(|i| i.color.is_some()); self.apply.enabled = tinted && !locked;
        if tinted { self.text(scene, "Apply color", rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); let (sw, sh) = Switch::size(s); self.apply.rect = Rect::new(fx, y + (fh - sh) / 2.0, fx + sw, y + (fh + sh) / 2.0); self.apply.paint(scene, s, now); y += step; } else { self.apply.rect = Rect::ZERO; }
        y += 4.0 * s; if locked { self.lines(scene, "This batch is running. Stop it to change what is made.", rx + pad, y, sub, w - rx - 2.0 * pad); } else if let Some(i) = who { for (tone, text) in self.files.notes(&i, &d, own) { y += self.lines(scene, &text, rx + pad, y, if tone == Tone::Wrong { t::NEGATIVE_CONTENT_COLOR_DEFAULT } else { sub }, w - rx - 2.0 * pad) + 8.0 * s; } }
        let oy = h - 26.0 * s; paint::rect(scene, Rect::new(rx + s, h - 92.0 * s, w, h), t::BACKGROUND_LAYER_1_COLOR); paint::hline(scene, rx, w, h - 92.0 * s, s, t::DIVIDER_COLOR);
        // the color of the chosen files, or of all of them
        self.sync_color(); let (n, cy) = (self.chosen.len(), h - 70.0 * s); self.text(scene, &match n { 0 => "Color".to_string(), 1 => "Color (1 file)".into(), n => format!("Color ({n} files)") }, rx + pad, cy, t::DETAIL_SIZE_M, false, sub, 104.0 * s); self.color.rect = Rect::new(fx, cy - fh / 2.0, w - pad, cy + fh / 2.0); self.color.paint(scene, &mut self.fonts, s, now); self.choose.enabled = !locked; let (bw, bh) = self.choose.measure(&mut self.fonts, s); self.choose.rect = Rect::new(w - pad - bw, oy - bh / 2.0, w - pad, oy + bh / 2.0); self.choose.paint(scene, &mut self.fonts, s, now);
        let f = self.task().map_or(String::new(), |t| t.folder.clone()); self.text(scene, &if f.is_empty() { "No folder chosen".to_string() } else { format!("Save to {}", name_of(&f)) }, rx + pad, oy, t::BODY_SIZE_S, false, ink, w - rx - 3.0 * pad - bw);
    }

    fn paint_player(&mut self, scene: &mut Scene, s: f64, now: Instant, st: &ScrubState) {
        let v = self.area; let (top, h, lx, rx, pad) = (v.y0, v.y1, v.x0, v.x1, PAD * s); let (ink, sub) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT); let item = self.item().cloned(); let d = self.delivery(self.shown); let own = self.task().map_or(Pad::NONE, |t| t.own_tail);
        paint::rect(scene, Rect::new(lx, top, rx, top + HEAD * s), t::BACKGROUND_LAYER_2_COLOR); let mut x = lx + pad;
        for (i, b) in self.views.iter_mut().enumerate() { b.selected = (i == 1) == (self.view == View::Result); let (bw, bh) = b.measure(&mut self.fonts, s); b.rect = Rect::new(x, top + (HEAD * s - bh) / 2.0, x + bw, top + (HEAD * s + bh) / 2.0); b.paint(scene, &mut self.fonts, s, now); x += bw + 4.0 * s; }
        { let b = &mut self.tone; b.selected = self.drawer.open; let (bw, bh) = b.measure(&mut self.fonts, s); x += 12.0 * s; b.rect = Rect::new(x, top + (HEAD * s - bh) / 2.0, x + bw, top + (HEAD * s + bh) / 2.0); b.paint(scene, &mut self.fonts, s, now); x += bw + 4.0 * s; }
        let mut end = rx - pad; let n = self.task().map_or(0, |t| t.items.len()); let cut = item.as_ref().is_some_and(|i| i.trim.is_some());
        if n > 1 { self.same.label = format!("Same Trim for All {n} Files"); self.same.enabled = cut && !self.locked(); let (bw, bh) = self.same.measure(&mut self.fonts, s); self.same.rect = Rect::new(end - bw, top + (HEAD * s - bh) / 2.0, end, top + (HEAD * s + bh) / 2.0); self.same.paint(scene, &mut self.fonts, s, now); end -= bw + 12.0 * s; } else { self.same.rect = Rect::ZERO; }
        let about = item.as_ref().and_then(|i| { let x = self.files.facts(&i.path)?; let r = x.source.rate; Some(match self.view { View::Source => format!("{} x {}  \u{b7}  {} fps{}", x.source.picture.width, x.source.picture.height, model::rate_text(r), i.color.as_ref().map_or(String::new(), |l| format!("  \u{b7}  Color: {}", l.name))), View::Result => { let o = self.files.outcome(i, &d, own).ok()?; format!("{}  \u{b7}  {} x {}  \u{b7}  {}", d.name, o.picked.width, o.picked.height, model::length(o.lengths.total(), r)) } }) });
        if let Some(a) = about { self.text(scene, &a, x + 12.0 * s, top + HEAD * s / 2.0, t::DETAIL_SIZE_M, false, sub, end - x - 12.0 * s); }
        let (strip, tb, sc, cb) = (t::STATUS_STRIP_HEIGHT as f64 * s, t::TRANSPORT_BAR_HEIGHT as f64 * s, t::SCRUBBER_HEIGHT as f64 * s, ClipBar::height(s)); let y0 = h - strip - tb - sc - cb;
        // the drawer pushes the picture up, as in QCView
        if let Some(v) = self.color_view() { self.drawer.sync(v, now); } let dh = self.drawer.visible_height(now, s).min((y0 - top - HEAD * s - 120.0 * s).max(0.0)); self.drawer.layout(&mut self.fonts, Rect::ZERO, lx, y0 - dh, rx, s, now); self.viewport = Rect::new(lx, top + HEAD * s, rx, y0 - dh); self.drawer.paint(scene, &mut self.fonts, now);
        paint::rect(scene, Rect::new(lx, y0, rx, h), t::BACKGROUND_LAYER_1_COLOR); paint::hline(scene, lx, rx, y0, s, t::DIVIDER_COLOR);
        if let (Some(p), Some((facts, trim))) = (&self.play, item.as_ref().and_then(|i| { let f = self.files.facts(&i.path)?; Some((f, model::trim(i, f))) })) {
            // the file's own timecode under the playhead; in Result the output's, which counts back through the black
            let r = p.t.rate(); let tc = facts.timecode.clone(); let f = TimecodeFormatter::new(r.num as i32, r.den as i32, tc.as_deref().is_some_and(|t| t.contains(';'))); let zero = tc.as_deref().map_or(0, |t| f.parse(t).max(0)) as i64;
            let n = if self.view == View::Source { st.current as i64 } else { trim.first + st.current as i64 - p.t.timeline.tracks[0].clips.iter().take_while(|c| Some(&c.id) != p.program.as_ref()).map(|c| c.duration).sum::<i64>() };
            let now_tc = if zero + n >= 0 { f.format((zero + n) as i32) } else { format!("-{}", f.format((-(zero + n)) as i32)) }; let (a, b) = (format!("Frame {} / {}", st.current, st.frames), now_tc); let kept = format!("{} kept", model::length(trim.frames(), r)); let cy = y0 + strip / 2.0;
            let aw = self.mono(scene, &a, lx + pad, cy, ink); self.mono(scene, &b, lx + pad + aw.max(150.0 * s) + 24.0 * s, cy, ink); let l = self.fonts.layout(&kept, Family::Mono, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((rx - pad - l.width() as f64, cy - l.height() as f64 / 2.0)));
        }
        paint::hline(scene, lx, rx, y0 + strip, s, t::DIVIDER_COLOR); self.bar.x0 = lx; self.bar.layout(&mut self.fonts, rx - lx, y0 + strip, s); self.bar.paint(scene, &mut self.fonts, s, now);
        let sr = Rect::new(lx, y0 + strip + tb, rx, y0 + strip + tb + sc); self.scrub.layout(sr, s); self.clips.rect = Rect::new(lx, sr.y1, rx, sr.y1 + cb); scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &Rect::new(lx, sr.y0, rx, h)); self.scrub.paint(scene, &mut self.fonts, s, st, &[]);
        if self.view == View::Result && let Some(tl) = self.play.as_ref().map(|p| &p.t.timeline) { self.clips.paint(scene, &mut self.fonts, tl, &self.scrub, st, s); } scene.pop_layer();
    }
    fn mono(&mut self, scene: &mut Scene, text: &str, x: f64, cy: f64, c: min_theme::Color) -> f64 { let l = self.fonts.layout(text, Family::Mono, t::DETAIL_SIZE_M * self.scale() as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(c)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, cy - l.height() as f64 / 2.0))); l.width() as f64 }
    /// Where the picture goes. In Result the output's whole frame is drawn, its bars and its edge.
    fn paint_frame_of_picture(&mut self, scene: &mut Scene, s: f64) {
        let v = self.viewport; let ground = t::BACKGROUND_PASTEBOARD_COLOR; let shows = self.play.as_ref().is_some_and(|p| p.landed); let canvas = self.play.as_ref().and_then(|p| p.canvas);
        if !shows {
            paint::rect(scene, v, ground); if let Some(e) = self.trouble.clone() { self.middle(scene, &e, v, s); }
        } else if let Some(((cw, ch), p)) = canvas {
            let m = if self.fullscreen { 0.0 } else { 20.0 * s }; let k = ((v.width() - 2.0 * m) / cw as f64).min((v.height() - 2.0 * m) / ch as f64).max(0.001); let (w, h) = (cw as f64 * k, ch as f64 * k); let c = Rect::new(v.center().x - w / 2.0, v.center().y - h / 2.0, v.center().x + w / 2.0, v.center().y + h / 2.0);
            self.presenter.engine.set_place(Some([(c.x0 + p.x as f64 * k) as f32, (c.y0 + p.y as f64 * k) as f32, (p.width as f64 * k) as f32, (p.height as f64 * k) as f32]));
            if !self.fullscreen { for r in [Rect::new(v.x0, v.y0, v.x1, c.y0), Rect::new(v.x0, c.y1, v.x1, v.y1), Rect::new(v.x0, c.y0, c.x0, c.y1), Rect::new(c.x1, c.y0, v.x1, c.y1)] { paint::rect(scene, r, t::BACKGROUND_LAYER_2_COLOR); } }
        } else { self.presenter.engine.set_place(Some([v.x0 as f32, v.y0 as f32, v.width() as f32, v.height() as f32])); }
        if self.drop.is_some() { self.frame(scene, v, s); }
    }
    // ---- scripted looks (`MT_DEMO`) ------------------------------------------------------------------------------------------
    pub fn demo(&mut self, line: &str) {
        let (cmd, arg) = line.split_once(' ').unwrap_or((line, "")); let s = self.scale(); let n = |i: usize| arg.split_whitespace().nth(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        self.dirty = true;
        match cmd {
            "add" => self.add_files(arg.split('|').map(String::from).collect(), None), "into" => { let (k, p) = arg.split_once(' ').unwrap_or((arg, "")); let b = k.parse::<usize>().ok().and_then(|k| self.line.tasks.get(k)).map(|t| t.id.clone()); self.add_files(p.split('|').map(String::from).collect(), b); }
            "batch" => self.choose_batch(n(0) as usize), "open" => self.open_file(n(0) as usize, n(1) as usize), "close" => self.close(), "next" => self.neighbour(1), "view" => self.set_view(if arg == "result" { View::Result } else { View::Source }), "deliver" => self.show_delivery(n(0) as usize), "tick" => self.tick(n(0) as usize), "start" => self.start(n(0) as usize), "stop" => self.line.stop(n(0) as usize), "remove" => self.remove_batch(n(0) as usize), "unfold" => self.pressed(Hit::Unfold(n(0) as usize, n(1) as usize), Instant::now()), "drop" => self.set_drop(Some((n(0) * s, n(1) * s))), "undrop" => self.set_drop(None),
            "seek" => if let Some(p) = self.play.as_mut() { p.t.seek_to_frame(n(0) as i32); }, "in" => self.act(Action::SetInPoint), "out" => self.act(Action::SetOutPoint), "play" => self.act(Action::TogglePlayback), "black" => self.set_black(Some(n(0) as i64), Some(n(1) as i64)), "folder" => if let Some(b) = self.batch.clone() { self.set_folder(arg.into(), &b, false); },
            "move" => self.pointer_event(&Event::Move { x: n(0) * s, y: n(1) * s }), "down" => self.pointer_event(&Event::Down { x: n(0) * s, y: n(1) * s, button: min_ui::Button::Primary }), "up" => self.pointer_event(&Event::Up { x: n(0) * s, y: n(1) * s, button: min_ui::Button::Primary }),
            "click" => { let (x, y) = (n(0) * s, n(1) * s); for e in [Event::Move { x, y }, Event::Down { x, y, button: min_ui::Button::Primary }, Event::Up { x, y, button: min_ui::Button::Primary }] { self.pointer_event(&e); } }
            "queue" => for t in &self.line.tasks { eprintln!("MT_DEMO: {} started {} {:?}", t.title(), t.started, t.outputs.iter().map(|o| (o.uses, &o.state)).collect::<Vec<_>>()); },
            "presets" => eprintln!("MT_DEMO: {:?}", self.seen().iter().map(|k| (*k, self.shelf.list[*k].name.clone(), self.shelf.is_held(&self.shelf.list[*k]))).collect::<Vec<_>>()), "edit" => self.edit(n(0) as usize), "new" => self.preset_act(Act::New), "save" => self.save_preset(arg == "new"), "cancel" => self.editor = None, "set" => { let (a, b) = arg.split_once(' ').unwrap_or((arg, "")); let mut f = std::mem::replace(&mut self.fonts, Fonts::new()); if let Some(e) = self.editor.as_mut() { e.demo(a, &b.replace("\\n", "\n"), &mut f); } self.fonts = f; } "import" => self.import_files(&[arg.into()]), "export" => { let d = self.delivery(self.shown); let _ = std::fs::write(arg, d.to_json()); } "answer" => self.answered(n(0) as usize), "hide" => self.preset_act(Act::Hide), "menu" => self.pointer_event(&Event::Down { x: n(0) * s, y: n(1) * s, button: min_ui::Button::Secondary }),
            "color" => { let l = self.looks.iter().find(|l| l.name == arg).cloned(); if l.is_none() && arg != "none" { eprintln!("MT_DEMO: no color {arg}"); } else { self.set_color(l); } } "lut" => self.set_color(Some(Tint::lut(arg))), "apply" => self.change(|d| d.color = arg != "0"), "choose" => { if let Some(t) = self.task() { self.chosen = arg.split_whitespace().filter_map(|k| t.items.get(k.parse::<usize>().ok()?)).map(|i| i.id.clone()).collect(); } }
            "drawer" => self.color_cmd(drawer::Cmd::Toggle), "ocio" => self.color_cmd(drawer::Cmd::NewOcio), "savecolor" => self.color_cmd(drawer::Cmd::SavePreset(arg.into())),
            "looks" => eprintln!("MT_DEMO: {:?}  tint {:?}  files {:?}", self.looks.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), self.tint.is_some(), self.task().map(|t| t.items.iter().map(|i| i.color.as_ref().map(|l| l.name.clone())).collect::<Vec<_>>())),
            "again" => self.again(n(0) as usize, |_| true), "act" => self.item_act(match arg { "copy" => Act::BatchCopy, "file" => Act::FileAgain, _ => Act::Nothing }),
            "type" => for c in arg.chars() { let k = KeyEvent { key: min_ui::Key::Char(c.to_string()), text: Some(c.to_string()), shift: false, cmd: false }; self.key(&k, c.is_ascii().then_some(qcv_player::Key::Char(c)), true, false); self.key(&k, None, false, false); }, "key" => { use min_ui::{Key, Named as N}; let (cmd, n) = arg.strip_prefix("cmd+").map_or((false, arg), |a| (true, a)); let key = match n { "tab" => Key::Named(N::Tab), "esc" => Key::Named(N::Escape), "enter" => Key::Named(N::Enter), "back" => Key::Named(N::Backspace), c => Key::Char(c.into()) }; self.key(&KeyEvent { key, text: None, shift: false, cmd }, None, true, false); }
            "say" => { eprintln!("MT_DEMO: trim {:?}  frame {}  shown {:?}", self.item().map(|i| i.trim), self.state().current, self.play.as_ref().map(|p| (&p.shows, p.t.stats.loops, p.t.stats.dropped))); }
            "shot" => { if let Some((px, w, h)) = self.presenter.capture_window() { let o = |v: f32| { let v = v.clamp(0.0, 1.0); ((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0 + 0.5) as u8 }; let b: Vec<u8> = px.chunks(4).flat_map(|c| [o(c[0]), o(c[1]), o(c[2])]).collect(); if let Ok(f) = std::fs::File::create(arg) { let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h); e.set_color(png::ColorType::Rgb); e.set_depth(png::BitDepth::Eight); let _ = e.write_header().and_then(|mut w| w.write_image_data(&b)); eprintln!("MT_DEMO: wrote {arg}"); } } }
            _ => eprintln!("MT_DEMO: {line}?"),
        }
    }
}

/// The player's frames and decoders go before the graphics card does: on Windows a frame released while Direct3D is being
/// taken down is a fault (as QCView does at its end).
impl Drop for Ui { fn drop(&mut self) { self.presenter.engine.clear_picture(); if let Some(p) = self.play.take() { p.t.retire(); } qcv_player::wait_retired(std::time::Duration::from_secs(3)); self.hw = None; } }
