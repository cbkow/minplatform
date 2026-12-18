//! The rules of the window, without a window: what is known of the files, and what a file comes to in a delivery.
use mt_encode::Facts;
use mt_task::{options, delivery::{Codec, Delivery, Pad, ProRes, Size}, sound::{self, Plan, SoundChoice}, task::{self, Item, Lengths, State, Task, Trim, Uses}, way::{self, Picked, Way}, Rate};
use qcv_timeline::{Clip, ClipMediaKind, MediaInfo, SourceMode, Timeline, Track, TRACK_A};
use std::{collections::HashMap, path::Path};

pub enum Look { Looking, Ready(Box<Facts>), Failed(String) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone { Plain, Wrong }
/// The program as one clip between its black, and how it is made.
pub struct Outcome { pub timeline: Timeline, pub program: String, pub lengths: Lengths, pub picked: Picked }

/// What was found in the files, by path.
#[derive(Default)]
pub struct Files { pub looks: HashMap<String, Look>, /// which of H.264 and HEVC this computer encodes itself; not known until it was tried
    pub fast: Option<(bool, bool)> }
impl Files { /// A delivery that asks for the computer's own encoder gets it here.
    pub fn is_fast(&self, d: &Delivery) -> bool { d.is_faster() && self.fast.is_none_or(|f| if matches!(d.encode, Codec::H264 { .. }) { f.0 } else { f.1 }) } }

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
        let facts = self.facts(&i.path).ok_or("")?; let s = &facts.source; let colored = task::colors(i, d); let picked = way::pick_with(s, d, colored)?; let lengths = task::lengths(i, d, own_tail, s.rate, s.frames)?; way::prepares(s, d, &lengths, colored)?; let t = if d.is_whole_command() && lengths.program == s.frames { Trim { first: 0, end: s.frames } } else { trim(i, facts) }; let name = i.path.rsplit(['/', '\\']).next().unwrap_or("").to_string();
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
        if d.is_faster() && !self.is_fast(d) { v.push((Tone::Plain, "This computer has no faster encoder for this format, so the file is made the usual way.".into())); }
        if task::colors(i, d) && let Some(l) = &i.color && l.chain.get("engine").and_then(|v| v.as_str()) == Some("lut") && let Some(p) = l.chain.get("path").and_then(|v| v.as_str()) && !Path::new(p).is_file() { v.push((Tone::Wrong, format!("The LUT is not there any more: {}.", p.rsplit(['/', '\\']).next().unwrap_or(p)))); }
        match self.outcome(i, d, own_tail) {
            Err(e) => v.push((Tone::Wrong, e)),
            Ok(o) => {
                let black = o.lengths.head + o.lengths.tail > 0;
                if o.picked.way == Way::Copy { v.push((Tone::Plain, if black { "The program's frames are copied untouched; only the black is made.".into() } else { "The frames are copied untouched.".into() })); }
                if o.picked.way == Way::Copy && black && matches!(facts.source.scan, way::Scan::TopFirst | way::Scan::BottomFirst) { v.push((Tone::Wrong, "This file is interlaced; black cannot be added to it for now.".into())); }
                if facts.source.alpha && d.is_hevc_alpha() && !cfg!(target_os = "macos") { v.push((Tone::Wrong, "HEVC with alpha can only be made on a Mac for now. ProRes 4444 keeps alpha here.".into())); }
                if black && self.is_fast(d) && cfg!(target_os = "macos") { v.push((Tone::Plain, "Apple\u{2019}s faster encoder can leave black one step off pure black in places. Best quality makes it exact.".into())); }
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
    fn uses(&self, i: &Item, d: &Delivery, own_tail: Pad) -> Uses { match self.outcome(i, d, own_tail) { Ok(o) if o.picked.way == Way::Copy || matches!(&d.encode, Codec::Command { lines, .. } if !options::is_whole(lines) && options::settings(lines).is_ok_and(|w| options::copies_picture(&w))) => Uses::Disk, Ok(_) if cfg!(target_os = "macos") && matches!(d.encode, Codec::Prores { .. }) || self.is_fast(d) => Uses::Hardware, _ => Uses::Processor } }
    /// Say so on every output that waits.
    pub fn plan(&self, t: &mut Task) { let u: Vec<Uses> = t.outputs.iter().map(|o| match (t.item(&o.item), t.delivery(&o.delivery)) { (Some(i), Some(d)) => self.uses(i, d, t.own_tail), _ => o.uses }).collect(); for (o, u) in t.outputs.iter_mut().zip(u) { if o.state == State::Waiting { o.uses = u; } } }
    /// One file's trim for the others of its batch: the same frames off the front and off the back. Files too short for it keep theirs and are named.
    pub fn trim_like(&self, t: &mut Task, from: &str) -> Vec<String> {
        let Some((a, f)) = t.item(from).and_then(|i| Some((i.clone(), self.facts(&i.path)?))) else { return vec![] }; let c = trim(&a, f); let (front, back) = (c.first, f.source.frames - c.end); let (mut short, mut changed) = (vec![], vec![]);
        for i in &mut t.items { if i.id == from { continue } let Some(f) = self.facts(&i.path) else { continue }; match task::trim_by(front, back, f.source.frames) { Some(n) => { let n = cut(n, f); if n != i.trim { i.trim = n; changed.push(i.id.clone()); } } None => short.push(i.path.rsplit(['/', '\\']).next().unwrap_or("").to_string()) } }
        t.again_for(|o| changed.contains(&o.item)); short
    }
}
/// A video file that was found, and where it was below the folder that was dropped.
#[derive(Clone, Debug, PartialEq)]
pub struct Found { pub path: String, pub sub: String }
/// The video files among these and in these folders, however deep, in order; and the folder's name when it was one folder.
/// `not`: where files are made. Inside a dropped folder it is passed over, or what was made would be made again.
pub fn videos(paths: &[String], not: &str) -> (Vec<Found>, String) {
    let hidden = |p: &Path| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')); let is = |p: &Path| p.extension().is_some_and(|e| VIDEO.contains(&e.to_string_lossy().to_lowercase().as_str())) && !hidden(p); let mut v = vec![];
    fn walk(d: &Path, sub: &str, not: &Path, is: &dyn Fn(&Path) -> bool, hidden: &dyn Fn(&Path) -> bool, v: &mut Vec<Found>) {
        // a link to a folder is not followed: it could lead back here
        let mut all: Vec<_> = std::fs::read_dir(d).into_iter().flatten().flatten().filter_map(|e| { let t = e.file_type().ok()?; Some((e.path(), t.is_dir(), t.is_symlink())) }).filter(|e| !hidden(&e.0)).collect(); all.sort();
        for (p, dir, link) in &all { if !dir && is(p) && (!link || p.is_file()) { v.push(Found { path: p.to_string_lossy().into_owned(), sub: sub.into() }); } }
        for (p, dir, _) in all { if dir && p != not { let n = p.file_name().unwrap_or_default().to_string_lossy().into_owned(); walk(&p, &if sub.is_empty() { n } else { format!("{sub}/{n}") }, not, is, hidden, v); } }
    }
    let many = paths.iter().filter(|p| Path::new(p).is_dir()).count() > 1; let name = |p: &str| Path::new(p).file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    for p in paths { let d = Path::new(p); if d.is_dir() { walk(d, &if many { name(p) } else { String::new() }, Path::new(not), &is, &hidden, &mut v); } else if is(d) { v.push(Found { path: p.clone(), sub: String::new() }); } }
    (v, match paths { [one] if Path::new(one).is_dir() => name(one), _ => String::new() })
}
/// `24.6 MB`, counted as specifications do: a million bytes.
pub fn bytes(n: u64) -> String { let m = n as f64 / 1e6; if m >= 1000.0 { format!("{:.2} GB", m / 1000.0) } else if m >= 0.1 { format!("{m:.1} MB") } else { format!("{:.0} KB", n as f64 / 1000.0) } }
pub const VIDEO: [&str; 13] = ["mov", "mp4", "m4v", "mxf", "mkv", "avi", "mts", "m2ts", "ts", "webm", "mpg", "mpeg", "dv"];

/// A delivery in a few words.
pub fn summary(d: &Delivery) -> String {
    let codec = match &d.encode { Codec::Prores { profile } => format!("ProRes {}", match profile { ProRes::Proxy => "Proxy", ProRes::Lt => "LT", ProRes::Standard => "422", ProRes::Hq => "422 HQ", ProRes::P4444 => "4444", ProRes::P4444Xq => "4444 XQ" }), Codec::H264 { .. } if d.is_faster() => "H.264, faster".into(), Codec::Hevc { .. } if d.is_faster() => "HEVC 10-bit, faster".into(), Codec::H264 { .. } => "H.264".into(), Codec::Hevc { .. } => "HEVC 10-bit".into(), Codec::Other { encoder, .. } => encoder.clone(), Codec::Command { lines, extension } => format!("FFmpeg{}  \u{b7}  .{extension}", if options::is_whole(lines) { " command" } else { "" }) }; if d.is_whole_command() { return codec }
    let size = match d.size { Size::Source => "Size as it is".to_string(), Size::Fixed { width, height } => format!("{width} x {height}") };
    let sound = match d.sound { SoundChoice::AsIs => "", SoundChoice::Stereo => "  \u{b7}  Stereo", SoundChoice::MixDown51 => "  \u{b7}  5.1 mixed down", SoundChoice::Silent => "  \u{b7}  No sound" };
    let size = match d.at_most() { Some(b) => format!("under {}  \u{b7}  {size}", { let k = bytes(b); k.replace(".0 ", " ") }), None => size };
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
        let Some(p) = clip("a.mov", 4, &HQ) else { return }; let Some(q) = clip("b.mov", 1, &HQ) else { return }; let Some(r) = clip("c.mov", 3, &HQ) else { return }; let (f, mut t) = with(&[&p, &q, &r]); t.items[0].trim = Some(Trim { first: 30, end: 90 }); let from = t.items[0].id.clone(); for o in &mut t.outputs { o.state = State::Done { file: "x".into(), bytes: 0 }; }
        assert_eq!(f.trim_like(&mut t, &from).len(), 1); assert_eq!((t.items[1].trim, t.items[2].trim), (None, Some(Trim { first: 30, end: 65 }))); assert_eq!(t.outputs.iter().filter(|o| o.state == State::Waiting).count(), 2, "only what changed is made again"); for f in [p, q, r] { let _ = std::fs::remove_file(f); }
    }
    #[test] fn what_is_said_and_what_is_kept_busy() {
        let Some(p) = clip("n.mov", 2, &HQ) else { return }; let (f, mut t) = with(&[&p, "/no/such.mov"]); let i = &t.items[0]; assert!(f.notes(i, &d("prores-422hq"), Pad::NONE)[0].1.contains("copied untouched")); assert!(f.notes(i, &d("h264"), Pad::NONE).iter().any(|n| n.1.contains("AAC")));
        assert!(f.notes(i, &Delivery { sound: SoundChoice::MixDown51, ..d("h264") }, Pad::NONE).iter().any(|n| n.0 == Tone::Wrong && n.1.contains("No 5.1"))); assert!(f.notes(&t.items[1], &d("h264"), Pad::NONE)[0].1.contains("could not be opened"));
        f.plan(&mut t); assert_eq!(t.outputs.iter().map(|o| o.uses).collect::<Vec<_>>()[..2], [Uses::Disk, Uses::Processor]); let _ = std::fs::remove_file(p);
    }
    #[test] fn folders_are_opened_to_the_bottom() {
        let d = std::env::temp_dir().join(format!("mt-folder-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); for s in ["sub/deep", ".secret", "out"] { std::fs::create_dir_all(d.join(s)).unwrap(); } for n in ["b.MOV", "a.mp4", "notes.txt", ".hidden.mov", "sub/a.mp4", "sub/deep/c.mov", ".secret/x.mov", "out/a_H.264.mp4"] { std::fs::write(d.join(n), "").unwrap(); }
        #[cfg(unix)] std::os::unix::fs::symlink(&d, d.join("sub/round")).unwrap();
        let all = |p: &[String], not: &str| videos(p, not).0.iter().map(|f| format!("{}|{}", f.sub, Path::new(&f.path).file_name().unwrap().to_string_lossy())).collect::<Vec<_>>(); let me = d.to_string_lossy().into_owned(); let out = d.join("out").to_string_lossy().into_owned();
        assert_eq!(all(&[me.clone()], &out), ["|a.mp4", "|b.MOV", "sub|a.mp4", "sub/deep|c.mov"]); assert_eq!(all(&[me.clone()], "").len(), 5); assert!(videos(&[me.clone()], "").1.starts_with("mt-folder"));
        assert_eq!(all(&[d.join("sub").to_string_lossy().into_owned(), out.clone()], ""), ["sub|a.mp4", "sub/deep|c.mov", "out|a_H.264.mp4"]); assert_eq!(all(&["/x/a.mov".into(), "/x/b.txt".into()], ""), ["|a.mov"]); let _ = std::fs::remove_dir_all(&d);
        assert_eq!([bytes(24_612_000), bytes(2_000_000_000), bytes(4_000)], ["24.6 MB", "2.00 GB", "4 KB"]);
    }
    #[test] fn texts() { let r = Rate::new(24000, 1001); assert_eq!((length(24 * 61 + 5, r).as_str(), short(719, r).as_str(), rate_text(r).as_str(), rate_text(Rate::new(25, 1)).as_str()), ("00:01:01:05", "0:30", "23.976", "25")); }
}
