//! The window: Prepare - files, player, deliveries - and Queue. Everything is drawn here, from `min-ui`'s parts and QCView's
//! bars; what it means is `model.rs`'s.
use crate::{model::{self, Look, Model, Tone}, queue::Queue, player::{Play, Shows, Sound, View}, settings as set};
use kurbo::{Affine, Rect};
use min_present::{Output, Presenter};
use min_theme::tokens as t;
use min_ui::{checkbox, paint, ActionButton, Event, Family, Fonts, KeyEvent, NumberField, Picker, ScrubCmd, ScrubState, Scrubber, Switch, Table, TextButton, Toast, ToastKind, UiLayer, Variant};
use min_ui::{selection::{Mods, ViewEvent}, table::{Column, RowInfo, TableSource}};
use mt_encode::Facts;
use mt_task::{delivery::Pad, sound::SoundChoice, task::State, Rate};
use qcv_bars::{clip_bar::{BarCmd, ClipBar, Zone}, transport_bar::{Cmd, TransportBar}};
use qcv_player::{Action, HwDevice, TimecodeFormatter};
use std::{borrow::Cow, path::PathBuf, sync::{mpsc, Arc}, time::Instant};
use vello::Scene;
use winit31::{cursor::{Cursor, CursorIcon}, window::Window};

const LEFT: f64 = 300.0; const RIGHT: f64 = 312.0; const TABS: f64 = 44.0; const HEAD: f64 = 44.0; const ROW: f64 = 48.0; const PAD: f64 = 16.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab { Prepare, Queue }
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit { Tick(usize), Show(usize) }
/// In the queue: a task, or one of its outputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QHit { Toggle(usize), Stop(usize), Again(usize), Back(usize), Remove(usize), Reveal(usize, usize), Clear }
fn reveal(file: &str) {
    let r = if cfg!(target_os = "macos") { std::process::Command::new("/usr/bin/open").args(["-R", file]).spawn() } else { std::process::Command::new("explorer").arg(format!("/select,{file}")).spawn() }; if let Err(e) = r { log::warn!("{e}"); }
}
/// What the window wants from the shell: things that stop the loop for a moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask { AddFiles, ChooseFolder, Fullscreen }

struct Rows(Vec<(String, String, bool)>);
impl TableSource for Rows { fn len(&self) -> usize { self.0.len() } fn row(&self, i: usize) -> RowInfo { RowInfo { plain: true, dim: self.0[i].2, ..Default::default() } } fn text(&self, i: usize, c: usize) -> Cow<'_, str> { Cow::Borrowed(if c == 0 { &self.0[i].0 } else { &self.0[i].1 }) } }

pub struct Ui {
    pub window: Arc<Box<dyn Window>>, pub presenter: Presenter, layer: UiLayer, fonts: Fonts, hw: Option<HwDevice>, pub model: Model, pub settings: min_settings::Settings,
    tab: Tab, view: View, /// the file and the delivery that are shown
    file: Option<String>, shown: usize, play: Option<Play>, trouble: Option<String>,
    looked: (mpsc::Sender<(String, Result<Facts, String>)>, mpsc::Receiver<(String, Result<Facts, String>)>), wake: Arc<dyn Fn() + Send + Sync>,
    tabs: [ActionButton; 2], views: [ActionButton; 2], add: TextButton, same: TextButton, choose: TextButton, queue: TextButton, table: Table, bar: TransportBar, clips: ClipBar, scrub: Scrubber,
    sound: Picker, head: NumberField, tail: NumberField, dither: Switch, toast: Toast, hits: Vec<(Rect, Hit)>, hover: Option<Hit>,
    pub line: Queue, q_hits: Vec<(Rect, QHit)>, q_hover: Option<QHit>, q_bar: min_ui::ScrollBar, closed: std::collections::HashSet<String>,
    viewport: Rect, middle: Rect, pub mods: Mods, pub alt: bool, pub pointer: (f64, f64), cursor: CursorIcon, pub fullscreen: bool, drop: bool, pub dirty: bool, drawn: (i32, bool), pub asks: Vec<Ask>,
}

fn label(icon: &'static str, text: &str, tip: &str) -> ActionButton { let mut b = ActionButton::new(icon, tip).size_s(); b.label = Some(text.into()); b.corners = min_ui::Corners::all(t::CORNER_RADIUS_MEDIUM_SIZE_SMALL as f64); b }
const SOUNDS: [(SoundChoice, &str); 3] = [(SoundChoice::AsIs, "As it is"), (SoundChoice::Stereo, "Stereo from the file"), (SoundChoice::MixDown51, "Mix 5.1 to stereo")];

impl Ui {
    pub fn new(window: Arc<Box<dyn Window>>, line: Queue, wake: Arc<dyn Fn() + Send + Sync>) -> Option<Ui> {
        let instance = Presenter::instance(); let surface = instance.create_surface(window.clone()).ok()?; let size = window.surface_size();
        #[cfg(target_os = "macos")] let view = { use raw_window_handle::{HasWindowHandle, RawWindowHandle}; match window.window_handle().ok()?.as_raw() { RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr()), _ => None } };
        #[cfg(not(target_os = "macos"))] let view = None;
        let mut presenter = Presenter::new(&instance, surface, (size.width.max(1), size.height.max(1)), Output::Auto, view).ok()?; presenter.engine.set_ui_scale(window.scale_factor() as f32);
        let layer = UiLayer::new(&presenter.engine.device, size.width.max(1), size.height.max(1)).ok()?; presenter.engine.set_overlay(Some(layer.view()));
        #[cfg(windows)] let dev = presenter.engine.dx12_device_raw(); #[cfg(not(windows))] let dev = None;
        let settings = set::open(); let mut model = Model::new(); model.own_tail = settings.int(set::OWN_TAIL); let f = settings.string(set::FOLDER); model.folder = (!f.is_empty()).then(|| PathBuf::from(f));
        let cmd = if cfg!(target_os = "macos") { "\u{2318}" } else { "Ctrl+" };
        Some(Ui { window, presenter, layer, fonts: Fonts::new(), hw: HwDevice::platform(dev), model, settings, tab: Tab::Prepare, view: View::Source, file: None, shown: 0, play: None, trouble: None, looked: mpsc::channel(), wake,
            tabs: [label("", "Prepare", &format!("Prepare ({cmd}1)")), label("", "Queue", &format!("Queue ({cmd}2)"))], views: [label("", "Source", "The whole file, with its in and out points (Tab)"), label("", "Result", "What will be made, black included (Tab)")],
            add: TextButton::new("Add Files\u{2026}", Variant::Secondary).size_s(), same: TextButton::new("Same Trim for All Selected", Variant::Secondary).size_s(), choose: TextButton::new("Choose\u{2026}", Variant::Secondary).size_s(), queue: TextButton::new("Add to Queue", Variant::Primary),
            table: Table::new(vec![Column::new("Files", 0.0, 80.0), Column::new("Length", 96.0, 60.0).right()]), bar: TransportBar::for_trimming(), clips: ClipBar::new(), scrub: Scrubber::new(),
            sound: Picker::new(SOUNDS.iter().map(|s| s.1.to_string()).collect(), 0), head: NumberField::new(0, 0, 14_400, 1), tail: NumberField::new(0, 0, 14_400, 1), dither: Switch::new(true), toast: Toast::new(), hits: vec![], hover: None,
            line, q_hits: vec![], q_hover: None, q_bar: Default::default(), closed: Default::default(),
            viewport: Rect::ZERO, middle: Rect::ZERO, mods: Mods::default(), alt: false, pointer: (0.0, 0.0), cursor: CursorIcon::Default, fullscreen: false, drop: false, dirty: true, drawn: (-1, false), asks: vec![] })
    }
    fn scale(&self) -> f64 { self.window.scale_factor() }
    pub fn resize(&mut self, w: u32, h: u32) { if w == 0 || h == 0 { return } self.presenter.resize(w, h); self.presenter.engine.set_ui_scale(self.window.scale_factor() as f32); self.layer.resize(&self.presenter.engine.device, w, h); self.presenter.engine.set_overlay(Some(self.layer.view())); self.dirty = true; }
    pub fn say(&mut self, text: &str, kind: ToastKind) { self.toast.show(text, kind, Instant::now()); self.dirty = true; }
    pub fn set_drop(&mut self, on: bool) { if self.drop != on { self.drop = on; self.dirty = true; } }

    // ---- files -------------------------------------------------------------------------------------------------------
    pub fn add_files(&mut self, paths: Vec<String>) {
        let was = self.model.files.len(); let mut first = None;
        for p in paths {
            if std::path::Path::new(&p).is_dir() { self.say("Folders cannot be added yet. Add the files in it.", ToastKind::Notice); continue }
            let (i, new) = self.model.add(&p); first.get_or_insert(i);
            if new { self.look_at(p); }
        }
        self.tab = Tab::Prepare; if let Some(i) = first && (was == 0 || self.file.is_none()) { self.select(i); } self.dirty = true;
    }
    /// Files that came back from the queue are read like new ones.
    fn look_again(&mut self) { let p: Vec<String> = self.model.files.iter().filter(|f| matches!(f.look, Look::Looking)).map(|f| f.item.path.clone()).collect(); for p in p { self.look_at(p); } }
    fn look_at(&self, p: String) { let (tx, wake) = (self.looked.0.clone(), self.wake.clone()); std::thread::spawn(move || { let r = mt_encode::probe(&p); let _ = tx.send((p, r)); wake(); }); }
    fn select(&mut self, i: usize) { self.table.sel.resize(self.model.files.len()); self.table.sel.select_only(i); self.show_file(i); }
    fn show_file(&mut self, i: usize) { let p = self.model.files.get(i).map(|f| f.item.path.clone()); if p != self.file { self.file = p; } self.dirty = true; }
    fn at(&self) -> Option<usize> { let p = self.file.as_ref()?; self.model.files.iter().position(|f| f.item.path == *p) }
    fn remove_selected(&mut self) {
        let gone: Vec<usize> = self.table.sel.iter().collect(); if gone.is_empty() { return } let next = gone[0];
        for i in gone.into_iter().rev() { self.model.files.remove(i); } self.table.sel.resize(self.model.files.len()); self.table.sel.clear();
        if self.model.files.is_empty() { self.file = None; } else { self.select(next.min(self.model.files.len() - 1)); } self.dirty = true;
    }
    pub fn set_folder(&mut self, p: PathBuf) { self.settings.set_str(set::FOLDER, &p.to_string_lossy()); let _ = self.settings.save_if_dirty(); self.model.folder = Some(p); self.dirty = true; }

    // ---- the player ----------------------------------------------------------------------------------------------------
    /// The player that the file, the view and the delivery ask for.
    fn sync_player(&mut self) {
        let Some(i) = self.at() else { if self.play.take().is_some() { self.presenter.engine.clear_picture(); self.dirty = true; } self.trouble = None; return };
        let f = &self.model.files[i]; if f.facts().is_none() { if self.play.as_ref().is_some_and(|p| p.shows.path != f.item.path) { self.play = None; self.presenter.engine.clear_picture(); } self.trouble = if let Look::Failed(e) = &f.look { Some(e.clone()) } else { None }; return }
        let outcome = if self.view == View::Result { match self.model.outcome(i, self.shown) { Ok(o) => Some(o), Err(e) => { if self.trouble.as_deref() != Some(&e) { self.trouble = Some(e); self.play = None; self.presenter.engine.clear_picture(); self.dirty = true; } return } } } else { None };
        let f = &self.model.files[i]; let trim = f.trim(); let want = Shows { path: f.item.path.clone(), view: self.view, delivery: if outcome.is_some() { self.shown } else { 0 }, black: outcome.as_ref().map_or((0, 0), |o| (o.lengths.head, o.lengths.tail)) };
        if let Some(p) = self.play.as_mut() && p.shows == want { if let Some(o) = &outcome { p.retrim(trim, o); } self.trouble = None; return }
        // the same file in the other view goes on where it was
        let old = self.play.take().filter(|p| p.shows.path == want.path).map(|p| (p.frame_of_file(), p.t.is_playing()));
        // a scripted run makes no sound, whatever was set
        let s = Sound { looping: self.settings.bool(set::LOOP), muted: self.settings.bool(set::MUTED) || std::env::var_os("MT_DEMO").is_some(), volume: self.settings.float(set::VOLUME) as f32 };
        let r = match &outcome { Some(o) => Play::result(want, trim, o, self.hw.clone(), &s), None => Play::source(want, trim, (f.first.unwrap_or(-1), f.last.unwrap_or(-1)), self.hw.clone(), &s) };
        match r {
            Ok(mut p) => { if let Some((at, playing)) = old { p.go_to(at); if playing { p.t.play(); } } self.clips.only_ends_of = p.program.clone(); self.clips.selected = None; self.scrub.fit(); self.play = Some(p); self.trouble = None; }
            Err(e) => { self.presenter.engine.clear_picture(); self.trouble = Some(format!("This file cannot be played: {e}.")); }
        }
        self.dirty = true;
    }
    fn act(&mut self, a: Action) {
        if a == Action::ToggleFullscreen { self.asks.push(Ask::Fullscreen); return }
        if matches!(a, Action::Screenshot | Action::ScreenshotToClipboard | Action::CycleBackground | Action::AnnotationUndo | Action::AnnotationRedo) { return }
        let at = self.at(); let Some(p) = self.play.as_mut() else { return };
        match (a, p.shows.view) {
            // in Result the points are the program's ends: the frame under the playhead becomes the first or the last
            (Action::SetInPoint | Action::SetOutPoint | Action::ClearInOut, View::Result) => { let n = p.frame_of_file(); let Some(i) = at else { return }; let f = &mut self.model.files[i]; match a { Action::SetInPoint => { let l = f.last.filter(|l| n < *l); f.set_points(Some(n), l) } Action::SetOutPoint => { let s = f.first.filter(|s| n > *s); f.set_points(s, Some(n)) } _ => f.set_points(None, None) } }
            _ => { p.act(a); if p.shows.view == View::Source && let Some(i) = at { let (a, b) = p.points(); self.model.files[i].set_points(a, b); } }
        }
        if let Some(p) = self.play.as_ref() { let (l, m, v) = (p.t.loop_enabled(), p.t.audio.is_muted(), p.t.audio.volume() as f64); self.settings.set_bool(set::LOOP, l); self.settings.set_bool(set::MUTED, m); self.settings.set_float(set::VOLUME, v); let _ = self.settings.save_if_dirty(); }
        self.dirty = true;
    }
    fn state(&self) -> ScrubState { let Some(p) = &self.play else { return Default::default() }; let t = &p.t; ScrubState { frames: t.frame_count(), fps: t.rate().as_f64(), current: t.current_frame(), in_point: t.in_point(), out_point: t.out_point(), playing: t.is_playing(), scrubbing: t.is_scrubbing(), cached: None } }
    pub fn set_view(&mut self, v: View) { if self.view != v { self.view = v; self.dirty = true; } }
    pub fn set_tab(&mut self, v: Tab) { if self.tab != v { self.tab = v; if v == Tab::Queue && let Some(p) = self.play.as_mut() { p.t.pause(); } self.dirty = true; } }
    fn show_delivery(&mut self, i: usize) { self.blur(); self.shown = i; self.sync_fields(); self.dirty = true; }
    fn rate(&self) -> Option<Rate> { self.at().and_then(|i| self.model.files[i].facts()).map(|f| f.source.rate) }
    /// The settings of the delivery shown, into their controls.
    fn sync_fields(&mut self) {
        let d = &self.model.wanted[self.shown].delivery; let r = self.rate().unwrap_or(Rate::new(24, 1)); self.sound.selected = SOUNDS.iter().position(|s| s.0 == d.sound).unwrap_or(0);
        self.head.set(d.head.frames(r)); self.tail.set(d.tail.map_or(self.model.own_tail, |p| p.frames(r))); if self.dither.on != d.dither { self.dither = Switch::new(d.dither); }
    }
    fn set_black(&mut self, head: Option<i64>, tail: Option<i64>) { let d = &mut self.model.wanted[self.shown].delivery; if let Some(n) = head { d.head = Pad::Frames(n as u32); } if let Some(n) = tail { d.tail = Some(Pad::Frames(n as u32)); } self.dirty = true; }
    fn blur(&mut self) { let (a, b) = (self.head.blur(), self.tail.blur()); if a.is_some() || b.is_some() { self.set_black(a, b); } }
    fn enqueue(&mut self) { self.blur(); let n = self.model.files.len() * self.model.chosen().len(); match self.model.add_to_queue() { Ok(t) => { self.line.add(t); self.file = None; self.table.sel.resize(0); self.say(&if n == 1 { "1 output is in the queue.".to_string() } else { format!("{n} outputs are in the queue.") }, ToastKind::Positive); } Err(e) => self.say(&e, ToastKind::Notice) } }

    // ---- input -----------------------------------------------------------------------------------------------------------
    pub fn pointer_event(&mut self, e: &Event) {
        let now = Instant::now(); let s = self.scale(); if let Some(p) = e.pos() { self.pointer = p; } self.dirty = true;
        let size = self.window.surface_size(); let bounds = Rect::new(0.0, 0.0, size.width as f64, size.height as f64); self.toast.event(e);
        if self.fullscreen { if matches!(e, Event::Down { button: min_ui::Button::Primary, .. }) { self.act(Action::TogglePlayback); } return }
        for (i, tab) in [Tab::Prepare, Tab::Queue].into_iter().enumerate() { if self.tabs[i].event(e, now) == min_ui::Response::Clicked { self.set_tab(tab); } }
        if self.tab == Tab::Queue { self.queue_event(e, now); return self.point_at(None) }
        // an open menu has the pointer to itself
        if self.sound.is_open() { let (c, _, _) = self.sound.event(e, now, &mut self.fonts, bounds, s); if let Some(i) = c { self.model.wanted[self.shown].delivery.sound = SOUNDS[i].0; } return }
        if let Event::Down { x, y, .. } = *e { if !self.head.hit(x, y) && !self.tail.hit(x, y) { self.blur(); } self.table.focused = self.table.hit(x, y); }

        // what holds the pointer keeps it: a drag over another panel is still that drag
        let grabbed = self.scrub.is_pressed() || self.scrub.is_panning() || self.bar.is_pressed() || self.clips.is_pressed();
        if !grabbed {
            for (i, v) in [View::Source, View::Result].into_iter().enumerate() { if self.views[i].event(e, now) == min_ui::Response::Clicked { self.set_view(v); } }
            if self.add.event(e, now).0 { self.asks.push(Ask::AddFiles); } if self.choose.event(e, now).0 { self.asks.push(Ask::ChooseFolder); } if self.queue.event(e, now).0 { self.enqueue(); return }
            if self.same.event(e, now).0 && let Some(from) = self.at() { let to: Vec<usize> = self.table.sel.iter().collect(); let short = self.model.trim_like(from, &to); if short.is_empty() { self.say(&format!("{} files have the same trim now.", to.len()), ToastKind::Positive); } else { self.say(&format!("Too short for this trim, left as they were: {}", short.join(", ")), ToastKind::Notice); } }
            let src = self.rows(); let (ev, _) = self.table.event(e, &src, self.mods, now); for v in ev { if matches!(v, ViewEvent::SelectionChanged | ViewEvent::Activated(_)) && let Some(c) = self.table.sel.cursor.filter(|c| self.table.sel.is_selected(*c)) { self.show_file(c); } }
            let (c, _, _) = self.sound.event(e, now, &mut self.fonts, bounds, s); if let Some(i) = c { self.model.wanted[self.shown].delivery.sound = SOUNDS[i].0; }
            let (h, _) = self.head.event(e, &mut self.fonts); let (l, _) = self.tail.event(e, &mut self.fonts); if h.is_some() || l.is_some() { self.set_black(h, l); }
            if self.dither.enabled && let (Some(on), _) = self.dither.event(e, now) { self.model.wanted[self.shown].delivery.dither = on; }
            self.hover = e.pos().and_then(|(x, y)| self.hits.iter().find(|h| h.0.contains(kurbo::Point::new(x, y))).map(|h| h.1));
            if matches!(e, Event::Down { button: min_ui::Button::Primary, .. }) { match self.hover { Some(Hit::Tick(i)) => { let w = &mut self.model.wanted[i]; w.on = !w.on; } Some(Hit::Show(i)) => self.show_delivery(i), None => {} } }
            if let Event::Down { x, y, button: min_ui::Button::Primary } = *e && self.viewport.contains(kurbo::Point::new(x, y)) { if self.play.is_some() { self.act(Action::TogglePlayback); } else if self.model.files.is_empty() { self.asks.push(Ask::AddFiles); } }
        }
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
    fn point_at(&mut self, c: Option<CursorIcon>) { let c = c.unwrap_or(if self.tab == Tab::Prepare && self.table.resizing() { CursorIcon::ColResize } else { CursorIcon::Default }); if c != self.cursor { self.cursor = c; self.window.set_cursor(Cursor::Icon(c)); } }
    fn clip_cmd(&mut self, c: BarCmd) {
        let Some(i) = self.at() else { return }; let f = &mut self.model.files[i]; let mut t = f.trim();
        match c {
            BarCmd::TrimHead { new_source_in, .. } => { t.first = new_source_in; f.set_trim(t); }
            BarCmd::TrimTail { new_source_out, .. } => { t.end = new_source_out; f.set_trim(t); }
            BarCmd::Seek(n) => if let Some(p) = self.play.as_mut() { p.t.seek_to_frame(n as i32); },
            _ => {}
        }
        if let Some(p) = self.play.as_mut() { p.t.end_edit_preview(); }
    }
    pub fn wheel(&mut self, dy: f64) { let now = Instant::now(); let (x, y) = self.pointer; self.dirty = true; if self.tab == Tab::Queue { self.q_bar.wheel(-dy, now); return } if self.table.hit(x, y) { self.table.wheel(-dy, now); } else if self.scrub.hit(x, y) || self.clips.hit(x, y) { let st = self.state(); let (s, pan) = (self.scale(), self.alt); self.scrub.wheel(x, dy, pan, &st, s); } }
    /// `raw`: the key as the transport's table takes it; keys are told both when they go down and when they come up.
    pub fn key(&mut self, k: &KeyEvent, raw: Option<qcv_player::Key>, down: bool, repeat: bool) {
        use min_ui::{Key, Named}; self.dirty = true;
        if down && self.tab == Tab::Prepare && (self.head.focused() || self.tail.focused()) {
            if k.cmd && let Key::Char(c) = &k.key { let f = if self.head.focused() { &mut self.head.field } else { &mut self.tail.field }; match c.to_lowercase().as_str() { "c" | "x" => { if let Some(t) = f.copy(c.eq_ignore_ascii_case("x"), &mut self.fonts) { crate::clipboard::set(&t); } return } "v" => { if let Some(t) = crate::clipboard::get() { f.paste(&t, &mut self.fonts); } return } "a" => { f.select_all(&mut self.fonts); return } _ => {} } }
            if self.head.focused() { if let Some(n) = self.head.key(k, &mut self.fonts) { self.set_black(Some(n), None); } } else if let Some(n) = self.tail.key(k, &mut self.fonts) { self.set_black(None, Some(n)); }
            return
        }
        if down && !repeat && k.cmd { match &k.key { Key::Char(c) if c == "1" => return self.set_tab(Tab::Prepare), Key::Char(c) if c == "2" => return self.set_tab(Tab::Queue), Key::Char(c) if c.eq_ignore_ascii_case("o") => { self.asks.push(Ask::AddFiles); return } Key::Named(Named::Enter) => return self.enqueue(), _ => {} } }
        if self.tab != Tab::Prepare { return }
        if down && k.key == Key::Named(Named::Escape) { if self.fullscreen { self.asks.push(Ask::Fullscreen); } self.sound.close(); return }
        if down && k.key == Key::Named(Named::Tab) { let v = if self.view == View::Source { View::Result } else { View::Source }; return self.set_view(v) }
        if down && self.table.focused && !self.fullscreen {
            if matches!(k.key, Key::Named(Named::Up | Named::Down)) || (k.cmd && matches!(&k.key, Key::Char(c) if c.eq_ignore_ascii_case("a"))) { let src = self.rows(); self.table.key(k, &src, Instant::now()); if let Some(c) = self.table.sel.cursor { self.show_file(c); } return }
            if matches!(k.key, Key::Named(Named::Delete | Named::Backspace)) { return self.remove_selected() }
        }
        let m = qcv_player::Mods { shift: self.mods.shift, ctrl: self.mods.cmd, alt: self.alt, keypad: false }; if let Some(a) = raw.and_then(|r| qcv_player::map_key(r, m, down, repeat)) { self.act(a); }
    }

    // ---- drawing -----------------------------------------------------------------------------------------------------------
    fn rows(&self) -> Rows {
        Rows(self.model.files.iter().map(|f| { let l = match &f.look { Look::Looking => "\u{2026}".into(), Look::Failed(_) => "Cannot be read".into(), Look::Ready(x) => { let r = x.source.rate; if f.is_trimmed() { format!("{} of {}", model::short(f.trim().frames(), r), model::short(x.source.frames, r)) } else { model::short(x.source.frames, r) } } }; (f.name.clone(), l, f.facts().is_none()) }).collect())
    }
    pub fn animating(&self) -> bool { let now = Instant::now(); self.play.as_ref().is_some_and(|p| p.busy()) && self.tab == Tab::Prepare || self.table.animating(now) || (self.tab == Tab::Queue && self.q_bar.animating(now)) || self.toast.is_shown() || self.sound.animating(now) || [&self.tabs[0], &self.tabs[1], &self.views[0], &self.views[1]].iter().any(|b| b.animating(now)) || [&self.add, &self.same, &self.choose, &self.queue].iter().any(|b| b.animating(now)) || self.bar.next_change(now).is_some() }
    /// The picture of this moment, and the interface when something in it changed.
    pub fn redraw(&mut self) {
        let size = self.window.surface_size(); let (w, h) = (size.width as f64, size.height as f64); if w < 1.0 || h < 1.0 { return } let now = Instant::now(); let s = self.scale();
        while let Ok((p, r)) = self.looked.1.try_recv() { self.model.looked(&p, r); self.dirty = true; }
        self.sync_player();
        if let Some(p) = self.play.as_mut() { match p.t.tick(now) { Some(f) => { if let Err(e) = self.presenter.engine.show(&f.frame) { log::warn!("{e}"); } p.landed = true; } None => p.t.idle_refresh() } }
        self.bar.points = if self.view == View::Result { self.at().map(|i| { let f = &self.model.files[i]; (f.first.is_some(), f.last.is_some()) }) } else { None };
        self.bar.sync(self.play.as_ref().map(|p| &p.t as &dyn qcv_player::Playback), now); let st = self.state();
        if self.bar.tick(now) | self.toast.tick(now) | (!self.fullscreen && self.scrub.follow(&st, s)) { self.dirty = true; }
        let (tab, shown) = (self.tab, (st.current, st.playing)); if self.drawn != shown { self.drawn = shown; self.dirty = true; }
        let quiet = !self.dirty && !self.table.animating(now) && !(self.tab == Tab::Queue && self.q_bar.animating(now)) && !self.toast.is_shown() && ![&self.tabs[0], &self.tabs[1], &self.views[0], &self.views[1]].iter().any(|b| b.animating(now)) && ![&self.add, &self.same, &self.choose, &self.queue].iter().any(|b| b.animating(now));
        if !quiet {
            self.dirty = false; let mut scene = Scene::new();
            if self.fullscreen { self.viewport = Rect::new(0.0, 0.0, w, h); } else { self.paint_tabs(&mut scene, w, s, now); if tab == Tab::Prepare { self.paint_prepare(&mut scene, w, h, s, now, &st); } else { self.paint_queue(&mut scene, w, h, s, now); } }
            self.paint_frame_of_picture(&mut scene, s);
            let all = Rect::new(0.0, 0.0, w, h); self.toast.paint(&mut scene, &mut self.fonts, if self.fullscreen { all } else { self.middle }, s, now);
            if tab == Tab::Prepare && !self.fullscreen { self.sound.paint_menu(&mut scene, &mut self.fonts, s); self.bar.paint_tooltip(&mut scene, &mut self.fonts, s, all, now); }
            *self.layer.scene_mut() = scene; self.layer.render(&self.presenter.engine.device, &self.presenter.engine.queue);
        }
        let win = self.window.clone(); self.presenter.draw(|| win.pre_present_notify());
    }
    fn text(&mut self, scene: &mut Scene, text: &str, x: f64, y: f64, size: f32, bold: bool, c: min_theme::Color, max: f64) -> f64 {
        let l = self.fonts.layout_fit(text, Family::Sans, size * self.scale() as f32, if bold { t::FONT_WEIGHT_BOLD } else { t::FONT_WEIGHT_REGULAR } as f32, paint::color(c), max.max(1.0)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, y - l.height() as f64 / 2.0))); l.width() as f64
    }
    /// Text over several lines; returns its height.
    fn lines(&mut self, scene: &mut Scene, text: &str, x: f64, y: f64, c: min_theme::Color, max: f64) -> f64 { let l = self.fonts.layout_width(text, Family::Sans, t::DETAIL_SIZE_M * self.scale() as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(c), Some(max as f32)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, y))); l.height() as f64 }

    fn paint_tabs(&mut self, scene: &mut Scene, w: f64, s: f64, now: Instant) {
        paint::rect(scene, Rect::new(0.0, 0.0, w, TABS * s), t::BACKGROUND_LAYER_1_COLOR); let mut x = PAD * s;
        for (i, b) in self.tabs.iter_mut().enumerate() { b.selected = (i == 1) == (self.tab == Tab::Queue); let (bw, bh) = b.measure(&mut self.fonts, s); b.rect = Rect::new(x, (TABS * s - bh) / 2.0, x + bw, (TABS * s + bh) / 2.0); b.paint(scene, &mut self.fonts, s, now); x += bw + 4.0 * s; }
        // how far the queue is, wherever one is
        let (done, all) = self.line.count(); if all > 0 { let p = self.line.tasks.iter().filter(|t| !t.is_over()).map(|t| self.line.progress(t) * t.outputs.len() as f64).sum::<f64>() / all as f64; let cy = TABS * s / 2.0; let bx = w - PAD * s - 160.0 * s; min_ui::progress::bar(scene, Rect::new(bx, cy - min_ui::progress::height(s) / 2.0, w - PAD * s, cy + min_ui::progress::height(s) / 2.0), p, min_ui::progress::Tone::Neutral);
            let l = self.fonts.layout(&format!("{done} of {all}"), Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((bx - 12.0 * s - l.width() as f64, cy - l.height() as f64 / 2.0))); }
        paint::hline(scene, 0.0, w, TABS * s - s, s, t::DIVIDER_COLOR);
    }
    fn paint_prepare(&mut self, scene: &mut Scene, w: f64, h: f64, s: f64, now: Instant, st: &ScrubState) {
        let top = TABS * s; let (lx, rx) = ((LEFT * s).min(w * 0.3), w - (RIGHT * s).min(w * 0.32)); let (ink, sub) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT); let pad = PAD * s; self.hits.clear();
        paint::rect(scene, Rect::new(0.0, top, lx, h), t::BACKGROUND_LAYER_1_COLOR); paint::rect(scene, Rect::new(rx, top, w, h), t::BACKGROUND_LAYER_1_COLOR);
        self.middle = Rect::new(lx, top, rx, h);

        // ---- left: the files
        let place = |b: &mut TextButton, f: &mut Fonts, x1: f64, cy: f64| { let (bw, bh) = b.measure(f, s); b.rect = Rect::new(x1 - bw, cy - bh / 2.0, x1, cy + bh / 2.0); };
        let n = self.model.files.len(); self.text(scene, &match n { 0 => "No files".to_string(), 1 => "1 file".into(), n => format!("{n} files") }, pad, top + HEAD * s / 2.0, t::BODY_SIZE_S, true, ink, lx);
        place(&mut self.add, &mut self.fonts, lx - pad, top + HEAD * s / 2.0); self.add.paint(scene, &mut self.fonts, s, now);
        let many = self.table.sel.count() > 1; let foot = if many { HEAD * s } else { 0.0 }; let src = self.rows(); self.table.sort = (usize::MAX, true); self.table.layout(Rect::new(0.0, top + HEAD * s, lx, h - foot), n, s); if n > 0 { self.table.paint(scene, &mut self.fonts, &src, now); }
        if many { let r = self.at().is_some_and(|i| self.model.files[i].is_trimmed()); self.same.enabled = r; self.same.rect = Rect::new(pad, h - foot + 10.0 * s, lx - pad, h - foot + 34.0 * s); self.same.paint(scene, &mut self.fonts, s, now); } else { self.same.rect = Rect::ZERO; }

        // ---- right: the deliveries
        self.text(scene, "Deliveries", rx + pad, top + HEAD * s / 2.0, t::BODY_SIZE_S, true, ink, 200.0 * s); let mut y = top + HEAD * s;
        for i in 0..self.model.wanted.len() {
            let r = Rect::new(rx, y, w, y + ROW * s); let (on, name, what) = { let d = &self.model.wanted[i]; (d.on, d.delivery.name.clone(), model::summary(&d.delivery)) };
            let hot = matches!(self.hover, Some(Hit::Show(k) | Hit::Tick(k)) if k == i); if i == self.shown { paint::rect(scene, r, t::NEUTRAL_SELECTED_BACKGROUND_COLOR_DEFAULT); } else if hot { paint::rect(scene, r, t::SELECTION_BACKGROUND_COLOR); }
            let c = checkbox::size(s); let b = Rect::new(rx + pad, r.center().y - c / 2.0, rx + pad + c, r.center().y + c / 2.0); checkbox::paint_box(scene, &mut self.fonts, b, Some(on), true, self.hover == Some(Hit::Tick(i)), s);
            let tx = b.x1 + 10.0 * s; self.text(scene, &name, tx, r.y0 + 16.0 * s, t::BODY_SIZE_S, true, if on { ink } else { sub }, w - tx - pad); self.text(scene, &what, tx, r.y0 + 33.0 * s, t::DETAIL_SIZE_S, false, sub, w - tx - pad);
            self.hits.push((Rect::new(rx, r.y0, tx - 2.0 * s, r.y1), Hit::Tick(i))); self.hits.push((r, Hit::Show(i))); y = r.y1;
        }
        paint::hline(scene, rx, w, y + 8.0 * s, s, t::DIVIDER_COLOR); y += 24.0 * s; self.sync_fields();
        let fx = rx + 124.0 * s; let fh = t::FIELD_HEIGHT_S as f64 * s; let step = 34.0 * s;
        self.text(scene, "Sound", rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); self.sound.rect = Rect::new(fx, y, w - pad, y + fh); self.sound.paint(scene, &mut self.fonts, s, now); y += step;
        for (name, head) in [("Black before", true), ("Black after", false)] { self.text(scene, name, rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); let f = if head { &mut self.head } else { &mut self.tail }; f.layout(&mut self.fonts, Rect::new(fx, y, fx + 84.0 * s, y + fh), s); f.paint(scene, &mut self.fonts, s); self.text(scene, "frames", fx + 94.0 * s, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 80.0 * s); y += step; }
        let at = self.at(); let eight = at.and_then(|i| self.model.outcome(i, self.shown).ok()).is_some_and(|o| o.picked.to_8_bits); self.dither.enabled = eight;
        if eight { self.text(scene, "Dithering", rx + pad, y + fh / 2.0, t::DETAIL_SIZE_M, false, sub, 100.0 * s); let (sw, sh) = Switch::size(s); self.dither.rect = Rect::new(fx, y + (fh - sh) / 2.0, fx + sw, y + (fh + sh) / 2.0); self.dither.paint(scene, s, now); y += step; } else { self.dither.rect = Rect::ZERO; }
        if let Some(i) = at { y += 4.0 * s; for (tone, text) in self.model.notes(i, self.shown) { y += self.lines(scene, &text, rx + pad, y, if tone == Tone::Wrong { t::NEGATIVE_CONTENT_COLOR_DEFAULT } else { sub }, w - rx - 2.0 * pad) + 8.0 * s; } }

        // where they go, and the button
        let bh = 32.0 * s; let by = h - pad - bh; let sy = by - 26.0 * s; let oy = sy - 34.0 * s; paint::rect(scene, Rect::new(rx, oy - 26.0 * s, w, h), t::BACKGROUND_LAYER_1_COLOR); paint::hline(scene, rx, w, oy - 26.0 * s, s, t::DIVIDER_COLOR);
        place(&mut self.choose, &mut self.fonts, w - pad, oy); self.choose.paint(scene, &mut self.fonts, s, now); let room = self.choose.rect.x0 - rx - 2.0 * pad;
        let to = self.model.folder.as_ref().map(|f| f.file_name().map_or(f.to_string_lossy().into_owned(), |n| n.to_string_lossy().into_owned())); self.text(scene, &to.map_or("No folder chosen".into(), |f| format!("Save to {f}")), rx + pad, oy, t::BODY_SIZE_S, false, ink, room);
        let (files, ds) = (n, self.model.chosen().len()); let stop = self.model.obstacle(); let words = |n: usize, one: &str, more: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {more}") };
        let line = match &stop { Some(w) => w.clone(), None => format!("{} in {}: {}", words(files, "file", "files"), words(ds, "delivery", "deliveries"), words(files * ds, "output", "outputs")) }; self.text(scene, &line, rx + pad, sy, t::DETAIL_SIZE_M, false, sub, w - rx - 2.0 * pad);
        self.queue.enabled = stop.is_none(); self.queue.rect = Rect::new(rx + pad, by, w - pad, by + bh); self.queue.paint(scene, &mut self.fonts, s, now);

        // ---- middle: the views, the picture, the bars
        paint::rect(scene, Rect::new(lx, top, rx, top + HEAD * s), t::BACKGROUND_LAYER_2_COLOR); let mut x = lx + pad;
        for (i, b) in self.views.iter_mut().enumerate() { b.selected = (i == 1) == (self.view == View::Result); let (bw, bh) = b.measure(&mut self.fonts, s); b.rect = Rect::new(x, top + (HEAD * s - bh) / 2.0, x + bw, top + (HEAD * s + bh) / 2.0); b.paint(scene, &mut self.fonts, s, now); x += bw + 4.0 * s; }
        let about = at.and_then(|i| { let f = &self.model.files[i]; let x = f.facts()?; let r = x.source.rate; Some(match self.view { View::Source => format!("{} x {}  \u{b7}  {} fps", x.source.picture.width, x.source.picture.height, model::rate_text(r)), View::Result => { let o = self.model.outcome(i, self.shown).ok()?; format!("{}  \u{b7}  {} x {}  \u{b7}  {}", self.model.wanted[self.shown].delivery.name, o.picked.width, o.picked.height, model::length(o.lengths.total(), r)) } }) });
        if let Some(a) = about { self.text(scene, &a, x + 12.0 * s, top + HEAD * s / 2.0, t::DETAIL_SIZE_M, false, sub, rx - x - 28.0 * s); }
        let (strip, tb, sc, cb) = (t::STATUS_STRIP_HEIGHT as f64 * s, t::TRANSPORT_BAR_HEIGHT as f64 * s, t::SCRUBBER_HEIGHT as f64 * s, ClipBar::height(s)); let y0 = h - strip - tb - sc - cb; self.viewport = Rect::new(lx, top + HEAD * s, rx, y0);
        paint::rect(scene, Rect::new(lx, y0, rx, h), t::BACKGROUND_LAYER_1_COLOR); paint::hline(scene, lx, rx, y0, s, t::DIVIDER_COLOR);
        if let (Some(p), Some(i)) = (&self.play, at) {
            // the file's own timecode under the playhead; in Result the output's, which counts back through the black
            let facts = self.model.files[i].facts(); let r = p.t.rate(); let tc = facts.and_then(|f| f.timecode.clone()); let f = TimecodeFormatter::new(r.num as i32, r.den as i32, tc.as_deref().is_some_and(|t| t.contains(';'))); let zero = tc.as_deref().map_or(0, |t| f.parse(t).max(0)) as i64;
            let n = if self.view == View::Source { st.current as i64 } else { self.model.files[i].trim().first + st.current as i64 - p.t.timeline.tracks[0].clips.iter().take_while(|c| Some(&c.id) != p.program.as_ref()).map(|c| c.duration).sum::<i64>() };
            let now_tc = if zero + n >= 0 { f.format((zero + n) as i32) } else { format!("-{}", f.format((-(zero + n)) as i32)) }; let (a, b) = (format!("Frame {} / {}", st.current, st.frames), now_tc);
            let trim = self.model.files[i].trim(); let kept = format!("{} kept", model::length(trim.frames(), r)); let cy = y0 + strip / 2.0;
            let aw = self.mono(scene, &a, lx + pad, cy, ink); self.mono(scene, &b, lx + pad + aw.max(150.0 * s) + 24.0 * s, cy, ink); let l = self.fonts.layout(&kept, Family::Mono, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((rx - pad - l.width() as f64, cy - l.height() as f64 / 2.0)));
        }
        paint::hline(scene, lx, rx, y0 + strip, s, t::DIVIDER_COLOR); self.bar.x0 = lx; self.bar.layout(&mut self.fonts, rx - lx, y0 + strip, s); self.bar.paint(scene, &mut self.fonts, s, now);
        let sr = Rect::new(lx, y0 + strip + tb, rx, y0 + strip + tb + sc); self.scrub.layout(sr, s); self.clips.rect = Rect::new(lx, sr.y1, rx, sr.y1 + cb); scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &Rect::new(lx, sr.y0, rx, h)); self.scrub.paint(scene, &mut self.fonts, s, st, &[]);
        if self.view == View::Result && let Some(tl) = self.play.as_ref().map(|p| &p.t.timeline) { self.clips.paint(scene, &mut self.fonts, tl, &self.scrub, st, s); } scene.pop_layer();
        paint::rect(scene, Rect::new(lx - s, top, lx, h), t::DIVIDER_COLOR); paint::rect(scene, Rect::new(rx, top, rx + s, h), t::DIVIDER_COLOR);
    }
    fn mono(&mut self, scene: &mut Scene, text: &str, x: f64, cy: f64, c: min_theme::Color) -> f64 { let l = self.fonts.layout(text, Family::Mono, t::DETAIL_SIZE_M * self.scale() as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(c)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, cy - l.height() as f64 / 2.0))); l.width() as f64 }
    /// Where the picture goes. In Result the output's whole frame is drawn, its bars and its edge.
    fn paint_frame_of_picture(&mut self, scene: &mut Scene, s: f64) {
        let v = self.viewport; let ground = t::BACKGROUND_PASTEBOARD_COLOR; if self.tab == Tab::Queue && !self.fullscreen { self.presenter.engine.set_place(Some([-10.0, -10.0, 1.0, 1.0])); return }
        let sub = t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT; let shows = self.play.as_ref().is_some_and(|p| p.landed); let canvas = self.play.as_ref().and_then(|p| p.canvas);
        if !shows {
            paint::rect(scene, v, ground); let text = if let Some(e) = &self.trouble { e.clone() } else if self.model.files.is_empty() { "Drop files here".into() } else { String::new() };
            if !text.is_empty() { let l = self.fonts.layout_width(&text, Family::Sans, t::HEADING_SIZE_S * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub), Some((v.width() * 0.7) as f32)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((v.center().x - l.width() as f64 / 2.0, v.center().y - l.height() as f64 / 2.0))); }
        } else if let Some(((cw, ch), p)) = canvas {
            let m = if self.fullscreen { 0.0 } else { 20.0 * s }; let k = ((v.width() - 2.0 * m) / cw as f64).min((v.height() - 2.0 * m) / ch as f64).max(0.001); let (w, h) = (cw as f64 * k, ch as f64 * k); let c = Rect::new(v.center().x - w / 2.0, v.center().y - h / 2.0, v.center().x + w / 2.0, v.center().y + h / 2.0);
            self.presenter.engine.set_place(Some([(c.x0 + p.x as f64 * k) as f32, (c.y0 + p.y as f64 * k) as f32, (p.width as f64 * k) as f32, (p.height as f64 * k) as f32]));
            if !self.fullscreen { for r in [Rect::new(v.x0, v.y0, v.x1, c.y0), Rect::new(v.x0, c.y1, v.x1, v.y1), Rect::new(v.x0, c.y0, c.x0, c.y1), Rect::new(c.x1, c.y0, v.x1, c.y1)] { paint::rect(scene, r, t::BACKGROUND_LAYER_2_COLOR); } }
        } else { self.presenter.engine.set_place(Some([v.x0 as f32, v.y0 as f32, v.width() as f32, v.height() as f32])); }
        if self.drop { for r in [Rect::new(v.x0, v.y0, v.x1, v.y0 + 2.0 * s), Rect::new(v.x0, v.y1 - 2.0 * s, v.x1, v.y1), Rect::new(v.x0, v.y0, v.x0 + 2.0 * s, v.y1), Rect::new(v.x1 - 2.0 * s, v.y0, v.x1, v.y1)] { paint::rect(scene, r, t::ACCENT_VISUAL_COLOR); } }
    }
    /// A button of the queue's rows; returns where it begins.
    fn chip(&mut self, scene: &mut Scene, text: &str, x1: f64, cy: f64, s: f64, hit: QHit) -> f64 {
        let l = self.fonts.layout(text, Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_BOLD as f32, paint::color(t::NEUTRAL_CONTENT_COLOR_DEFAULT)); let w = l.width() as f64 + 20.0 * s; let r = Rect::new(x1 - w, cy - 12.0 * s, x1, cy + 12.0 * s);
        let on = self.q_hover == Some(hit); paint::rounded(scene, r, 12.0 * s, if on { t::NEUTRAL_SELECTED_BACKGROUND_COLOR_HOVER } else { t::NEUTRAL_SUBTLE_BACKGROUND_COLOR_DEFAULT }); min_ui::fonts::draw_layout(scene, &l, Affine::translate((r.x0 + 10.0 * s, cy - l.height() as f64 / 2.0)));
        self.q_hits.insert(0, (r, hit)); r.x0 - 6.0 * s
    }
    fn paint_queue(&mut self, scene: &mut Scene, w: f64, h: f64, s: f64, now: Instant) {
        let top = TABS * s; let (ink, sub, bad) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT, t::NEGATIVE_CONTENT_COLOR_DEFAULT); let pad = PAD * s; paint::rect(scene, Rect::new(0.0, top, w, h), t::BACKGROUND_LAYER_1_COLOR); self.middle = Rect::new(0.0, top, w, h); self.q_hits.clear();
        let n = self.line.tasks.len();
        if n == 0 { let l = self.fonts.layout("Nothing is in the queue", Family::Sans, t::HEADING_SIZE_S * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub)); min_ui::fonts::draw_layout(scene, &l, Affine::translate(((w - l.width() as f64) / 2.0, (top + h) / 2.0))); return }
        self.text(scene, &if n == 1 { "1 task".to_string() } else { format!("{n} tasks") }, pad, top + HEAD * s / 2.0, t::BODY_SIZE_S, true, ink, 300.0 * s);
        let finished = self.line.tasks.iter().any(|t| t.outputs.iter().all(|o| matches!(o.state, State::Done { .. })));
        let view = Rect::new(0.0, top + HEAD * s, w, h); let (head, row) = (64.0 * s, 32.0 * s); let open = |me: &Ui, i: usize| !me.closed.contains(&me.line.tasks[i].id);
        let tall: f64 = (0..n).map(|i| head + if open(self, i) { self.line.tasks[i].outputs.len() as f64 * row + 8.0 * s } else { 0.0 } + 8.0 * s).sum(); self.q_bar.set(view, tall + pad, s); let mut y = view.y0 - self.q_bar.offset;
        scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &view);
        for i in 0..n {
            let opened = open(self, i); let k = self.line.tasks[i].outputs.len(); let body = if opened { k as f64 * row + 8.0 * s } else { 0.0 }; let card = Rect::new(pad, y, w - pad - 8.0 * s, y + head + body); y = card.y1 + 8.0 * s; if card.y1 < view.y0 || card.y0 > view.y1 { continue }
            paint::rounded(scene, card, t::CORNER_RADIUS_MEDIUM_DEFAULT as f64 * s, t::BACKGROUND_LAYER_2_COLOR); let hr = Rect::new(card.x0, card.y0, card.x1, card.y0 + head); self.q_hits.push((hr, QHit::Toggle(i)));
            let (name, folder, over, some) = { let t = &self.line.tasks[i]; let c = |f: fn(&State) -> bool| t.outputs.iter().filter(|o| f(&o.state)).count(); (t.name.clone(), t.folder.clone(), t.is_over(), (c(|s| matches!(s, State::Done { .. })), c(|s| matches!(s, State::Failed { .. })), c(|s| matches!(s, State::Stopped)))) };
            let cy = hr.y0 + 24.0 * s; let mut x1 = hr.x1 - 12.0 * s; x1 = self.chip(scene, "Remove", x1, cy, s, QHit::Remove(i));
            if over { x1 = self.chip(scene, "Edit and Add Again", x1, cy, s, QHit::Back(i)); if some.1 + some.2 > 0 { x1 = self.chip(scene, "Try Again", x1, cy, s, QHit::Again(i)); } } else { x1 = self.chip(scene, "Stop", x1, cy, s, QHit::Stop(i)); }
            let tx = hr.x0 + 34.0 * s; if let Some(l) = self.fonts.icon(if opened { "caret-down" } else { "caret-right" }, 12.0 * s as f32, paint::color(sub)) { min_ui::fonts::draw_layout(scene, &l, Affine::translate((hr.x0 + 12.0 * s, cy - l.height() as f64 / 2.0))); }
            let nw = self.text(scene, &name, tx, cy, t::BODY_SIZE_M, true, ink, (x1 - tx) * 0.5); let mut what = format!("{} of {k} done", some.0); if some.1 > 0 { what += &format!("  \u{b7}  {} failed", some.1); } if some.2 > 0 { what += &format!("  \u{b7}  {} stopped", some.2); } what += &format!("  \u{b7}  {}", std::path::Path::new(&folder).file_name().map_or(folder.clone(), |f| f.to_string_lossy().into_owned()));
            self.text(scene, &what, tx + nw + 14.0 * s, cy, t::DETAIL_SIZE_M, false, if some.1 > 0 { bad } else { sub }, x1 - tx - nw - 28.0 * s);
            let p = self.line.progress(&self.line.tasks[i]); min_ui::progress::bar(scene, Rect::new(tx, hr.y0 + 46.0 * s, hr.x1 - 12.0 * s, hr.y0 + 46.0 * s + min_ui::progress::height(s)), p, if some.1 > 0 && over { min_ui::progress::Tone::Negative } else { min_ui::progress::Tone::Neutral });
            if !opened { continue }
            for j in 0..k {
                let r = Rect::new(card.x0, hr.y1 + j as f64 * row, card.x1, hr.y1 + (j + 1) as f64 * row); if r.y1 < view.y0 || r.y0 > view.y1 { continue } let cy = r.center().y;
                let (file, deliv, state, left) = { let t = &self.line.tasks[i]; let o = &t.outputs[j]; (t.item(&o.item).map_or(String::new(), |i| i.path.rsplit(['/', '\\']).next().unwrap_or("").to_string()), t.delivery(&o.delivery).map_or(String::new(), |d| d.name.clone()), o.state.clone(), (self.line.left(o), self.line.running.get(&o.id).map_or(0, |r| r.of))) };
                let (c1, c2, c3) = (tx, tx + (r.width() - 46.0 * s) * 0.30, tx + (r.width() - 46.0 * s) * 0.48); self.text(scene, &file, c1, cy, t::DETAIL_SIZE_M, false, ink, c2 - c1 - 12.0 * s); self.text(scene, &deliv, c2, cy, t::DETAIL_SIZE_M, false, sub, c3 - c2 - 12.0 * s); let end = r.x1 - 12.0 * s;
                match state {
                    State::Waiting => { self.text(scene, "Waiting", c3, cy, t::DETAIL_SIZE_M, false, sub, end - c3); }
                    State::Stopped => { self.text(scene, "Stopped", c3, cy, t::DETAIL_SIZE_M, false, sub, end - c3); }
                    State::Running { frames } => { let f = if left.1 > 0 { frames as f64 / left.1 as f64 } else { 0.0 }; let bx = end - 210.0 * s; min_ui::progress::bar(scene, Rect::new(c3, cy - min_ui::progress::height(s) / 2.0, bx, cy + min_ui::progress::height(s) / 2.0), f, min_ui::progress::Tone::Neutral); self.text(scene, &format!("{:.0} %{}", f * 100.0, left.0.map_or(String::new(), |l| format!("  \u{b7}  {}", model::left(l)))), bx + 12.0 * s, cy, t::DETAIL_SIZE_M, false, ink, 196.0 * s); }
                    State::Done { file } => { let x = self.chip(scene, if cfg!(target_os = "macos") { "Show in Finder" } else { "Show in Explorer" }, end, cy, s, QHit::Reveal(i, j)); self.text(scene, &file.rsplit(['/', '\\']).next().unwrap_or("").to_string(), c3, cy, t::DETAIL_SIZE_M, false, ink, x - c3 - 12.0 * s); }
                    State::Failed { why } => { self.text(scene, &why, c3, cy, t::DETAIL_SIZE_M, false, bad, end - c3); }
                }
            }
        }
        scene.pop_layer(); self.q_bar.paint(scene, now); if finished { self.chip(scene, "Clear Finished", w - pad - 8.0 * s, top + HEAD * s / 2.0, s, QHit::Clear); }
    }
    fn queue_event(&mut self, e: &Event, now: Instant) {
        if self.q_bar.event(e, now).0 { return } let top = (TABS + HEAD) * self.scale();
        // a row scrolled under the head is not there
        self.q_hover = e.pos().and_then(|(x, y)| self.q_hits.iter().find(|(r, h)| r.contains(kurbo::Point::new(x, y)) && (*h == QHit::Clear || y >= top)).map(|h| h.1));
        if !matches!(e, Event::Down { button: min_ui::Button::Primary, .. }) { return }
        match self.q_hover {
            Some(QHit::Toggle(i)) => { let id = self.line.tasks[i].id.clone(); if !self.closed.remove(&id) { self.closed.insert(id); } }
            Some(QHit::Stop(i)) => self.line.stop(i), Some(QHit::Again(i)) => self.line.try_again(i), Some(QHit::Remove(i)) => self.line.remove(i), Some(QHit::Clear) => self.line.clear_finished(),
            Some(QHit::Back(i)) => { let t = self.line.tasks[i].clone(); let paths = self.model.take_back(&t); self.add_files(paths); self.look_again(); }
            Some(QHit::Reveal(i, j)) => if let State::Done { file } = &self.line.tasks[i].outputs[j].state { if std::path::Path::new(file).exists() { reveal(file); } else { self.say("The file is not there any more.", ToastKind::Notice); } }, None => {}
        }
        self.q_hover = None;
    }
    /// What the workers said; called whenever one speaks, whether the window shows or not.
    pub fn work(&mut self) { if self.line.poll() { self.dirty = true; } }

    // ---- scripted looks (`MT_DEMO`) ------------------------------------------------------------------------------------------
    pub fn demo(&mut self, line: &str) {
        let (cmd, arg) = line.split_once(' ').unwrap_or((line, "")); let s = self.scale(); let n = |i: usize| arg.split_whitespace().nth(i).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
        match cmd {
            "add" => self.add_files(arg.split('|').map(String::from).collect()), "select" => self.select(n(0) as usize), "view" => self.set_view(if arg == "result" { View::Result } else { View::Source }), "tab" => self.set_tab(if arg == "queue" { Tab::Queue } else { Tab::Prepare }), "deliver" => self.show_delivery(n(0) as usize), "tick" => { let w = &mut self.model.wanted[n(0) as usize]; w.on = !w.on; self.dirty = true; }
            "seek" => if let Some(p) = self.play.as_mut() { p.t.seek_to_frame(n(0) as i32); }, "in" => self.act(Action::SetInPoint), "out" => self.act(Action::SetOutPoint), "play" => self.act(Action::TogglePlayback),  "black" => self.set_black(Some(n(0) as i64), Some(n(1) as i64)), "folder" => self.set_folder(arg.into()), "enqueue" => self.enqueue(), "all" => { self.table.sel.select_all(); self.dirty = true; } "same" => { let to: Vec<usize> = self.table.sel.iter().collect(); if let Some(i) = self.at() { self.model.trim_like(i, &to); } self.dirty = true; }
            "move" => self.pointer_event(&Event::Move { x: n(0) * s, y: n(1) * s }), "down" => self.pointer_event(&Event::Down { x: n(0) * s, y: n(1) * s, button: min_ui::Button::Primary }), "up" => self.pointer_event(&Event::Up { x: n(0) * s, y: n(1) * s, button: min_ui::Button::Primary }),
            "click" => { let (x, y) = (n(0) * s, n(1) * s); for e in [Event::Move { x, y }, Event::Down { x, y, button: min_ui::Button::Primary }, Event::Up { x, y, button: min_ui::Button::Primary }] { self.pointer_event(&e); } }
            "queue" => for t in &self.line.tasks { eprintln!("MT_DEMO: {} {:?}", t.name, t.outputs.iter().map(|o| (o.uses, &o.state)).collect::<Vec<_>>()); },
            "say" => { let i = self.at(); eprintln!("MT_DEMO: trim {:?}  frame {}  shown {:?}", i.map(|i| self.model.files[i].item.trim), self.state().current, self.play.as_ref().map(|p| (&p.shows, p.t.stats.loops, p.t.stats.dropped))); }
            "shot" => { if let Some((px, w, h)) = self.presenter.capture_window() { let o = |v: f32| { let v = v.clamp(0.0, 1.0); ((if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }) * 255.0 + 0.5) as u8 }; let b: Vec<u8> = px.chunks(4).flat_map(|c| [o(c[0]), o(c[1]), o(c[2])]).collect(); if let Ok(f) = std::fs::File::create(arg) { let mut e = png::Encoder::new(std::io::BufWriter::new(f), w, h); e.set_color(png::ColorType::Rgb); e.set_depth(png::BitDepth::Eight); let _ = e.write_header().and_then(|mut w| w.write_image_data(&b)); eprintln!("MT_DEMO: wrote {arg}"); } } }
            _ => eprintln!("MT_DEMO: {line}?"),
        }
    }
}

/// The player's frames and decoders go before the graphics card does: on Windows a frame released while Direct3D is being
/// taken down is a fault (as QCView does at its end).
impl Drop for Ui { fn drop(&mut self) { self.presenter.engine.clear_picture(); if let Some(p) = self.play.take() { p.t.retire(); } qcv_player::wait_retired(std::time::Duration::from_secs(3)); self.hw = None; } }
