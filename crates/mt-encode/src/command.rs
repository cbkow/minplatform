//! A command of the person's own: FFmpeg's program, run as it was written (`mt_task::options::expand`), a run for each line.
//! Nothing is added but what tells the progress and keeps it from asking questions. Its output gets its name like any other,
//! after it was found to open; what is in it is the command's.
use crate::{input::Facts, job::STOPPED};
use mt_task::{options, task::Trim};
use std::{path::{Path, PathBuf}, process::Command, sync::atomic::AtomicBool};

/// The program with the encoders: named by `MT_FFMPEG`, beside the application, or in the source tree.
pub fn program() -> Option<PathBuf> {
    let here = std::env::current_exe().ok()?; if cfg!(target_os = "macos") && std::env::var_os("MT_FFMPEG").is_none() && let Some(p) = here.ancestors().map(|a| a.join("external/ffmpeg/macos-arm64-encode/bin/ffmpeg")).find(|p| p.is_file()) { return Some(p) }
    min_transcode::program("MT_FFMPEG").or_else(|| std::env::current_dir().ok().map(|d| d.join(if cfg!(windows) { "external/ffmpeg/win64/bin/ffmpeg.exe" } else { "external/ffmpeg/macos-arm64-encode/bin/ffmpeg" })).filter(|p| p.is_file()))
}
/// `{temp}`: a folder for the command's own files, named after the output, so that whoever ends the work can clear it.
pub fn temp_of(output: &Path) -> PathBuf { std::env::temp_dir().join(format!("minTranscode-{}", output.file_stem().map_or(String::new(), |s| s.to_string_lossy().trim_matches('.').to_string()))) }
pub fn run(lines: &str, path: &str, output: &Path, facts: &Facts, trim: Trim, stop: &AtomicBool, progress: &mut dyn FnMut(i64, i64)) -> Result<(), String> {
    let ff = program().ok_or("FFmpeg's program was not found beside the application.")?;
    struct Temp(PathBuf); impl Drop for Temp { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }
    let temp = Temp(temp_of(output)); std::fs::create_dir_all(&temp.0).map_err(|e| format!("No room for the command's own files: {e}."))?;
    let sec = |n: i64| format!("{:.6}", n as f64 * facts.source.rate.frame_seconds());
    let runs = options::expand(lines, |p| match p {
        "input" => path.into(), "output" => output.to_string_lossy().into_owned(), "temp" => temp.0.to_string_lossy().into_owned(), "name" => Path::new(path).file_stem().map_or(String::new(), |s| s.to_string_lossy().into_owned()),
        "start" => sec(trim.first), "duration" => sec(trim.frames()), "first" => trim.first.to_string(), "last" => (trim.end - 1).to_string(), _ => trim.frames().to_string() })?;
    let (n, each) = (runs.len() as i64, trim.frames()); progress(0, each * n);
    for (i, args) in runs.into_iter().enumerate() {
        let mut c = Command::new(&ff); c.args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", "error", "-progress", "pipe:1"]).args(&args);
        min_transcode::run_said(c, stop, &mut |f| progress((i as i64 * each + f as i64).min(each * n), each * n)).map_err(|e| if e == "Stopped" { STOPPED.to_string() } else { format!("FFmpeg{}: {}", if n > 1 { format!(", line {}", i + 1) } else { String::new() }, reason(&e)) })?;
    }
    if std::fs::metadata(output).map_or(0, |m| m.len()) == 0 { return Err("The command ended, but wrote nothing to {output}.".into()) }
    let mut r = crate::av::Reader::open(&output.to_string_lossy()).map_err(|e| format!("The command's file cannot be opened. {e}"))?;
    if r.next()?.is_none() { return Err("The command ended, but its file is empty.".into()) } Ok(())
}
/// What went wrong, as the program said it: its first complaints, without the addresses it puts before them.
fn reason(said: &str) -> String { let l: Vec<&str> = said.lines().map(|l| if l.starts_with('[') && let Some(i) = l.find("] ") { l[i + 2..].trim() } else { l.trim() }).filter(|l| !l.is_empty()).take(3).collect(); l.join(" ").chars().take(300).collect() }
