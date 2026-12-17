//! A task: one press of *Add to queue*. It carries copies of its deliveries, so editing one later changes nothing that is
//! queued. Trims are frames of the source, counted from 0.
use crate::{delivery::{Delivery, Pad}, sound::Channel, Rate};
use serde::{Deserialize, Serialize};

/// The program: from `first` up to and not including `end`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trim { pub first: i64, pub end: i64 }
impl Trim { pub fn frames(&self) -> i64 { self.end - self.first } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String, pub path: String,
    /// `None` = all of it
    #[serde(default)] pub trim: Option<Trim>,
    /// black for this file alone, over the delivery's
    #[serde(default)] pub head: Option<Pad>, #[serde(default)] pub tail: Option<Pad>,
    /// the pair chosen by hand when the file does not name its channels
    #[serde(default)] pub stereo: Option<(Channel, Channel)>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State { Waiting, Running { frames: i64 }, Done { file: String }, Failed { why: String }, Stopped }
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
    pub format: u32, pub id: String, pub name: String, /// where the outputs go
    pub folder: String, pub items: Vec<Item>, pub deliveries: Vec<Delivery>, pub outputs: Vec<Output>,
    /// the person's tail when the task was made, used where neither file nor delivery says one
    pub own_tail: Pad,
}

/// An output's length, in frames of its rate: black, program, black.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lengths { pub head: i64, pub program: i64, pub tail: i64 }
impl Lengths { pub fn total(&self) -> i64 { self.head + self.program + self.tail } }

impl Item { pub fn new(path: &str) -> Item { Item { id: new_id(), path: path.into(), trim: None, head: None, tail: None, stereo: None } } }
fn new_id() -> String { uuid::Uuid::new_v4().simple().to_string() }

/// The file's own black wins, then the delivery's, then (the tail only) the person's.
pub fn lengths(item: &Item, d: &Delivery, own_tail: Pad, rate: Rate, source_frames: i64) -> Result<Lengths, String> {
    let t = item.trim.unwrap_or(Trim { first: 0, end: source_frames });
    if t.first < 0 || t.frames() <= 0 || t.end > source_frames { return Err("The in and out points are not inside this file.".into()) }
    Ok(Lengths { head: item.head.unwrap_or(d.head).frames(rate), program: t.frames(), tail: item.tail.or(d.tail).unwrap_or(own_tail).frames(rate) })
}
/// One trim for many files, by frames from the start and from the end of each. A file too short for it is told, not changed.
pub fn trim_by(from_start: i64, from_end: i64, source_frames: i64) -> Option<Trim> {
    let t = Trim { first: from_start.max(0), end: source_frames - from_end.max(0) }; (t.frames() > 0).then_some(t)
}

impl Task {
    pub fn new(name: &str, folder: &str, items: Vec<Item>, deliveries: Vec<Delivery>, own_tail: Pad) -> Task {
        let outputs = items.iter().flat_map(|i| deliveries.iter().map(|d| Output { id: new_id(), item: i.id.clone(), delivery: d.id.clone(), uses: Uses::default(), state: State::Waiting })).collect();
        Task { format: 1, id: new_id(), name: name.into(), folder: folder.into(), items, deliveries, outputs, own_tail }
    }
    /// After a restart or a crash: what was running begins again.
    pub fn resume(&mut self) { for o in &mut self.outputs { if matches!(o.state, State::Running { .. }) { o.state = State::Waiting; } } }
    /// *Try Again*: what failed or was stopped, not what is done.
    pub fn try_again(&mut self) { for o in &mut self.outputs { if matches!(o.state, State::Failed { .. } | State::Stopped) { o.state = State::Waiting; } } }
    pub fn stop(&mut self) { for o in &mut self.outputs { if matches!(o.state, State::Waiting | State::Running { .. }) { o.state = State::Stopped; } } }
    pub fn is_over(&self) -> bool { self.outputs.iter().all(|o| !matches!(o.state, State::Waiting | State::Running { .. })) }
    pub fn next(&self) -> Option<&Output> { self.outputs.iter().find(|o| o.state == State::Waiting) }
    /// The next output there is room for: one whose kind is not busy to its limit waits for nobody behind it.
    pub fn next_for(&self, room: impl Fn(Uses) -> bool) -> Option<&Output> { self.outputs.iter().find(|o| o.state == State::Waiting && room(o.uses)) }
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
        t.outputs[0].state = State::Done { file: "a.mov".into() }; t.outputs[1].state = State::Failed { why: "disk full".into() }; t.items[0].trim = Some(Trim { first: 3, end: 9 });
        assert_eq!(serde_json::from_str::<Task>(&serde_json::to_string(&t).unwrap()).unwrap(), t);
    }
    #[test] fn restart_stop_and_try_again() {
        let mut t = task(); t.outputs[0].state = State::Done { file: "a".into() }; t.outputs[1].state = State::Running { frames: 40 }; t.outputs[2].state = State::Failed { why: "x".into() };
        t.resume(); assert_eq!(t.next().unwrap().id, t.outputs[1].id); t.stop(); assert!(t.is_over()); assert!(matches!(t.outputs[2].state, State::Failed { .. }));
        t.try_again(); assert!(matches!(t.outputs[0].state, State::Done { .. })); assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).count(), 5);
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
