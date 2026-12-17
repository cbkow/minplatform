//! What Prepare holds: the files with their trims, the deliveries, where the outputs go. No window in here.
use mt_encode::Facts;
use mt_task::{delivery::{Codec, Delivery, Pad, ProRes, Size}, sound::{self, Plan, SoundChoice}, task::{self, Item, Lengths, Task, Trim, Uses}, way::{self, Picked, Way}, Rate};
use qcv_timeline::{Clip, ClipMediaKind, MediaInfo, SourceMode, Timeline, Track, TRACK_A};
use std::path::PathBuf;

pub enum Look { Looking, Ready(Box<Facts>), Failed(String) }
/// A file. In and out are its first and last frame kept, as QCView has them; each can be there without the other.
pub struct File { pub item: Item, pub name: String, pub look: Look, pub first: Option<i64>, pub last: Option<i64> }
impl File {
    pub fn facts(&self) -> Option<&Facts> { match &self.look { Look::Ready(f) => Some(f), _ => None } }
    pub fn frames(&self) -> i64 { self.facts().map_or(0, |f| f.source.frames) }
    pub fn trim(&self) -> Trim { Trim { first: self.first.unwrap_or(0), end: self.last.map_or(self.frames(), |l| l + 1) } }
    pub fn is_trimmed(&self) -> bool { self.facts().is_some() && self.trim() != (Trim { first: 0, end: self.frames() }) }
    /// The whole file again is no trim.
    pub fn set_trim(&mut self, t: Trim) { let n = self.frames(); self.first = (t.first > 0).then_some(t.first); self.last = (t.end < n).then_some(t.end - 1); self.keep(); }
    fn keep(&mut self) { self.item.trim = self.is_trimmed().then(|| self.trim()); }
    pub fn set_points(&mut self, first: Option<i64>, last: Option<i64>) { self.first = first; self.last = last; self.keep(); }
}

/// A delivery in the list: wanted or not. What is changed here is this list's, until presets can be saved.
pub struct Wanted { pub delivery: Delivery, pub on: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone { Plain, Wrong }
/// The program as one clip between its black, and how it is made.
pub struct Outcome { pub timeline: Timeline, pub program: String, pub lengths: Lengths, pub picked: Picked }

#[derive(Default)]
pub struct Model { pub files: Vec<File>, pub wanted: Vec<Wanted>, pub folder: Option<PathBuf>, pub own_tail: i64 }

/// `00:01:05:12`, counted from nothing, at the rate's whole number of frames.
pub fn length(frames: i64, rate: Rate) -> String { let r = (rate.as_f64().round() as i64).max(1); let s = frames.max(0) / r; format!("{:02}:{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60, frames.max(0) % r) }
/// What is left, as people say it.
pub fn left(seconds: f64) -> String { let s = seconds.round() as i64; if s < 60 { format!("{} s left", s.max(1)) } else { format!("{} min left", (s + 30) / 60) } }
/// `0:30`, or `1:02:03` from an hour on.
pub fn short(frames: i64, rate: Rate) -> String { let s = (frames as f64 / rate.as_f64().max(1.0)).round() as i64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }
pub fn rate_text(r: Rate) -> String { let f = r.as_f64(); if r.den == 1 { r.num.to_string() } else { format!("{f:.3}").trim_end_matches('0').trim_end_matches('.').to_string() } }

impl Model {
    pub fn new() -> Model { let on = ["builtin-prores-422hq", "builtin-h264"]; Model { wanted: Delivery::built_in().into_iter().map(|d| Wanted { on: on.contains(&d.id.as_str()), delivery: d }).collect(), ..Default::default() } }
    /// A file is in the list once. Returns the place of each path given, new or not.
    pub fn add(&mut self, path: &str) -> (usize, bool) {
        if let Some(i) = self.files.iter().position(|f| f.item.path == path) { return (i, false) }
        let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_string();
        self.files.push(File { item: Item::new(path), name, look: Look::Looking, first: None, last: None }); (self.files.len() - 1, true)
    }
    pub fn looked(&mut self, path: &str, r: Result<Facts, String>) { if let Some(f) = self.files.iter_mut().find(|f| f.item.path == path) { f.look = match r { Ok(x) => Look::Ready(Box::new(x)), Err(e) => Look::Failed(e) }; } }

    /// One trim for other files: the same frames off the front and off the back. Files too short for it keep theirs and are named.
    pub fn trim_like(&mut self, from: usize, to: &[usize]) -> Vec<String> {
        let t = self.files[from].trim(); let (front, back) = (t.first, self.files[from].frames() - t.end); let mut short = vec![];
        for &i in to { if i == from { continue } let f = &mut self.files[i]; if f.facts().is_none() { continue } match task::trim_by(front, back, f.frames()) { Some(t) => f.set_trim(t), None => short.push(f.name.clone()) } }
        short
    }

    fn tail(&self) -> Pad { Pad::Frames(self.own_tail.max(0) as u32) }
    /// The output as it will be: what Result plays.
    pub fn outcome(&self, file: usize, delivery: usize) -> Result<Outcome, String> {
        let f = &self.files[file]; let d = &self.wanted[delivery].delivery; let facts = f.facts().ok_or("")?; let s = &facts.source;
        let picked = way::pick(s, d)?; let lengths = task::lengths(&f.item, d, self.tail(), s.rate, s.frames)?; let t = f.trim();
        let (w, h) = mt_task::shape::own_size(&s.picture);
        let m = MediaInfo { id: f.item.id.clone(), name: f.name.clone(), path: f.item.path.clone(), kind: ClipMediaKind::Video, rate: s.rate, duration: s.frames, width: w, height: h, has_audio: !facts.tracks.is_empty(), sequence_pattern: String::new(), sequence_start_frame: 1, sequence_end_frame: 1, sequence_exr_layer: String::new(), sequence_missing: vec![] };
        let program = Clip { id: format!("program-{}", f.item.id), name: m.name.clone(), duration: t.frames(), source_in: t.first, source_out: t.end, source_duration: m.duration, source_rate: m.rate, source_width: w, source_height: h, has_audio: m.has_audio, media_path: m.path, media_item_id: m.id, ..Clip::empty() };
        let id = program.id.clone(); let mut track = Track::video(TRACK_A, false);
        if lengths.head > 0 { track.clips.push(Clip::black(lengths.head, s.rate, w, h)); } track.clips.push(program); if lengths.tail > 0 { track.clips.push(Clip::black(lengths.tail, s.rate, w, h)); }
        let mut timeline = Timeline { name: f.name.clone(), mode: SourceMode::Playlist, rate: s.rate, canvas_width: picked.width, canvas_height: picked.height, tracks: vec![track], ..Default::default() };
        timeline.recompute_contiguous_start_times(TRACK_A);
        Ok(Outcome { timeline, program: id, lengths, picked })
    }
    /// What the person should know about this file in this delivery, in sentences; `Wrong` = it cannot be made.
    pub fn notes(&self, file: usize, delivery: usize) -> Vec<(Tone, String)> {
        let f = &self.files[file]; let d = &self.wanted[delivery].delivery; let mut v = vec![];
        let facts = match &f.look { Look::Looking => return v, Look::Failed(e) => return vec![(Tone::Wrong, e.clone())], Look::Ready(x) => x };
        match self.outcome(file, delivery) {
            Err(e) => v.push((Tone::Wrong, e)),
            Ok(o) => {
                if o.picked.way == Way::Copy { v.push((Tone::Plain, if o.lengths.head + o.lengths.tail > 0 { "The program's frames are copied untouched; only the black is made.".into() } else { "The frames are copied untouched.".into() })); }
                if o.picked.way == Way::Copy && o.lengths.head + o.lengths.tail > 0 && matches!(facts.source.scan, way::Scan::TopFirst | way::Scan::BottomFirst) { v.push((Tone::Wrong, "This file is interlaced; black cannot be added to it for now.".into())); }
                if !o.picked.not_copied.is_empty() { v.push((Tone::Plain, format!("The frames are encoded again. {}", o.picked.not_copied.join(" ")))); }
            }
        }
        match sound::plan(&facts.tracks, d.sound, f.item.stereo, d.encode.container()) {
            Plan::None => v.push((Tone::Plain, "This file has no sound.".into())), Plan::No(e) => v.push((Tone::Wrong, e.into())),
            Plan::Pick { channels } => v.push((Tone::Wrong, format!("This file has {channels} channels without names, so its stereo pair cannot be found. Keep the sound as it is."))),
            Plan::Tracks { aac: true } if facts.tracks.iter().any(|t| t.pcm) => v.push((Tone::Plain, "The sound is compressed to AAC: an MP4 holds no uncompressed sound.".into())),
            _ => {}
        }
        v
    }
    pub fn chosen(&self) -> Vec<usize> { (0..self.wanted.len()).filter(|&i| self.wanted[i].on).collect() }
    /// Why nothing can be added to the queue yet.
    pub fn obstacle(&self) -> Option<String> {
        if self.files.is_empty() { return Some("Add a file first.".into()) }
        if self.files.iter().any(|f| matches!(f.look, Look::Looking)) { return Some("The files are still being read.".into()) }
        let on = self.chosen(); if on.is_empty() { return Some("Tick a delivery.".into()) }
        for i in 0..self.files.len() { for &d in &on { if let Some((_, why)) = self.notes(i, d).into_iter().find(|n| n.0 == Tone::Wrong) { return Some(format!("{}: {why}", self.files[i].name)) } } }
        if self.folder.is_none() { return Some("Choose where the files go.".into()) }
        None
    }
    /// What making it keeps busy.
    fn uses(&self, file: usize, delivery: usize) -> Uses { match self.outcome(file, delivery) { Ok(o) if o.picked.way == Way::Copy => Uses::Disk, Ok(_) if cfg!(target_os = "macos") && matches!(self.wanted[delivery].delivery.encode, Codec::Prores { .. }) => Uses::Hardware, _ => Uses::Processor } }
    /// A queued task's files back into the list, with their trims, its deliveries and its folder. The task stays what it was.
    pub fn take_back(&mut self, t: &Task) -> Vec<String> {
        for i in &t.items { let at = self.add(&i.path).0; let f = &mut self.files[at]; f.item = Item { id: f.item.id.clone(), ..i.clone() }; f.first = i.trim.map(|t| t.first).filter(|n| *n > 0); f.last = i.trim.map(|t| t.end - 1); }
        for w in &mut self.wanted { w.on = false; } for d in &t.deliveries { match self.wanted.iter_mut().find(|w| w.delivery.id == d.id) { Some(w) => *w = Wanted { delivery: d.clone(), on: true }, None => self.wanted.push(Wanted { delivery: d.clone(), on: true }) } }
        self.folder = Some(t.folder.clone().into()); t.items.iter().map(|i| i.path.clone()).collect()
    }
    /// All files, every ticked delivery, as one task. The files leave the list: they are the queue's now.
    pub fn add_to_queue(&mut self) -> Result<Task, String> {
        if let Some(w) = self.obstacle() { return Err(w) }
        let items: Vec<Item> = self.files.iter().map(|f| f.item.clone()).collect(); let ds = self.chosen().iter().map(|&i| self.wanted[i].delivery.clone()).collect();
        let name = match items.len() { 1 => self.files[0].name.clone(), n => format!("{} and {} more", self.files[0].name, n - 1) };
        let mut t = Task::new(&name, &self.folder.as_ref().expect("looked at above").to_string_lossy(), items, ds, self.tail());
        let on = self.chosen(); let mut uses = (0..self.files.len()).flat_map(|f| on.iter().map(move |&d| (f, d))).map(|(f, d)| self.uses(f, d)).collect::<Vec<_>>().into_iter(); for o in &mut t.outputs { o.uses = uses.next().expect("one for each"); }
        self.files.clear(); Ok(t)
    }
}

/// A delivery in a few words.
pub fn summary(d: &Delivery) -> String {
    let codec = match d.encode { Codec::Prores { profile } => format!("ProRes {}", match profile { ProRes::Proxy => "Proxy", ProRes::Lt => "LT", ProRes::Standard => "422", ProRes::Hq => "422 HQ", ProRes::P4444 => "4444", ProRes::P4444Xq => "4444 XQ" }), Codec::H264 { .. } => "H.264".into(), Codec::Hevc { .. } => "HEVC 10-bit".into() };
    let size = match d.size { Size::Source => "Size as it is".to_string(), Size::Fixed { width, height } => format!("{width} x {height}") };
    let sound = match d.sound { SoundChoice::AsIs => "", SoundChoice::Stereo => "  \u{b7}  Stereo", SoundChoice::MixDown51 => "  \u{b7}  5.1 mixed down" };
    // what the name says already is not said twice
    if d.name.contains(&codec) { format!("{size}{sound}") } else { format!("{codec}  \u{b7}  {size}{sound}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// Real facts, from clips FFmpeg makes; without FFmpeg the tests are skipped.
    fn clip(name: &str, secs: u32, args: &[&str]) -> Option<String> {
        let p = std::env::temp_dir().join(format!("mt-{}-{name}", std::process::id())); let d = secs.to_string();
        let ok = std::process::Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=320x180:r=25", "-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", &d, "-c:a", "pcm_s16le"]).args(args).arg(&p).status().is_ok_and(|s| s.success());
        if !ok { eprintln!("ffmpeg missing: skipped"); } ok.then(|| p.to_string_lossy().into_owned())
    }
    const HQ: [&str; 4] = ["-c:v", "prores_ks", "-profile:v", "3"];
    fn with(paths: &[&str]) -> Model { let mut m = Model::new(); for p in paths { m.add(p); m.looked(p, mt_encode::probe(p)); } m }
    fn at(m: &Model, id: &str) -> usize { m.wanted.iter().position(|w| w.delivery.id == format!("builtin-{id}")).unwrap() }

    #[test] fn result_is_black_program_black() {
        let Some(p) = clip("r.mov", 4, &HQ) else { return }; let mut m = with(&[&p]); m.own_tail = 2; m.files[0].set_points(Some(10), Some(59)); let d = at(&m, "social-9x16"); m.wanted[d].delivery.head = Pad::Seconds(1.0);
        let o = m.outcome(0, d).unwrap(); let c = &o.timeline.tracks[0].clips; assert_eq!(c.iter().map(|c| (c.start, c.duration)).collect::<Vec<_>>(), [(0, 25), (25, 50), (75, 2)]);
        assert_eq!((c[1].id.as_str(), c[1].source_in, c[1].source_out), (o.program.as_str(), 10, 60)); assert_eq!((o.timeline.duration, o.lengths.total()), (77, 77)); assert_eq!((o.picked.width, o.picked.place.height), (1080, 608));
        // the delivery's own tail wins over the person's; none at all is one clip
        m.wanted[d].delivery.tail = Some(Pad::NONE); m.wanted[d].delivery.head = Pad::NONE; assert_eq!(m.outcome(0, d).unwrap().timeline.tracks[0].clips.len(), 1);
        let _ = std::fs::remove_file(p);
    }
    #[test] fn points_and_trims() {
        let Some(p) = clip("a.mov", 4, &HQ) else { return }; let Some(q) = clip("b.mov", 1, &HQ) else { return }; let Some(r) = clip("c.mov", 3, &HQ) else { return }; let mut m = with(&[&p, &q, &r]);
        m.files[0].set_points(Some(30), None); assert_eq!(m.files[0].item.trim, Some(Trim { first: 30, end: 100 })); m.files[0].set_points(Some(30), Some(89)); assert_eq!(m.files[0].trim().frames(), 60);
        assert_eq!(m.trim_like(0, &[0, 1, 2]), vec![m.files[1].name.clone()]); assert_eq!(m.files[1].item.trim, None); assert_eq!(m.files[2].item.trim, Some(Trim { first: 30, end: 65 }));
        m.files[0].set_trim(Trim { first: 0, end: 100 }); assert_eq!((m.files[0].item.trim, m.files[0].is_trimmed()), (None, false));
        assert_eq!(m.add(&p), (0, false)); for f in [p, q, r] { let _ = std::fs::remove_file(f); }
    }
    #[test] fn what_is_said_and_what_stops_the_queue() {
        let Some(p) = clip("n.mov", 2, &HQ) else { return }; let mut m = with(&[&p]); let (hq, h264) = (at(&m, "prores-422hq"), at(&m, "h264"));
        assert!(m.notes(0, hq)[0].1.contains("copied untouched")); assert!(m.notes(0, h264).iter().any(|n| n.1.contains("AAC")));
        assert_eq!(m.obstacle().as_deref(), Some("Choose where the files go.")); m.wanted[hq].delivery.sound = SoundChoice::MixDown51; assert!(m.obstacle().unwrap().contains("No 5.1")); m.wanted[hq].delivery.sound = SoundChoice::AsIs;
        m.folder = Some("/out".into()); m.own_tail = 1; m.files[0].set_points(Some(5), None); let t = m.add_to_queue().unwrap(); assert!(m.files.is_empty()); assert_eq!((t.outputs.len(), t.own_tail), (2, Pad::Frames(1))); assert_eq!(t.outputs.iter().map(|o| o.uses).collect::<Vec<_>>(), [Uses::Disk, Uses::Processor]);
        m.wanted[h264].on = false; m.take_back(&t); assert_eq!((m.files.len(), m.files[0].first, m.wanted[h264].on), (1, Some(5), true)); m.files.clear();
        assert!(m.add_to_queue().is_err()); m.add("/no/such.mov"); assert!(m.obstacle().unwrap().contains("being read")); m.looked("/no/such.mov", mt_encode::probe("/no/such.mov").map_err(|e| e)); assert!(m.obstacle().unwrap().starts_with("such.mov: The file could not be opened"));
        let _ = std::fs::remove_file(p);
    }
    #[test] fn texts() { let r = Rate::new(24000, 1001); assert_eq!((length(24 * 61 + 5, r).as_str(), short(719, r).as_str(), rate_text(r).as_str(), rate_text(Rate::new(25, 1)).as_str()), ("00:01:01:05", "0:30", "23.976", "25")); }
}
