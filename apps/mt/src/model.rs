//! The rules of the window, without a window: what is known of the files, and what a file comes to in a delivery.
use mt_encode::Facts;
use mt_task::{options, delivery::{Codec, Delivery, Pad, ProRes, Size}, sound::{self, Plan, SoundChoice}, task::{self, Item, Lengths, State, Task, Trim, Uses}, way::{self, Picked, Way}, Rate};
use qcv_timeline::{Clip, ClipMediaKind, MediaInfo, SourceMode, Timeline, Track, TRACK_A};
use std::collections::HashMap;

pub enum Look { Looking, Ready(Box<Facts>), Failed(String) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone { Plain, Wrong }
/// The program as one clip between its black, and how it is made.
pub struct Outcome { pub timeline: Timeline, pub program: String, pub lengths: Lengths, pub picked: Picked }

/// What was found in the files, by path.
#[derive(Default)]
pub struct Files { pub looks: HashMap<String, Look> }

/// `00:01:05:12`, counted from nothing, at the rate's whole number of frames.
pub fn length(frames: i64, rate: Rate) -> String { let r = (rate.as_f64().round() as i64).max(1); let s = frames.max(0) / r; format!("{:02}:{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60, frames.max(0) % r) }
/// What is left, as people say it.
pub fn left(seconds: f64) -> String { let s = seconds.round() as i64; if s < 60 { format!("{} s left", s.max(1)) } else { format!("{} min left", (s + 30) / 60) } }
/// `0:30`, or `1:02:03` from an hour on.
pub fn short(frames: i64, rate: Rate) -> String { let s = (frames as f64 / rate.as_f64().max(1.0)).round() as i64; if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) } }
pub fn rate_text(r: Rate) -> String { let f = r.as_f64(); if r.den == 1 { r.num.to_string() } else { format!("{f:.3}").trim_end_matches('0').trim_end_matches('.').to_string() } }

/// The program, as it is or as it was cut.
pub fn trim(i: &Item, f: &Facts) -> Trim { i.trim.unwrap_or(Trim { first: 0, end: f.source.frames }) }
/// The whole file is no trim.
pub fn cut(t: Trim, f: &Facts) -> Option<Trim> { (t != Trim { first: 0, end: f.source.frames }).then_some(t) }
/// In and out as the player has them: the first and the last frame kept, -1 where the file itself begins or ends.
pub fn points(i: &Item, f: &Facts) -> (i64, i64) { let t = trim(i, f); (if t.first > 0 { t.first } else { -1 }, if t.end < f.source.frames { t.end - 1 } else { -1 }) }

impl Files {
    pub fn facts(&self, path: &str) -> Option<&Facts> { match self.looks.get(path) { Some(Look::Ready(f)) => Some(f), _ => None } }
    /// The output as it will be: what Result plays.
    pub fn outcome(&self, i: &Item, d: &Delivery, own_tail: Pad) -> Result<Outcome, String> {
        let facts = self.facts(&i.path).ok_or("")?; let s = &facts.source; let picked = way::pick(s, d)?; let lengths = task::lengths(i, d, own_tail, s.rate, s.frames)?; way::prepares(s, d, &lengths)?; let t = if d.is_whole_command() && lengths.program == s.frames { Trim { first: 0, end: s.frames } } else { trim(i, facts) }; let name = i.path.rsplit(['/', '\\']).next().unwrap_or("").to_string();
        let (w, h) = mt_task::shape::own_size(&s.picture);
        let m = MediaInfo { id: i.id.clone(), name: name.clone(), path: i.path.clone(), kind: ClipMediaKind::Video, rate: s.rate, duration: s.frames, width: w, height: h, has_audio: !facts.tracks.is_empty(), sequence_pattern: String::new(), sequence_start_frame: 1, sequence_end_frame: 1, sequence_exr_layer: String::new(), sequence_missing: vec![] };
        let program = Clip { id: format!("program-{}", i.id), name: m.name.clone(), duration: t.frames(), source_in: t.first, source_out: t.end, source_duration: m.duration, source_rate: m.rate, source_width: w, source_height: h, has_audio: m.has_audio, media_path: m.path, media_item_id: m.id, ..Clip::empty() };
        let id = program.id.clone(); let mut track = Track::video(TRACK_A, false);
        if lengths.head > 0 { track.clips.push(Clip::black(lengths.head, s.rate, w, h)); } track.clips.push(program); if lengths.tail > 0 { track.clips.push(Clip::black(lengths.tail, s.rate, w, h)); }
        let mut timeline = Timeline { name, mode: SourceMode::Playlist, rate: s.rate, canvas_width: picked.width, canvas_height: picked.height, tracks: vec![track], ..Default::default() };
        timeline.recompute_contiguous_start_times(TRACK_A);
        Ok(Outcome { timeline, program: id, lengths, picked })
    }
    /// What the person should know about this file in this delivery, in sentences; `Wrong` = it cannot be made.
    pub fn notes(&self, i: &Item, d: &Delivery, own_tail: Pad) -> Vec<(Tone, String)> {
        let mut v = vec![]; let facts = match self.looks.get(&i.path) { None | Some(Look::Looking) => return v, Some(Look::Failed(e)) => return vec![(Tone::Wrong, e.clone())], Some(Look::Ready(x)) => x };
        match self.outcome(i, d, own_tail) {
            Err(e) => v.push((Tone::Wrong, e)),
            Ok(o) => {
                let black = o.lengths.head + o.lengths.tail > 0;
                if o.picked.way == Way::Copy { v.push((Tone::Plain, if black { "The program's frames are copied untouched; only the black is made.".into() } else { "The frames are copied untouched.".into() })); }
                if o.picked.way == Way::Copy && black && matches!(facts.source.scan, way::Scan::TopFirst | way::Scan::BottomFirst) { v.push((Tone::Wrong, "This file is interlaced; black cannot be added to it for now.".into())); }
                if facts.source.alpha && d.is_hevc_alpha() && !cfg!(target_os = "macos") { v.push((Tone::Wrong, "HEVC with alpha can only be made on a Mac for now. ProRes 4444 keeps alpha here.".into())); }
                if !o.picked.not_copied.is_empty() { v.push((Tone::Plain, format!("The frames are encoded again. {}", o.picked.not_copied.join(" ")))); }
            }
        }
        if let Codec::Command { lines, .. } = &d.encode {
            if options::is_whole(lines) { v.push((Tone::Plain, if options::knows_trim(lines) { "FFmpeg runs this command as it is written. It takes the trim; black, size and sound are up to it.".into() } else { "FFmpeg runs this command as it is written, on the whole file: it does not ask for the trim.".into() })); return v }
            v.push((Tone::Plain, "FFmpeg makes this. Filters in its settings are not shown in Result.".into())); if d.sound == SoundChoice::AsIs { return v }
        }
        match sound::plan(&facts.tracks, d.sound, i.stereo, d.container()) {
            Plan::None => v.push((Tone::Plain, "This file has no sound.".into())), Plan::No(e) => v.push((Tone::Wrong, e.into())),
            Plan::Pick { channels } => v.push((Tone::Wrong, format!("This file has {channels} channels without names, so its stereo pair cannot be found. Keep the sound as it is."))),
            Plan::Tracks { aac: true } if facts.tracks.iter().any(|t| t.pcm) => v.push((Tone::Plain, "The sound is compressed to AAC: an MP4 holds no uncompressed sound.".into())),
            _ => {}
        }
        v
    }
    /// What making it keeps busy.
    fn uses(&self, i: &Item, d: &Delivery, own_tail: Pad) -> Uses { match self.outcome(i, d, own_tail) { Ok(o) if o.picked.way == Way::Copy || matches!(&d.encode, Codec::Command { lines, .. } if !options::is_whole(lines) && options::settings(lines).is_ok_and(|w| options::copies_picture(&w))) => Uses::Disk, Ok(_) if cfg!(target_os = "macos") && matches!(d.encode, Codec::Prores { .. }) => Uses::Hardware, _ => Uses::Processor } }
    /// Say so on every output that waits.
    pub fn plan(&self, t: &mut Task) { let u: Vec<Uses> = t.outputs.iter().map(|o| match (t.item(&o.item), t.delivery(&o.delivery)) { (Some(i), Some(d)) => self.uses(i, d, t.own_tail), _ => o.uses }).collect(); for (o, u) in t.outputs.iter_mut().zip(u) { if o.state == State::Waiting { o.uses = u; } } }
    /// One file's trim for the others of its batch: the same frames off the front and off the back. Files too short for it keep theirs and are named.
    pub fn trim_like(&self, t: &mut Task, from: &str) -> Vec<String> {
        let Some((a, f)) = t.item(from).and_then(|i| Some((i.clone(), self.facts(&i.path)?))) else { return vec![] }; let c = trim(&a, f); let (front, back) = (c.first, f.source.frames - c.end); let (mut short, mut changed) = (vec![], vec![]);
        for i in &mut t.items { if i.id == from { continue } let Some(f) = self.facts(&i.path) else { continue }; match task::trim_by(front, back, f.source.frames) { Some(n) => { let n = cut(n, f); if n != i.trim { i.trim = n; changed.push(i.id.clone()); } } None => short.push(i.path.rsplit(['/', '\\']).next().unwrap_or("").to_string()) } }
        t.again_for(|o| changed.contains(&o.item)); short
    }
}
/// The video files among these, folders opened one level, in order; and the folder's name when it was one folder.
pub fn videos(paths: &[String]) -> (Vec<String>, String) {
    let is = |p: &std::path::Path| p.extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str())) && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')); let mut v = vec![];
    for p in paths { let p = std::path::Path::new(p); if p.is_dir() { let mut f: Vec<_> = std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file() && is(p)).collect(); f.sort(); v.extend(f); } else if is(p) { v.push(p.into()); } }
    let name = match paths { [one] if std::path::Path::new(one).is_dir() => std::path::Path::new(one).file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned()), _ => String::new() };
    (v.iter().map(|p| p.to_string_lossy().into_owned()).collect(), name)
}
pub const VIDEO: [&str; 13] = ["mov", "mp4", "m4v", "mxf", "mkv", "avi", "mts", "m2ts", "ts", "webm", "mpg", "mpeg", "dv"];

/// A delivery in a few words.
pub fn summary(d: &Delivery) -> String {
    let codec = match &d.encode { Codec::Prores { profile } => format!("ProRes {}", match profile { ProRes::Proxy => "Proxy", ProRes::Lt => "LT", ProRes::Standard => "422", ProRes::Hq => "422 HQ", ProRes::P4444 => "4444", ProRes::P4444Xq => "4444 XQ" }), Codec::H264 { .. } => "H.264".into(), Codec::Hevc { .. } => "HEVC 10-bit".into(), Codec::Other { encoder, .. } => encoder.clone(), Codec::Command { lines, extension } => format!("FFmpeg{}  \u{b7}  .{extension}", if options::is_whole(lines) { " command" } else { "" }) }; if d.is_whole_command() { return codec }
    let size = match d.size { Size::Source => "Size as it is".to_string(), Size::Fixed { width, height } => format!("{width} x {height}") };
    let sound = match d.sound { SoundChoice::AsIs => "", SoundChoice::Stereo => "  \u{b7}  Stereo", SoundChoice::MixDown51 => "  \u{b7}  5.1 mixed down", SoundChoice::Silent => "  \u{b7}  No sound" };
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
    fn with(paths: &[&str]) -> (Files, Task) { let mut f = Files::default(); for p in paths { f.looks.insert(p.to_string(), match mt_encode::probe(p) { Ok(x) => Look::Ready(Box::new(x)), Err(e) => Look::Failed(e) }); } (f, Task::new("", "/out", paths.iter().map(|p| Item::new(p)).collect(), vec![d("prores-422hq"), d("h264")], Pad::NONE)) }
    fn d(id: &str) -> Delivery { Delivery::built_in().into_iter().find(|d| d.id == format!("builtin-{id}")).unwrap() }

    #[test] fn result_is_black_program_black() {
        let Some(p) = clip("r.mov", 4, &HQ) else { return }; let (f, mut t) = with(&[&p]); t.items[0].trim = Some(Trim { first: 10, end: 60 }); let i = &t.items[0]; let mut d = Delivery { head: Pad::Seconds(1.0), ..d("social-9x16") }; let own = Pad::Frames(2);
        let o = f.outcome(i, &d, own).unwrap(); let c = &o.timeline.tracks[0].clips; assert_eq!(c.iter().map(|c| (c.start, c.duration)).collect::<Vec<_>>(), [(0, 25), (25, 50), (75, 2)]);
        assert_eq!((c[1].id.as_str(), c[1].source_in, c[1].source_out), (o.program.as_str(), 10, 60)); assert_eq!((o.timeline.duration, o.lengths.total()), (77, 77)); assert_eq!((o.picked.width, o.picked.place.height), (1080, 608));
        d.tail = Some(Pad::NONE); d.head = Pad::NONE; assert_eq!(f.outcome(i, &d, own).unwrap().timeline.tracks[0].clips.len(), 1, "the delivery's own tail wins over the person's");
        let x = f.facts(&p).unwrap(); assert_eq!(points(i, x), (10, 59)); assert_eq!(cut(Trim { first: 0, end: 100 }, x), None); assert_eq!(points(&Item::new(&p), x), (-1, -1)); let _ = std::fs::remove_file(p);
    }
    #[test] fn one_trim_for_the_batch() {
        let Some(p) = clip("a.mov", 4, &HQ) else { return }; let Some(q) = clip("b.mov", 1, &HQ) else { return }; let Some(r) = clip("c.mov", 3, &HQ) else { return }; let (f, mut t) = with(&[&p, &q, &r]); t.items[0].trim = Some(Trim { first: 30, end: 90 }); let from = t.items[0].id.clone(); for o in &mut t.outputs { o.state = State::Done { file: "x".into() }; }
        assert_eq!(f.trim_like(&mut t, &from).len(), 1); assert_eq!((t.items[1].trim, t.items[2].trim), (None, Some(Trim { first: 30, end: 65 }))); assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).count(), 2, "only what changed is made again"); for f in [p, q, r] { let _ = std::fs::remove_file(f); }
    }
    #[test] fn what_is_said_and_what_is_kept_busy() {
        let Some(p) = clip("n.mov", 2, &HQ) else { return }; let (f, mut t) = with(&[&p, "/no/such.mov"]); let i = &t.items[0]; assert!(f.notes(i, &d("prores-422hq"), Pad::NONE)[0].1.contains("copied untouched")); assert!(f.notes(i, &d("h264"), Pad::NONE).iter().any(|n| n.1.contains("AAC")));
        assert!(f.notes(i, &Delivery { sound: SoundChoice::MixDown51, ..d("h264") }, Pad::NONE).iter().any(|n| n.0 == Tone::Wrong && n.1.contains("No 5.1"))); assert!(f.notes(&t.items[1], &d("h264"), Pad::NONE)[0].1.contains("could not be opened"));
        f.plan(&mut t); assert_eq!(t.outputs.iter().map(|o| o.uses).collect::<Vec<_>>()[..2], [Uses::Disk, Uses::Processor]); let _ = std::fs::remove_file(p);
    }
    #[test] fn folders_are_opened_one_level() {
        let d = std::env::temp_dir().join(format!("mt-folder-{}", std::process::id())); std::fs::create_dir_all(d.join("sub")).unwrap(); for n in ["b.MOV", "a.mp4", "notes.txt", ".hidden.mov", "sub/c.mov"] { std::fs::write(d.join(n), "").unwrap(); }
        let (v, name) = videos(&[d.to_string_lossy().into_owned()]); assert_eq!((v.iter().map(|p| p.rsplit(['/', '\\']).next().unwrap()).collect::<Vec<_>>(), name.starts_with("mt-folder")), (vec!["a.mp4", "b.MOV"], true)); assert_eq!(videos(&["/x/a.mov".into(), "/x/b.txt".into()]), (vec!["/x/a.mov".to_string()], String::new())); let _ = std::fs::remove_dir_all(&d);
    }
    #[test] fn texts() { let r = Rate::new(24000, 1001); assert_eq!((length(24 * 61 + 5, r).as_str(), short(719, r).as_str(), rate_text(r).as_str(), rate_text(Rate::new(25, 1)).as_str()), ("00:01:01:05", "0:30", "23.976", "25")); }
}
