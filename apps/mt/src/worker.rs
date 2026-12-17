//! The worker: this program without a window (`--worker`), one output after another, told by lines of JSON. A file that
//! brings an encoder down takes the worker with it and nothing else; to stop, the worker is ended. It stays for the next
//! output, so what it has set up (the graphics card's shaders: seconds on Windows) is set up once.
//!
//! In:  `{"item":…, "delivery":…, "own_tail":…, "folder":…, "output":…, "date":…}`
//! Out: `{"frames":n,"of":m}` as it goes, then `{"done":path}` or `{"failed":why}`.
use mt_task::{delivery::{Delivery, Pad}, task::Item};
use serde::{Deserialize, Serialize};
use std::{io::{BufRead, Write}, path::Path, sync::atomic::AtomicBool, time::{Duration, Instant}};

#[derive(Serialize, Deserialize)]
pub struct Order { pub item: Item, pub delivery: Delivery, pub own_tail: Pad, pub folder: String, pub output: String, pub date: String }
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Say { Progress { frames: i64, of: i64 }, Done { done: String, #[serde(default)] bytes: u64 }, Failed { failed: String } }

/// What a stopped or crashed worker left half-made.
pub fn sweep(folder: &str, output: &str, d: &Delivery) {
    let p = Path::new(folder).join(mt_task::name::working(output, d.extension())); if d.at_most().is_some() { let _ = std::fs::remove_file(mt_encode::job::beside(&p)); } if d.is_command() || d.at_most().is_some() { let t = mt_encode::command::temp_of(&p); for _ in 0..20 { match std::fs::remove_dir_all(&t) { Err(e) if e.kind() != std::io::ErrorKind::NotFound => std::thread::sleep(Duration::from_millis(50)), _ => break } } }
    // Windows lets a file go a moment after the process that held it
    for _ in 0..20 { match std::fs::remove_file(&p) { Ok(()) => return, Err(e) if e.kind() == std::io::ErrorKind::NotFound => return, Err(_) => std::thread::sleep(Duration::from_millis(50)) } }
    log::warn!("{} could not be removed", p.display());
}

/// Windows: a job that ends what is in it when this process goes, however it goes. Its handle is never closed.
#[cfg(windows)]
fn fence() { use windows_sys::Win32::System::{JobObjects::*, Threading::GetCurrentProcess}; unsafe { let j = CreateJobObjectW(std::ptr::null(), std::ptr::null()); let mut i: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed(); i.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE; if j.is_null() || SetInformationJobObject(j, JobObjectExtendedLimitInformation, (&raw const i).cast(), std::mem::size_of_val(&i) as u32) == 0 || AssignProcessToJobObject(j, GetCurrentProcess()) == 0 { log::warn!("a command may outlive its worker"); } } }

pub fn run() {
    #[cfg(windows)] fence();
    // it gives way to whatever the person does
    #[cfg(unix)] unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, 10); }
    let (tx, rx) = std::sync::mpsc::channel::<Order>(); let busy: std::sync::Arc<std::sync::Mutex<Option<(String, String, Delivery)>>> = Default::default(); let b = busy.clone();
    // the window's end of the pipe closes when the window is gone, however it went: the worker goes too, and leaves no half file
    std::thread::spawn(move || { for l in std::io::stdin().lock().lines() { let Ok(l) = l else { break }; match serde_json::from_str(&l) { Ok(o) => { let _ = tx.send(o); } Err(e) => { tell(&Say::Failed { failed: format!("This output's settings cannot be read: {e}.") }); } } } if let Some((f, o, d)) = b.lock().unwrap().take() { sweep(&f, &o, &d); }
        // and whatever it started (`queue.rs` gave it a group of its own)
        #[cfg(unix)] unsafe { if libc::getpgrp() == libc::getpid() { libc::kill(0, libc::SIGKILL); } } std::process::exit(0) });
    while let Ok(o) = rx.recv() {
        *busy.lock().unwrap() = Some((o.folder.clone(), o.output.clone(), o.delivery.clone())); let mut last = Instant::now() - Duration::from_secs(1);
        let job = mt_encode::Job { item: &o.item, delivery: &o.delivery, own_tail: o.own_tail, color: None, folder: o.folder.clone().into(), output: &o.output, date: &o.date };
        let r = mt_encode::run(&job, &AtomicBool::new(false), &mut |frames, of| if last.elapsed() > Duration::from_millis(200) { last = Instant::now(); tell(&Say::Progress { frames, of }); });
        *busy.lock().unwrap() = None; tell(&match r { Ok(d) => Say::Done { bytes: d.bytes, done: d.file.to_string_lossy().into_owned() }, Err(failed) => Say::Failed { failed } });
    }
}
fn tell(s: &Say) { let mut o = std::io::stdout().lock(); let _ = writeln!(o, "{}", serde_json::to_string(s).expect("plain data")); let _ = o.flush(); }
