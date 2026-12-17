//! A task, which people see as a batch: files dropped together, what is to be made of them, and where it goes. It is one from
//! the moment the files are dropped; *Start* only lets it run (the owner, 2026-12-17: there is no pool of files before the
//! queue). It carries copies of its deliveries, so editing a preset changes nothing here. Trims are frames of the source, counted from 0.
use crate::{delivery::{Delivery, Pad}, sound::Channel, Rate};
use serde::{Deserialize, Serialize};

/// The program: from `first` up to and not including `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trim { pub first: i64, pub end: i64 }
impl Trim { pub fn frames(&self) -> i64 { self.end - self.first } }

/// A file's color: QCView's chain as it keeps one (`engine` = `minColor` or `ocio`), or a LUT alone (`engine` = `lut`,
/// `path`), under the name people chose it by. What the chain means is `mt-encode`'s affair.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Look { pub name: String, pub chain: serde_json::Map<String, serde_json::Value> }
impl Look {
    pub fn lut(path: &str) -> Look { let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string(); let mut chain = serde_json::Map::new(); chain.insert("engine".into(), "lut".into()); chain.insert("path".into(), path.into()); Look { name, chain } }
}
/// The file has a color and this delivery applies it. Nothing is ever colored by itself.
pub fn colors(i: &Item, d: &Delivery) -> bool { d.color && !d.is_whole_command() && i.color.is_some() }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String, pub path: String,
    /// where it was below the folder that was dropped, `a/b`; its outputs go to the same place below theirs
    #[serde(default, skip_serializing_if = "String::is_empty")] pub sub: String,
    /// `None` = all of it
    #[serde(default)] pub trim: Option<Trim>,
    /// black for this file alone, over the delivery's
    #[serde(default)] pub head: Option<Pad>, #[serde(default)] pub tail: Option<Pad>,
    /// the pair chosen by hand when the file does not name its channels
    #[serde(default)] pub stereo: Option<(Channel, Channel)>,
    /// `None` = as it is
    #[serde(default, skip_serializing_if = "Option::is_none")] pub color: Option<Look>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State { Waiting, Running { frames: i64 }, Done { file: String, #[serde(default)] bytes: u64 }, Failed { why: String } }
/// What an output keeps busy, which says how many of its kind run side by side.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Uses { /// frames are copied
    Disk, /// the media hardware encodes
    Hardware, #[default] Processor }
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Output { pub id: String, pub item: String, pub delivery: String, #[serde(default)] pub uses: Uses, #[serde(flatten)] pub state: State }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub format: u32, pub id: String, /// empty: named after its files
    pub name: String, /// its outputs are made as there is room for them
    #[serde(default)] pub started: bool, /// where the outputs go
    pub folder: String, pub items: Vec<Item>, pub deliveries: Vec<Delivery>, pub outputs: Vec<Output>,
    /// the person's tail when the task was made, used where neither file nor delivery says one
    pub own_tail: Pad,
    /// the color files get that are added later: the one chosen for the batch as a whole
    #[serde(default, skip_serializing_if = "Option::is_none")] pub color: Option<Look>,
}

/// An output's length, in frames of its rate: black, program, black.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lengths { pub head: i64, pub program: i64, pub tail: i64 }
impl Lengths { pub fn total(&self) -> i64 { self.head + self.program + self.tail } }

impl Item { pub fn new(path: &str) -> Item { Item { id: new_id(), path: path.into(), sub: String::new(), trim: None, head: None, tail: None, stereo: None, color: None } } }
fn new_id() -> String { uuid::Uuid::new_v4().simple().to_string() }

/// The file's own black wins, then the delivery's, then (the tail only) the person's.
pub fn lengths(item: &Item, d: &Delivery, own_tail: Pad, rate: Rate, source_frames: i64) -> Result<Lengths, String> {
    let t = item.trim.unwrap_or(Trim { first: 0, end: source_frames });
    if t.first < 0 || t.frames() <= 0 || t.end > source_frames { return Err("The in and out points are not inside this file.".into()) }
    if let crate::delivery::Codec::Command { lines, .. } = &d.encode && crate::options::is_whole(lines) { return Ok(Lengths { head: 0, program: if crate::options::knows_trim(lines) { t.frames() } else { source_frames }, tail: 0 }) }
    Ok(Lengths { head: item.head.unwrap_or(d.head).frames(rate), program: t.frames(), tail: item.tail.or(d.tail).unwrap_or(own_tail).frames(rate) })
}
/// One trim for many files, by frames from the start and from the end of each. A file too short for it is told, not changed.
pub fn trim_by(from_start: i64, from_end: i64, source_frames: i64) -> Option<Trim> {
    let t = Trim { first: from_start.max(0), end: source_frames - from_end.max(0) }; (t.frames() > 0).then_some(t)
}

impl Task {
    pub fn new(name: &str, folder: &str, items: Vec<Item>, deliveries: Vec<Delivery>, own_tail: Pad) -> Task {
        let mut t = Task { format: 1, id: new_id(), name: name.into(), started: false, folder: folder.into(), items, deliveries, outputs: vec![], own_tail, color: None }; t.settle(); t
    }
    /// What it is called: its own name, or its files'.
    pub fn title(&self) -> String {
        if !self.name.is_empty() { return self.name.clone() } let n = |i: &Item| { let f = i.path.rsplit(['/', '\\']).next().unwrap_or("").to_string(); f.rsplit_once('.').map_or(f.clone(), |(s, _)| s.to_string()) };
        match &self.items[..] { [] => "Empty".into(), [a] => n(a), [a, rest @ ..] => format!("{} and {} more", n(a), rest.len()) }
    }
    /// One output for every file in every delivery, in that order: those that are there stay as they are, those whose file or
    /// delivery is gone go, new ones wait.
    pub fn settle(&mut self) {
        let mut old = std::mem::take(&mut self.outputs);
        for i in &self.items { for d in &self.deliveries { self.outputs.push(match old.iter().position(|o| o.item == i.id && o.delivery == d.id) { Some(k) => old.swap_remove(k), None => Output { id: new_id(), item: i.id.clone(), delivery: d.id.clone(), uses: Uses::default(), state: State::Waiting } }); } }
        if self.is_over() { self.started = false; }
    }
    /// A file's trim changed, or a delivery's settings: what was made of it is made again, as a new version.
    pub fn again_for(&mut self, of: impl Fn(&Output) -> bool) { for o in &mut self.outputs { if of(o) { o.state = State::Waiting; } } }
    /// A file is in a batch once. False: it was there.
    pub fn add(&mut self, path: &str) -> bool { self.add_below(path, "") }
    pub fn add_below(&mut self, path: &str, sub: &str) -> bool { if self.items.iter().any(|i| i.path == path) { return false } self.items.push(Item { sub: sub.into(), color: self.color.clone(), ..Item::new(path) }); self.settle(); true }
    /// A color for these files, or for all of them and those that come later (`None`). What was made with another is made again.
    pub fn set_color(&mut self, of: Option<&[String]>, look: Option<Look>) {
        if of.is_none() { self.color = look.clone(); } let mut changed = vec![];
        for i in self.items.iter_mut().filter(|i| of.is_none_or(|o| o.contains(&i.id))) { if i.color != look { i.color = look.clone(); changed.push(i.id.clone()); } }
        let apply: Vec<String> = self.deliveries.iter().filter(|d| d.color && !d.is_whole_command()).map(|d| d.id.clone()).collect(); self.again_for(|o| changed.contains(&o.item) && apply.contains(&o.delivery));
    }
    /// The same files, trims and deliveries as a batch of its own, which waits.
    pub fn another(&self) -> Task { let mut t = Task { id: new_id(), started: false, outputs: vec![], ..self.clone() }; for i in &mut t.items { i.id = new_id(); } t.settle(); t }
    /// Where a file's outputs go.
    pub fn place_of(&self, i: &Item) -> String { if i.sub.is_empty() { self.folder.clone() } else { i.sub.split('/').fold(std::path::PathBuf::from(&self.folder), |p, s| p.join(s)).to_string_lossy().into_owned() } }
    /// Change a delivery's settings, here and nowhere else.
    pub fn set_delivery(&mut self, d: Delivery) { if let Some(x) = self.deliveries.iter_mut().find(|x| x.id == d.id) && *x != d { let id = d.id.clone(); *x = d; self.again_for(|o| o.delivery == id); } }
    /// After a restart or a crash: what was running begins again.
    pub fn resume(&mut self) { for o in &mut self.outputs { if matches!(o.state, State::Running { .. }) { o.state = State::Waiting; } } }
    /// *Start*: what waits, and what failed before.
    pub fn start(&mut self) { for o in &mut self.outputs { if matches!(o.state, State::Failed { .. }) { o.state = State::Waiting; } } self.started = !self.is_over(); }
    pub fn stop(&mut self) { self.resume(); self.started = false; }
    /// Nothing waits and nothing runs.
    pub fn is_over(&self) -> bool { self.outputs.iter().all(|o| !matches!(o.state, State::Waiting | State::Running { .. })) }
    pub fn all_done(&self) -> bool { !self.outputs.is_empty() && self.outputs.iter().all(|o| matches!(o.state, State::Done { .. })) }
    /// The next output there is room for: one whose kind is not busy to its limit waits for nobody behind it.
    pub fn next_for(&self, room: impl Fn(Uses) -> bool) -> Option<&Output> { if !self.started { return None } self.outputs.iter().find(|o| o.state == State::Waiting && room(o.uses)) }
    /// How far all of it is, 0 to 1: every output counts the same.
    pub fn progress(&self, frames_of: impl Fn(&Output) -> Option<i64>) -> f64 { let n = self.outputs.len().max(1) as f64; self.outputs.iter().map(|o| match o.state { State::Done { .. } => 1.0, State::Running { frames } => frames_of(o).map_or(0.0, |t| (frames as f64 / t.max(1) as f64).min(1.0)), _ => 0.0 }).sum::<f64>() / n }
    pub fn item(&self, id: &str) -> Option<&Item> { self.items.iter().find(|i| i.id == id) }
    pub fn delivery(&self, id: &str) -> Option<&Delivery> { self.deliveries.iter().find(|d| d.id == id) }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn task() -> Task { Task::new("Spring", "/out", vec![Item::new("/a.mov"), Item::new("/b.mov")], Delivery::built_in()[..3].to_vec(), Pad::Frames(2)) }
    #[test] fn every_file_gets_every_delivery_and_json_keeps_it_all() {
        let mut t = task(); assert_eq!(t.outputs.len(), 6);
        t.outputs[0].state = State::Done { file: "a.mov".into(), bytes: 0 }; t.outputs[1].state = State::Failed { why: "disk full".into() }; t.items[0].trim = Some(Trim { first: 3, end: 9 });
        assert_eq!(serde_json::from_str::<Task>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
    }
    #[test] fn start_stop_and_start_again() {
        let mut t = task(); assert!(!t.started && t.next_for(|_| true).is_none(), "nothing runs before Start"); t.start(); t.outputs[0].state = State::Done { file: "a".into(), bytes: 0 }; t.outputs[1].state = State::Running { frames: 40 }; t.outputs[2].state = State::Failed { why: "x".into() };
        t.resume(); assert_eq!(t.next_for(|_| true).unwrap().id, t.outputs[1].id); t.stop(); assert!(!t.started && !t.is_over()); t.start(); assert!(t.started && matches!(t.outputs[0].state, State::Done { .. })); assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).count(), 5);
        for o in &mut t.outputs { o.state = State::Done { file: "a".into(), bytes: 0 }; } t.start(); assert!(!t.started && t.all_done(), "nothing to start");
    }
    #[test] fn a_batch_changes_and_keeps_what_is_made() {
        let mut t = task(); assert_eq!(t.title(), "Spring"); t.name.clear(); assert_eq!(t.title(), "a and 1 more"); for o in &mut t.outputs { o.state = State::Done { file: "x".into(), bytes: 0 }; } let kept: Vec<String> = t.outputs.iter().map(|o| o.id.clone()).collect();
        assert!(!t.add("/a.mov") && t.add("/c.mov")); assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).count(), 3); assert!(kept.iter().all(|k| t.outputs.iter().any(|o| o.id == *k)));
        // a delivery less, one changed: the others stay made
        t.deliveries.remove(0); t.settle(); assert_eq!(t.outputs.len(), 6); let d = Delivery { head: Pad::Frames(5), ..t.deliveries[0].clone() }; let id = d.id.clone(); t.set_delivery(d.clone()); assert!(t.outputs.iter().filter(|o| o.delivery == id).all(|o| o.state == State::Waiting)); assert_eq!(t.outputs.iter().filter(|o| matches!(o.state, State::Done { .. })).count(), 2);
        for o in &mut t.outputs { o.state = State::Done { file: "x".into(), bytes: 0 }; } t.set_delivery(d); assert!(t.all_done(), "the same settings change nothing"); let first = t.items[0].id.clone(); t.again_for(|o| o.item == first); assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).count(), 2);
    }
    #[test] fn another_batch_of_the_same() {
        let mut t = task(); t.add_below("/d/x/y/c.mov", "x/y"); t.items[0].trim = Some(Trim { first: 1, end: 5 }); for o in &mut t.outputs { o.state = State::Done { file: "x".into(), bytes: 5 }; } t.started = true; let n = t.another(); assert!(n.id != t.id && !n.started && n.items[0].id != t.items[0].id && n.items[0].trim == t.items[0].trim && n.outputs.iter().all(|o| o.state == State::Waiting)); assert_eq!(n.outputs.len(), 9);
        assert_eq!(std::path::Path::new(&t.place_of(&t.items[2])), std::path::Path::new("/out/x/y")); assert_eq!(t.place_of(&t.items[0]), "/out");
    }
    #[test] fn a_color_is_the_files_and_a_delivery_may_leave_it() {
        let mut t = task(); for o in &mut t.outputs { o.state = State::Done { file: "x".into(), bytes: 0 }; } t.deliveries[1].color = false; let look = Look::lut("/luts/show.cube"); assert_eq!(look.name, "show.cube");
        let a = t.items[0].id.clone(); t.set_color(Some(&[a.clone()]), Some(look.clone())); assert!(colors(&t.items[0], &t.deliveries[0]) && !colors(&t.items[0], &t.deliveries[1]) && !colors(&t.items[1], &t.deliveries[0]));
        assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).map(|o| (o.item == a, o.delivery == t.deliveries[1].id)).collect::<Vec<_>>(), vec![(true, false), (true, false)], "what leaves the color stays made");
        // for the batch: every file, and the ones that come
        t.set_color(None, Some(look.clone())); t.add("/c.mov"); assert!(t.items.iter().all(|i| i.color.as_ref() == Some(&look))); t.set_color(None, None); assert!(t.items.iter().all(|i| i.color.is_none()));
        assert_eq!(serde_json::from_str::<Task>(&serde_json::to_string(&t).unwrap()).unwrap(), t); let old: Delivery = serde_json::from_str(&serde_json::to_string(&t.deliveries[0]).unwrap().replace("\"apply_color\":true", "\"color\":\"as_is\"")).unwrap(); assert!(old.color, "a preset from before applies it");
    }
    #[test] fn whose_black_wins() {
        let r = Rate::new(25, 1); let mut i = Item::new("a"); let mut d = Delivery::built_in().remove(0); let l = |i: &Item, d: &Delivery| lengths(i, d, Pad::Frames(2), r, 100).unwrap();
        assert_eq!(l(&i, &d), Lengths { head: 0, program: 100, tail: 2 });
        d.tail = Some(Pad::NONE); d.head = Pad::Seconds(1.0); assert_eq!(l(&i, &d), Lengths { head: 25, program: 100, tail: 0 });
        i.tail = Some(Pad::Frames(4)); i.trim = Some(Trim { first: 10, end: 20 }); let x = l(&i, &d); assert_eq!((x.program, x.tail, x.total()), (10, 4, 39));
    }
    #[test] fn bad_trims() {
        let d = &Delivery::built_in()[0]; for (first, end) in [(5, 5), (9, 3), (-1, 5), (0, 101)] { let i = Item { trim: Some(Trim { first, end }), ..Item::new("a") }; assert!(lengths(&i, d, Pad::NONE, Rate::new(25, 1), 100).is_err()); }
        assert_eq!(trim_by(48, 10, 100), Some(Trim { first: 48, end: 90 })); assert_eq!(trim_by(60, 40, 100), None);
    }
}
