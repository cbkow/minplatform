//! One output, from the first look at the file to its finished name.
use crate::{audio, av::{Packet, Res, Writer}, input::{self, Facts}, publish, video};
use ffmpeg_sys_next as ff;
use mt_task::{delivery::{Codec, Color, Container, Delivery, Pad}, name, sound, task::{self, Item, Trim}, way::{self, Picked, Way}};
use std::{path::PathBuf, sync::atomic::{AtomicBool, AtomicI64, Ordering::Relaxed}};

pub struct Job<'a> { pub item: &'a Item, pub delivery: &'a Delivery, pub own_tail: Pad, /// the delivery's colour preset
    pub color: Option<&'a qcv_color::Chain>, /// where it goes
    pub folder: PathBuf, /// the output's identity, in its working name
    pub output: &'a str, /// for `{date}`
    pub date: &'a str }
#[derive(Debug)]
pub struct Done { pub file: PathBuf, pub frames: i64, pub picked: Picked, pub encoder: String }

pub const STOPPED: &str = "Stopped.";

/// What the threads and the caller both see.
pub struct Share<'a> { stop: &'a AtomicBool, frames: AtomicI64 }
impl Share<'_> { pub fn count(&self) { self.frames.fetch_add(1, Relaxed); } }
enum Part { Picture(Packet), Sound(Vec<(usize, Packet)>) }
pub struct Sender { to: crossbeam_channel::Sender<(f64, Part)>, frame: f64 }
impl Sender {
    // the other end goes away when the job has ended; what it ended with is told there
    pub fn picture(&self, p: Packet, dts: i64) -> Res<()> { self.to.send((dts as f64 * self.frame, Part::Picture(p))).map_err(|_| STOPPED.into()) }
    pub fn sound(&self, p: Vec<(usize, Packet)>, seconds: f64) -> Res<()> { self.to.send((seconds, Part::Sound(p))).map_err(|_| STOPPED.into()) }
}

/// The source's timecode, moved to the output's first frame.
pub fn timecode(f: &Facts, first: i64, head: i64) -> Option<String> {
    let t = f.timecode.as_deref()?; let r = f.source.rate; let m = qcv_meta::timecode::TimecodeFormatter::new(r.num as i32, r.den as i32, t.contains(';'));
    let at = m.parse(t); if at < 0 { return None }
    let day = if m.is_drop_frame() { m.display_fps() as i64 * 86_400 - (m.display_fps() as i64 / 30 * 2) * 1296 } else { m.display_fps() as i64 * 86_400 };
    Some(m.format((at as i64 + first - head).rem_euclid(day) as i32))
}

/// Make it. `progress` is told the frames done and the frames in all. The error is a sentence for the user.
pub fn run(job: &Job, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Res<Done> {
    let d = job.delivery; d.check()?;
    let facts = input::probe(&job.item.path)?; if let Codec::Command { lines, .. } = &d.encode { return by_command(job, lines, &facts, stop, progress) }
    std::fs::create_dir_all(&job.folder).map_err(|e| format!("The output folder cannot be made: {e}."))?; let working = Working(job.folder.join(name::working(job.output, d.container().extension())));
    let m = make(job, d, &facts, To::File(&working.0), stop, progress)?; let rate = facts.source.rate;
    check(&working.0.to_string_lossy(), &m.picked, m.total, m.tracks, m.total as f64 * rate.frame_seconds())?;
    let file = named(job, &working.0, (m.picked.width, m.picked.height), rate)?; progress(m.total, m.total);
    Ok(Done { file, frames: m.total, picked: m.picked, encoder: m.encoder })
}
/// Where the program goes: into a file, or on to FFmpeg's program as it is made.
pub enum To<'a> { File(&'a std::path::Path), Pipe(&'a mut dyn std::io::Write, &'a std::cell::Cell<bool>) }
pub struct Made { picked: Picked, total: i64, tracks: usize, encoder: String }
/// Black, the program, black, with the sound: as the delivery `d` has it.
pub fn make(job: &Job, d: &Delivery, facts: &Facts, to: To, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Res<Made> {
    let path = job.item.path.as_str(); let picked = way::pick(&facts.source, d)?; let rate = facts.source.rate;
    let lengths = task::lengths(job.item, d, job.own_tail, rate, facts.source.frames)?; let total = lengths.total();
    let trim = job.item.trim.unwrap_or(Trim { first: 0, end: facts.source.frames });
    if matches!(d.color, Color::Preset(_)) && job.color.is_none() { return Err("This delivery's color preset is not here.".into()) }
    let tags = tags_of(facts, &picked, job.color.is_some());
    if picked.way == Way::Copy && lengths.head + lengths.tail > 0 && matches!(facts.source.scan, way::Scan::TopFirst | way::Scan::BottomFirst) { return Err("This file is interlaced; black cannot be added to it for now.".into()) }
    let container = d.container(); let plan = sound::plan(&facts.tracks, d.sound, job.item.stereo, container);
    let mut outs = audio::outputs(&plan, facts, d.sound_kbps)?;
    let needs = picked.way != Way::Copy || lengths.head + lengths.tail > 0;
    let enc = if needs { Some(video::encoder(d, (picked.width, picked.height), rate, tags, facts.source.alpha && d.keeps_alpha())?) } else { None };
    let encoder = enc.as_ref().map_or("none".into(), |e| e.codec.name());

    let piped = matches!(to, To::Pipe(..)); let mut w = match to { To::File(p) => Writer::create(&p.to_string_lossy(), container.format())?, To::Pipe(w, gone) => Writer::into(w, gone, "nut")? };
    video::describe(w.stream()?, facts, path, picked.way, enc.as_ref(), timecode(facts, trim.first, lengths.head).as_deref())?;
    for o in &outs { o.describe(w.stream()?)?; }
    let scale = rate.num.to_string(); let mut options = if piped { vec![("write_index", "0")] } else if matches!(container, Container::Mov | Container::Mp4) { vec![("video_track_timescale", scale.as_str())] } else { vec![] }; if container == Container::Mp4 && !piped { options.push(("movflags", "+faststart")); }
    w.start(&options)?;

    let share = Share { stop, frames: AtomicI64::new(0) }; let hz: Vec<i32> = outs.iter().map(|o| o.rate()).collect(); let frame_base = ff::AVRational { num: rate.den as i32, den: rate.num as i32 };
    let (vt, vr) = crossbeam_channel::bounded(16); let (at, ar) = crossbeam_channel::bounded(16); let sec = rate.frame_seconds();
    std::thread::scope(|s| -> Res<()> {
        let (picked, share) = (&picked, &share);
        let picture = s.spawn(move || video::Work { path, facts, trim, lengths, picked, tags, dither: d.dither, color: job.color }.run(enc, &Sender { to: vt, frame: sec }, share));
        let outs = &mut outs; let sound = s.spawn(move || audio::Work { path, facts, trim, lengths }.run(outs, &Sender { to: at, frame: sec }));
        // the packet that is due next, of the picture or of the sound; each thread fills a queue of its own, so neither waits for the other
        let written = (|| -> Res<()> {
            let (mut v, mut a) = (vr.recv().ok(), ar.recv().ok());
            loop {
                if share.stop.load(Relaxed) { return Err(STOPPED.into()) }
                let picture = match (&v, &a) { (None, None) => return Ok(()), (Some((x, _)), Some((y, _))) => x <= y, (x, _) => x.is_some() };
                let now = if picture { std::mem::replace(&mut v, vr.recv().ok()) } else { std::mem::replace(&mut a, ar.recv().ok()) };
                match now.expect("looked above").1 { Part::Picture(p) => w.write(p, frame_base, 0)?, Part::Sound(l) => for (i, p) in l { w.write(p, ff::AVRational { num: 1, den: hz[i] }, i + 1)?; } }
                if picture { progress(share.frames.load(Relaxed), total); }
            }
        })();
        drop((vr, ar));
        let (p, s) = (picture.join().unwrap_or_else(|_| Err("The picture's work ended unexpectedly.".into())), sound.join().unwrap_or_else(|_| Err("The sound's work ended unexpectedly.".into())));
        // the writer's own trouble comes first: the threads only saw it go away
        written?; p?; s
    })?;
    w.finish()?; Ok(Made { picked, total, tracks: hz.len(), encoder })
}
/// The colours of what [`make`] hands on.
pub fn tags_of(f: &Facts, picked: &Picked, colored: bool) -> input::Tags { if picked.way == Way::Card { crate::card::tags(f.tags, f.source.rgb, colored) } else { f.tags } }

/// The working file gets its name.
fn named(job: &Job, working: &std::path::Path, (width, height): (u32, u32), rate: mt_task::Rate) -> Res<PathBuf> {
    let stem = std::path::Path::new(&job.item.path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    publish::publish(working, &job.folder, &name::fill(&job.delivery.file_name, &name::Values { name: &stem, delivery: &job.delivery.name, width, height, rate, date: job.date }), job.delivery.extension())
}
/// FFmpeg's program makes it. Its size is whatever it was told; its frames are counted where nothing it was told changes them.
fn by_command(job: &Job, lines: &str, facts: &Facts, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Res<Done> {
    let trim = job.item.trim.unwrap_or(Trim { first: 0, end: facts.source.frames }); std::fs::create_dir_all(&job.folder).map_err(|e| format!("The output folder cannot be made: {e}."))?; let working = Working(job.folder.join(name::working(job.output, job.delivery.extension())));
    if mt_task::options::is_whole(lines) { crate::command::run(lines, &job.item.path, &working.0, facts, trim, stop, progress)?; } else { crate::command::around(job, lines, &working.0, facts, trim, stop, progress)?; }
    let made = input::probe(&working.0.to_string_lossy()).ok();
    if !mt_task::options::is_whole(lines) && let Some(m) = &made { let w = mt_task::options::settings(lines)?; let want = task::lengths(job.item, job.delivery, job.own_tail, facts.source.rate, facts.source.frames)?.total();
        if mt_task::options::keeps_frames(&w) && Container::of(job.delivery.extension()).is_some() && m.source.frames != want { return Err(format!("The finished file has {} frames instead of {want}.{}", m.source.frames, if mt_task::options::copies_picture(&w) { " A copy can only be cut where the file has a whole picture." } else { "" })) } } let size = made.as_ref().map_or((0, 0), |f| (f.source.picture.width, f.source.picture.height)); let frames = made.as_ref().map_or(0, |f| f.source.frames);
    let picked = Picked { way: Way::Straight, width: size.0, height: size.1, place: mt_task::shape::Place { x: 0, y: 0, width: size.0, height: size.1 }, to_8_bits: false, not_copied: vec![] }; let file = named(job, &working.0, size, made.as_ref().map_or(facts.source.rate, |f| f.source.rate))?; progress(trim.frames(), trim.frames()); Ok(Done { file, frames, picked, encoder: "ffmpeg".into() })
}

/// The working file; gone with the job, unless it was given its name.
struct Working(PathBuf);
impl Drop for Working { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }

/// The output is opened as a stranger's file would be, and counted.
fn check(path: &str, p: &Picked, frames: i64, tracks: usize, seconds: f64) -> Res<()> {
    let wrong = |what: String| Err(format!("The finished file did not pass its check: {what}."));
    let r = crate::av::Reader::open(path)?; let f = input::facts(&r, path)?;
    if f.source.frames != frames { return wrong(format!("{} frames instead of {frames}", f.source.frames)) }
    if !f.source.steady { return wrong("its frames are not evenly spaced".into()) }
    if (f.source.picture.width, f.source.picture.height) != (p.width, p.height) { return wrong("its size".into()) }
    if f.sounds.len() != tracks { return wrong("its sound tracks".into()) }
    for s in &f.sounds { let st = unsafe { &*r.stream(s.stream) }; // (a Matroska file has one length, its longest stream's)
        let d = if st.duration > 0 { st.duration as f64 * unsafe { ff::av_q2d(st.time_base) } } else { unsafe { (*r.0).duration as f64 / 1e6 } }; if (d - seconds).abs() > 0.05 { return wrong(format!("its sound is {d:.2} s long, not {seconds:.2}")) } }
    Ok(())
}
