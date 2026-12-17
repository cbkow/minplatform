//! A command of the person's own: FFmpeg's program, run as it was written (`mt_task::options::expand`), a run for each line.
//! Nothing is added but what tells the progress and keeps it from asking questions. Its output gets its name like any other,
//! after it was found to open; what is in it is the command's.
use crate::{av, input::Facts, job::{self, Job, To, STOPPED}};
use ffmpeg_sys_next as ff;
use mt_task::{delivery::Container, options, sound::SoundChoice, task::{self, Trim}, way};
use std::{path::{Path, PathBuf}, process::Command, sync::atomic::AtomicBool};

/// The program with the encoders: named by `MT_FFMPEG`, beside the application, or in the source tree.
pub fn program() -> Option<PathBuf> {
    let here = std::env::current_exe().ok()?; if cfg!(target_os = "macos") && std::env::var_os("MT_FFMPEG").is_none() && let Some(p) = here.ancestors().map(|a| a.join("external/ffmpeg/macos-arm64-encode/bin/ffmpeg")).find(|p| p.is_file()) { return Some(p) }
    min_transcode::program("MT_FFMPEG").or_else(|| std::env::current_dir().ok().map(|d| d.join(if cfg!(windows) { "external/ffmpeg/win64/bin/ffmpeg.exe" } else { "external/ffmpeg/macos-arm64-encode/bin/ffmpeg" })).filter(|p| p.is_file()))
}
/// `{temp}`: a folder for the command's own files, named after the output, so that whoever ends the work can clear it.
pub fn temp_of(output: &Path) -> PathBuf { std::env::temp_dir().join(format!("minTranscode-{}", output.file_stem().map_or(String::new(), |s| s.to_string_lossy().trim_matches('.').to_string()))) }
pub struct Temp(pub PathBuf); impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
pub fn run(lines: &str, path: &str, output: &Path, facts: &Facts, trim: Trim, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Result<(), String> {
    let ff = program().ok_or("FFmpeg's program was not found beside the application.")?;
    let temp = Temp(temp_of(output)); std::fs::create_dir_all(&temp.0).map_err(|e| format!("No room for the command's own files: {e}."))?;
    let sec = |n: i64| seconds(facts, n);
    let runs = options::expand(lines, |p| match p {
        "input" => path.into(), "output" => output.to_string_lossy().into_owned(), "temp" => temp.0.to_string_lossy().into_owned(), "name" => Path::new(path).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()),
        "start" => sec(trim.first), "duration" => sec(trim.frames()), "first" => trim.first.to_string(), "last" => (trim.end - 1).to_string(), _ => trim.frames().to_string() })?;
    let (n, each) = (runs.len() as i64, trim.frames()); progress(0, each * n);
    for (i, args) in runs.into_iter().enumerate() {
        let mut c = Command::new(&ff); c.args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", "error", "-progress", "pipe:1"]).args(&args);
        min_transcode::run_said(c, stop, &mut |f| progress((i as i64 * each + f as i64).min(each * n), each * n)).map_err(|e| if e == "Stopped" { STOPPED.to_string() } else { format!("FFmpeg{}: {}", if n > 1 { format!(", line {}", i + 1) } else { String::new() }, reason(&e)) })?;
    }
    opens(output)
}
/// The output is there, opens, and something is in it.
fn opens(output: &Path) -> Result<(), String> {
    if std::fs::metadata(output).map_or(0, |m| m.len()) == 0 { return Err("The command ended, but wrote no file.".into()) }
    let mut r = crate::av::Reader::open(&output.to_string_lossy()).map_err(|e| format!("The command's file cannot be opened. {e}"))?;
    if r.next()?.is_none() { return Err("The command ended, but its file is empty.".into()) } Ok(())
}
/// Never past the frame it names: a time is cut to the microsecond FFmpeg counts in, not rounded.
fn seconds(f: &Facts, frame: i64) -> String { let r = f.source.rate; let us = frame as i128 * r.den as i128 * 1_000_000 / r.num as i128; format!("{}.{:06}", us / 1_000_000, us % 1_000_000) }

/// What this FFmpeg can put into a kind of file: pictures, sound.
fn holds(extension: &str) -> (bool, bool) { let f = unsafe { ff::av_guess_format(std::ptr::null(), av::c(&format!("x.{extension}")).as_ptr(), std::ptr::null()) }; if f.is_null() { (true, true) } else { unsafe { ((*f).video_codec != ff::AVCodecID::AV_CODEC_ID_NONE, (*f).audio_codec != ff::AVCodecID::AV_CODEC_ID_NONE) } } }
/// What stands before the person's settings, so that a later word of theirs wins: every sound track, as it is where the file
/// can hold it, the timecode, and what players want of an MP4.
fn defaults(w: &[String], extension: &str, sounds: &[(bool, u32, usize)], kbps: Option<u32>, timecode: Option<String>) -> Vec<String> {
    let mut v: Vec<String> = vec![]; let mut put = |a: &[&str]| v.extend(a.iter().map(|s| s.to_string())); let has = |n: &[&str]| options::names_any(w, n); let (pictures, sound) = holds(extension); let kind = Container::of(extension);
    if !has(&["map", "filter_complex", "lavfi", "/filter_complex"]) { if pictures { put(&["-map", "0:v:0"]); } if sound { put(&["-map", "0:a?"]); } }
    if sound && !w.iter().any(|x| ["-c", "-codec", "-acodec"].contains(&x.as_str()) || x.starts_with("-c:a") || x.starts_with("-codec:a")) {
        for (i, (float, bits, channels)) in sounds.iter().enumerate() { match kind {
            Some(Container::Mp4) => { let k = kbps.unwrap_or(160 * *channels as u32); put(&[&format!("-c:a:{i}"), "aac", &format!("-b:a:{i}"), &format!("{k}k")]); }
            Some(c) => put(&[&format!("-c:a:{i}"), if *float && c != Container::Mxf { "pcm_f32le" } else if *bits <= 16 && !*float { "pcm_s16le" } else if *bits <= 24 || c == Container::Mxf { "pcm_s24le" } else { "pcm_s32le" }]), None => {} } } }
    if kind == Some(Container::Mp4) { put(&["-movflags", "+faststart"]); } if matches!(kind, Some(Container::Mov | Container::Mp4)) && w.iter().any(|x| x == "libx265" || x.starts_with("hevc_")) { put(&["-tag:v", "hvc1"]); }
    if let Some(t) = timecode && matches!(kind, Some(Container::Mov | Container::Mp4 | Container::Mxf)) && options::keeps_frames(w) { put(&["-timecode", &t]); } v
}
/// The person's settings, with the file, the trim and the output put around them. FFmpeg reads the file itself; where black, a
/// size, a colour or a choice of sound is asked for, our engine makes the program and hands it on, frame by frame.
pub fn around(job: &Job, lines: &str, output: &Path, facts: &Facts, trim: Trim, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Result<(), String> {
    let d = job.delivery; let l = task::lengths(job.item, d, job.own_tail, facts.source.rate, facts.source.frames)?; let total = l.total(); let made = way::prepares(&facts.source, d, &l, job::look(job.item, d).is_some())?; let w = own_words(lines, &job.item.path, output)?;
    let _temp = if lines.contains("{temp}") { let t = Temp(temp_of(output)); std::fs::create_dir_all(&t.0).map_err(|e| format!("No room for the settings' own files: {e}."))?; Some(t) } else { None };
    let ready = d.prepared(&pixels(facts)); let mut sounds: Vec<(bool, u32, usize)> = facts.sounds.iter().zip(&facts.tracks).map(|(s, t)| (s.float, s.bits, t.channels.len())).collect(); if made && !matches!(d.sound, SoundChoice::AsIs) { let k = sounds.first().map_or((false, 24), |s| (s.0, s.1.max(24))); sounds = vec![(k.0, k.1, 2)]; } if d.sound == SoundChoice::Silent { sounds.clear(); }
    let mut c = Command::new(program().ok_or("FFmpeg's program was not found beside the application.")?); c.args(["-hide_banner", "-nostats", "-loglevel", "error"]);
    if made {
        let t = job::tags_of(facts, &way::pick_with(&facts.source, &ready, job::look(job.item, &ready).is_some())?, job::look(job.item, &ready).is_some());
        for (k, v) in [("-color_primaries", t.primaries as i32), ("-color_trc", t.transfer as i32), ("-colorspace", t.matrix as i32), ("-color_range", t.range as i32), ("-chroma_sample_location", t.chroma as i32)] { c.args([k, &v.to_string()]); } c.args(["-f", "nut", "-i", "pipe:0"]);
    } else { c.args(["-nostdin", "-progress", "pipe:1"]); if job.item.trim.is_some() { c.args(["-ss", &seconds(facts, trim.first), "-t", &seconds(facts, trim.frames())]); } c.arg("-i").arg(&job.item.path); }
    c.args(defaults(&w, d.extension(), &sounds, d.sound_kbps, job::timecode(facts, trim.first, l.head))); c.args(&w); if d.sound == SoundChoice::Silent { c.arg("-an"); } c.arg(output); progress(0, total);
    if !made { min_transcode::run_said(c, stop, &mut |f| progress((f as i64).min(total), total)).map_err(|e| if e == "Stopped" { STOPPED.to_string() } else { format!("FFmpeg: {}", reason(&e)) })?; }
    else {
        use min_transcode::Fed; let gone = std::cell::Cell::new(false);
        let r = min_transcode::run_fed_said(c, stop, &mut |mut to| match job::make(job, &ready, facts, To::Pipe(&mut to, &gone), None, stop, progress) { Ok(_) => Ok(false), Err(_) if gone.get() => Ok(false), Err(e) => Err(e) });
        r.map_err(|e| match e { Fed::Stopped => STOPPED.to_string(), Fed::Said(s) => format!("FFmpeg: {}", reason(&s)), Fed::Feed(e) | Fed::Start(e) => e })?;
    }
    opens(output)
}
fn own_words(lines: &str, path: &str, output: &Path) -> Result<Vec<String>, String> {
    let name = Path::new(path).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()); let temp = temp_of(output).to_string_lossy().into_owned();
    options::settings(lines)?; Ok(options::expand(lines, |p| match p { "name" => name.clone(), "temp" => temp.clone(), _ => format!("{{{p}}}") })?.concat())
}
/// The pixels the program is handed on in: the file's own, or the nearest the graphics card writes.
fn pixels(f: &Facts) -> String { unsafe {
    let r = av::Reader::open(&f.path); let (a, rgb, b) = (f.source.alpha, f.source.rgb, f.source.bits); let deep = if b > 12 { 16 } else if b > 10 { 12 } else { 10 }; let own = r.ok().map(|r| std::mem::transmute::<i32, ff::AVPixelFormat>((*(*r.stream(f.video)).codecpar).format));
    if rgb { return if a { "yuva444p16le".into() } else { format!("yuv444p{deep}le") } }
    let Some(own) = own else { return "yuv422p10le".into() }; let d = &*ff::av_pix_fmt_desc_get(own); let name = av::string(ff::av_get_pix_fmt_name(own)).replace("yuvj", "yuv");
    if d.flags & ff::AV_PIX_FMT_FLAG_PLANAR as u64 != 0 && (name.starts_with("yuv4") || name.starts_with("yuva4")) { return name }
    let n = match (d.log2_chroma_w, d.log2_chroma_h) { (0, _) => "444", (_, 0) => "422", _ => "420" }; if b <= 8 { format!("yuv{n}p") } else { format!("yuv{n}p{deep}le") }
} }
/// Would FFmpeg take these settings? Asked while they are typed: half a second of a test picture, thrown away.
pub fn try_settings(lines: &str, extension: &str, stop: &AtomicBool) -> Result<(), String> {
    options::check_command(lines, extension)?; if options::is_whole(lines) { return program().map(|_| ()).ok_or("FFmpeg's program was not found beside the application.".into()) }
    struct Gone(PathBuf); impl Drop for Gone { fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); } }
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); let to = Gone(std::env::temp_dir().join(format!("minTranscode-try-{}-{}.{extension}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::Relaxed))));
    let w = own_words(lines, "test", &to.0)?; let mut c = Command::new(program().ok_or("FFmpeg's program was not found beside the application.")?);
    c.args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", "error", "-progress", "pipe:1", "-f", "lavfi", "-i", "testsrc2=s=1280x720:r=25:d=0.48,format=yuv422p10le,setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709:range=tv[out0];anullsrc=r=48000:cl=stereo,atrim=duration=0.48[out1]"]);
    if options::copies_picture(&w) { return Ok(()) } c.args(defaults(&w, extension, &[(false, 24, 2)], None, None)).args(&w).arg(&to.0);
    min_transcode::run_said(c, stop, &mut |_| {}).map_err(|e| if e == "Stopped" { STOPPED.to_string() } else { reason(&e) })
}
/// What went wrong, as the program said it: its first complaints, without the addresses it puts before them.
fn reason(said: &str) -> String { let l: Vec<&str> = said.lines().map(|l| { let mut l = l.trim(); while l.starts_with('[') && let Some(i) = l.find("] ") { l = l[i + 2..].trim(); } l }).filter(|l| !l.is_empty()).take(3).collect(); l.join(" ").chars().take(300).collect() }
