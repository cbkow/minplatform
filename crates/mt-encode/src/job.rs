//! One output, from the first look at the file to its finished name.
use crate::{audio, av::{Packet, Res, Writer}, input::{self, Facts}, publish, video};
use ffmpeg_sys_next as ff;
use mt_task::{delivery::{Color, Container, Delivery, Pad}, name, sound, task::{self, Item, Trim}, way::{self, Picked, Way}};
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
fn timecode(f: &Facts, first: i64, head: i64) -> Option<String> {
    let t = f.timecode.as_deref()?; let r = f.source.rate; let m = qcv_meta::timecode::TimecodeFormatter::new(r.num as i32, r.den as i32, t.contains(';'));
    let at = m.parse(t); if at < 0 { return None }
    let day = if m.is_drop_frame() { m.display_fps() as i64 * 86_400 - (m.display_fps() as i64 / 30 * 2) * 1296 } else { m.display_fps() as i64 * 86_400 };
    Some(m.format((at as i64 + first - head).rem_euclid(day) as i32))
}

/// Make it. `progress` is told the frames done and the frames in all. The error is a sentence for the user.
pub fn run(job: &Job, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Res<Done> {
    let d = job.delivery; d.check()?; let path = job.item.path.as_str();
    let facts = input::probe(path)?; let picked = way::pick(&facts.source, d)?; let rate = facts.source.rate;
    let lengths = task::lengths(job.item, d, job.own_tail, rate, facts.source.frames)?; let total = lengths.total();
    let trim = job.item.trim.unwrap_or(Trim { first: 0, end: facts.source.frames });
    if matches!(d.color, Color::Preset(_)) && job.color.is_none() { return Err("This delivery's color preset is not here.".into()) }
    let tags = if picked.way == Way::Card { crate::card::tags(facts.tags, facts.source.rgb, job.color.is_some()) } else { facts.tags };
    if picked.way == Way::Copy && lengths.head + lengths.tail > 0 && matches!(facts.source.scan, way::Scan::TopFirst | way::Scan::BottomFirst) { return Err("This file is interlaced; black cannot be added to it for now.".into()) }
    let container = d.encode.container(); let plan = sound::plan(&facts.tracks, d.sound, job.item.stereo, container);
    let mut outs = audio::outputs(&plan, &facts)?;
    let needs = picked.way != Way::Copy || lengths.head + lengths.tail > 0;
    let enc = if needs { Some(video::encoder(d.encode, &picked, &facts, tags, facts.source.alpha)?) } else { None };
    let encoder = enc.as_ref().map_or("none".into(), |e| e.codec.name());

    std::fs::create_dir_all(&job.folder).map_err(|e| format!("The output folder cannot be made: {e}."))?;
    let ext = container.extension(); let working = Working(job.folder.join(name::working(job.output, ext)));
    let mut w = Writer::create(&working.0.to_string_lossy(), if container == Container::Mov { "mov" } else { "mp4" })?;
    video::describe(w.stream()?, &facts, path, picked.way, enc.as_ref(), timecode(&facts, trim.first, lengths.head).as_deref())?;
    for o in &outs { o.describe(w.stream()?)?; }
    let scale = rate.num.to_string(); let mut options = vec![("video_track_timescale", scale.as_str())]; if container == Container::Mp4 { options.push(("movflags", "+faststart")); }
    w.start(&options)?;

    let share = Share { stop, frames: AtomicI64::new(0) }; let hz: Vec<i32> = outs.iter().map(|o| o.rate()).collect(); let frame_base = ff::AVRational { num: rate.den as i32, den: rate.num as i32 };
    let (vt, vr) = crossbeam_channel::bounded(16); let (at, ar) = crossbeam_channel::bounded(16); let sec = rate.frame_seconds();
    std::thread::scope(|s| -> Res<()> {
        let (facts, picked, share) = (&facts, &picked, &share);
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
    w.finish()?;
    check(&working.0.to_string_lossy(), &picked, total, hz.len(), total as f64 * sec)?;
    let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let base = name::fill(&d.file_name, &name::Values { name: &stem, delivery: &d.name, width: picked.width, height: picked.height, rate, date: job.date });
    let file = publish::publish(&working.0, &job.folder, &base, ext)?; progress(total, total);
    Ok(Done { file, frames: total, picked, encoder })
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
    for s in &f.sounds { let st = unsafe { &*r.stream(s.stream) }; let d = st.duration as f64 * unsafe { ff::av_q2d(st.time_base) }; if (d - seconds).abs() > 0.05 { return wrong(format!("its sound is {d:.2} s long, not {seconds:.2}")) } }
    Ok(())
}
