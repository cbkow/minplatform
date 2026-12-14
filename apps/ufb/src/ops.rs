//! File operations (canon rows 436, 437, 455 a, 468): ONE engine of ours on both systems, on each system's own
//! per-file copy routine - macOS `copyfile` (a clone where the volume can, everything of the file kept), Windows
//! `CopyFileEx`. Step 3a: New Folder, Rename, Duplicate, Move to Trash, Delete Immediately, and Undo. Step 3b: copy and
//! move into another folder ([`Op::Transfer`]) - a name that is taken is ASKED about (replace, skip, keep both; for all),
//! two folders of one name MERGE (row 468, point 5), a move on one volume is a rename, a move into its own subfolder is
//! refused, progress is told and the whole can be called off (what is done stays done, and can be undone).
//!
//! What holds for every operation:
//! - it runs on the engine's own thread, never on a window's; a window hears of it by a [`Report`];
//! - nothing that exists is ever replaced: a rename or a finished copy takes its name only if the name is free, and
//!   the system itself is asked to refuse otherwise (no "look, then act");
//! - a copy is written under a partial name beside its destination and takes its real name when it is whole: what is
//!   interrupted leaves nothing with a real name;
//! - every operation says which folders it changed (row 438: the panes read those again - there is no watcher);
//! - Undo (row 468, point 4): one list for the application, for the session. Undoing a copy moves the copies to the
//!   Trash - never deletes; an item that changed since is left alone, and said.
//!
//! THE SAFETY BELT (row 468, point 2): until the owner's word, this build changes nothing outside the folders it was
//! started with ([`Guard`]). Everything here goes through it.
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex, OnceLock};

/// The folders this build may change things in.
#[derive(Clone, Debug, Default)]
pub struct Guard { roots: Vec<PathBuf>, /// no belt (the test package, the release - `identity.rs`): everything may be changed
    open: bool }
pub const GUARDED: &str = "This development build only changes files inside the folders it was started with.";
impl Guard {
    pub fn new(roots: &[PathBuf]) -> Guard { Guard { roots: roots.iter().filter_map(|r| std::fs::canonicalize(r).ok()).collect(), open: false } }
    /// The guard of a build without the belt: it allows everything.
    pub fn none() -> Guard { Guard { roots: vec![], open: true } }
    /// `path` (it need not exist yet) lies INSIDE one of the folders - the folders themselves are not to be renamed or
    /// removed. Its enclosing folder is resolved, so that a link cannot lead outside.
    pub fn allows(&self, path: &Path) -> bool {
        if self.open { return true }
        let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return false };
        let Ok(parent) = std::fs::canonicalize(parent) else { return false }; let full = parent.join(name);
        self.roots.iter().any(|r| full.starts_with(r) && full != *r)
    }
    fn check(&self, path: &Path) -> Result<(), String> { if self.allows(path) { Ok(()) } else { Err(GUARDED.into()) } }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    NewFolder { dir: PathBuf },
    /// A folder named by the day (`YYMMDD`) or the time of day (`HHMM`), row 589: `base`, or `base` with the first
    /// of a-z that is free (1.4.2's "New Date Folder" and "New Time Folder").
    NewStamped { dir: PathBuf, base: String },
    /// 1.4.2's "New UFB Folder" (row 590): `<YYMMDD><letter>_<label>`, the letter the first no FOLDER of the day carries.
    NewDated { dir: PathBuf, label: String },
    Rename { path: PathBuf, name: String },
    /// Several are renamed in one step (row 528): each entry and its new name. All of them, or none.
    RenameMany { pairs: Vec<(PathBuf, String)> },
    Duplicate { paths: Vec<PathBuf> },
    /// Duplicate an image sequence AS a sequence: every frame is copied beside itself under the copy's name of the
    /// sequence's BASE, its frame number kept (`shot_010 copy.1001.exr`, not `shot_010.1001 copy.exr`). Each frame:
    /// (the file, the base, what follows the base in its name - separator, number, extension).
    DuplicateSequence { frames: Vec<(PathBuf, String, String)> },
    Trash { paths: Vec<PathBuf> },
    /// For good, at once: asked about before it is ever sent here.
    Delete { paths: Vec<PathBuf> },
    /// Copy (or move) these INTO the folder `dest`.
    Transfer { paths: Vec<PathBuf>, dest: PathBuf, mv: bool },
    /// What a copy or a move could not do is tried again: each item into the folder it was going into.
    Retry { items: Vec<Failure>, mv: bool },
    /// A job is made in the jobs folder `parent`, by that folder's project type (rows 461, 502).
    NewJob { parent: PathBuf, number: String, name: String },
    /// An item is added to a job's section `dir`, by the kind the project type gives the section.
    AddItem { dir: PathBuf, name: String },
    /// A web link's file is made in `dir` (row 585); a minNotes collection with one note (row 587).
    NewLink { dir: PathBuf, name: String, url: String },
    NewNote { dir: PathBuf, name: String },
    /// Something another worker made (an archive, what was unpacked from one) joins the undo list under its name.
    Note { made: PathBuf, label: &'static str },
    Undo,
    /// What was undone last is done again (row 527).
    Redo,
    /// Undo and Redo of ONE entry of their lists, by its number: what was the newest when the key was pressed. (The
    /// engine takes one operation after another: an Undo pressed while a long copy ran used to wait for it - and then
    /// undid THAT copy, the newest by then, not what the menu had named.) An entry that is gone: nothing is done.
    UndoOf(u64), RedoOf(u64),
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { NewFolder, Rename, Duplicate, Trash, Delete, Undo, Copy, Move, NewJob, AddItem, Extract, Compress, Transcode, NewLink, NewNote, NewStamped }

/// What to do about a name that is taken. `Stop`: nothing more of this operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice { Replace, Skip, KeepBoth, Stop }
/// A name that is taken, as it is asked about: the item, the folder it goes into, whether more of them may follow.
#[derive(Clone, Debug, PartialEq)]
pub struct Conflict { pub name: String, pub dest: PathBuf, pub mv: bool, /// not a name that is taken: there may not be room for all of it (bytes needed, bytes free). "Keep Both" is the answer that goes on.
    pub room: Option<(u64, u64)> }
/// How a running operation stands, for the status bar.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status { pub label: String, pub items: (u64, u64), pub bytes: (u64, u64), pub current: String, /// bytes a second of late; the seconds left at that pace (none: not known yet)
    pub rate: u64, pub left: Option<u64>, /// the task of the list this is
    pub task: Option<u64> }
/// What a running operation is given: how to call it off, where to say how it stands, whom to ask.
pub struct Ctl<'a> { pub cancel: &'a AtomicBool, pub status: &'a Mutex<Option<Status>>, pub ask: &'a mut dyn FnMut(&Conflict) -> (Choice, bool) }

/// What an operation did. `origin`: the window that asked (it chooses what was made).
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub origin: u64, pub kind: Option<Kind>,
    /// the folders whose listing changed; what now exists because of it (to choose)
    pub changed: Vec<PathBuf>, pub made: Vec<PathBuf>,
    /// what was renamed or moved, whole: (where it was, where it is). The metadata that hangs on a path follows it (row 493).
    pub moved: Vec<(PathBuf, PathBuf)>,
    /// what went wrong, in plain words (some of it may have been done all the same)
    pub error: Option<String>,
    /// Move to Trash on a volume that has none: these are still there, and the window asks whether to delete them
    pub no_trash: Vec<PathBuf>,
    /// jobs an undo took away again (to the Trash): they leave the sidebar
    pub unmade: Vec<PathBuf>,
    /// an archive that wants a password before it is unpacked (and whether one was already tried)
    pub password: Option<(PathBuf, bool)>,
    /// something to say that is no failure (entries of an archive that were left out)
    pub notice: Option<String>,
    /// a copy or a move that ended at a question answered "Stop" (or that nobody was there to answer): not all of it was done
    pub stopped: bool,
    /// what a copy or a move could not do, each with its reason (the first five hundred by name; how many more)
    pub failed: Vec<Failure>, pub more_failed: u64,
}
/// One item a copy or a move could not do: what, the folder it was going into, why - and the folder asked for that
/// it is a part of (none: it was asked for itself).
#[derive(Clone, Debug, PartialEq)]
pub struct Failure { pub src: PathBuf, pub dir: PathBuf, pub why: String, pub within: Option<PathBuf> }

/// (size, modification time) of what a copy made: undo leaves an item alone that is not as it was made.
type Stamp = (u64, Option<std::time::SystemTime>);
fn stamp(p: &Path) -> Option<Stamp> { let m = std::fs::symlink_metadata(p).ok()?; Some((if m.is_dir() { 0 } else { m.len() }, m.modified().ok())) }

enum Record { NewFolder(PathBuf), /// several renamed in one step: (as it was, as it is)
    Renames(Vec<(PathBuf, PathBuf)>), /// a job (`job`) or an item of a section, made by the project type
    Made { path: PathBuf, job: bool }, /// what a worker of the tasks' lane made
    Result { path: PathBuf, label: &'static str }, Rename { from: PathBuf, to: PathBuf }, Copies(Vec<(PathBuf, Stamp)>), Trash(Vec<(PathBuf, PathBuf)>),
    /// a copy or a move into a folder: what was copied; what was moved (from, to); what was replaced (where it was, where in the Trash it is)
    Transfer { mv: bool, copied: Vec<(PathBuf, Stamp)>, moved: Vec<(PathBuf, PathBuf)>, replaced: Vec<(PathBuf, PathBuf)>, /// folders a move made where it went
        dirs: Vec<PathBuf> } }
impl Record {
    fn label(&self) -> String {
        let items = |n: usize| if n == 1 { "1 Item".to_string() } else { format!("{n} Items") };
        match self { Record::NewFolder(_) => "New Folder".into(), Record::Renames(v) => format!("Rename of {}", items(v.len())), Record::Made { job, .. } => if *job { "New Job".into() } else { "Add Item".into() }, Record::Result { label, .. } => label.to_string(), Record::Rename { .. } => "Rename".into(), Record::Copies(v) => format!("Duplicate of {}", items(v.len())), Record::Trash(v) => format!("Move to Trash of {}", items(v.len())),
            Record::Transfer { mv, copied, moved, .. } => format!("{} of {}", if *mv { "Move" } else { "Copy" }, items(copied.len() + moved.len())) }
    }
}

// ---------------------------------------------------------------- names

/// Each system's own word for a new folder, and for the second one.
pub fn new_folder_name(n: usize) -> String {
    if cfg!(windows) { if n <= 1 { "New folder".into() } else { format!("New folder ({n})") } } else if n <= 1 { "untitled folder".into() } else { format!("untitled folder {n}") }
}
/// Each system's own name for a copy beside its original: `plate copy.exr`, `plate copy 2.exr` (Finder);
/// `plate - Copy.exr`, `plate - Copy (2).exr` (Explorer). A folder has no extension to keep.
pub fn copy_name(name: &str, dir: bool, n: usize) -> String {
    let (stem, ext) = match name.rfind('.') { Some(i) if !dir && i > 0 && i + 1 < name.len() => (&name[..i], &name[i..]), _ => (name, "") };
    if cfg!(windows) { if n <= 1 { format!("{stem} - Copy{ext}") } else { format!("{stem} - Copy ({n}){ext}") } } else if n <= 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") }
}
/// Why a name cannot be given, in the system's usual words; none: it can.
pub fn name_fault(name: &str) -> Option<String> {
    if name.is_empty() || name == "." || name == ".." { return Some("A name is needed.".into()) }
    let bad: &[char] = if cfg!(windows) { &['\\', '/', ':', '*', '?', '"', '<', '>', '|'] } else { &['/'] };
    if let Some(c) = name.chars().find(|c| bad.contains(c) || *c == '\0') { return Some(format!("A name cannot contain \u{201c}{c}\u{201d}.")) }
    if cfg!(target_os = "macos") && name.contains(':') { return Some("A name cannot contain \u{201c}:\u{201d}.".into()) }
    if cfg!(windows) && (name.ends_with('.') || name.ends_with(' ')) { return Some("A name cannot end with a dot or a space.".into()) }
    if name.len() > 255 { return Some("The name is too long.".into()) }
    None
}
/// The name of the second of two that are both kept: `plate 2.exr` (Finder), `plate (2).exr` (Explorer).
pub fn keep_both_name(name: &str, dir: bool, n: usize) -> String {
    let (stem, ext) = match name.rfind('.') { Some(i) if !dir && i > 0 && i + 1 < name.len() => (&name[..i], &name[i..]), _ => (name, "") };
    if cfg!(windows) { format!("{stem} ({n}){ext}") } else { format!("{stem} {n}{ext}") }
}
/// A name with `find` replaced by `with` wherever it stands - in the name itself, not in a file's extension (a
/// folder has none). Letters' case counts. Nothing to find: the name as it is.
pub fn replaced_name(name: &str, dir: bool, find: &str, with: &str) -> String {
    if find.is_empty() { return name.to_string() }
    let cut = if dir { name.len() } else { match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => i, _ => name.len() } };
    format!("{}{}", name[..cut].replace(find, with), &name[cut..])
}
pub fn taken(name: &str) -> String { format!("The name \u{201c}{name}\u{201d} is already taken. Please choose a different name.") }

fn plain(e: &std::io::Error) -> String { crate::lister::plain(e) }
fn name_of(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }

// ---------------------------------------------------------------- the system's routines

/// Windows: a path as the system's own copy and rename take it at ANY length - whole, with backslashes, in the long
/// form (`\\?\C:\...`, `\\?\UNC\server\share\...`). In the plain form they stop at 260 characters, which a render's
/// folders pass easily: the folder was listed and measured (those calls lengthen a path themselves) and then one
/// file in it "did not exist".
#[cfg(windows)]
fn long(p: &Path) -> windows::core::HSTRING {
    let abs = std::path::absolute(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().replace('/', "\\");
    let s = if abs.starts_with("\\\\?\\") || abs.starts_with("\\\\.\\") { abs } else if let Some(unc) = abs.strip_prefix("\\\\") { format!("\\\\?\\UNC\\{unc}") } else { format!("\\\\?\\{abs}") };
    windows::core::HSTRING::from(s)
}

/// `from` takes the name `to` ONLY if nothing has it: the system refuses otherwise (no look-then-act).
pub fn rename_no_replace(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")] {
        use std::os::unix::ffi::OsStrExt;
        let (a, b) = (std::ffi::CString::new(from.as_os_str().as_bytes())?, std::ffi::CString::new(to.as_os_str().as_bytes())?);
        if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_EXCL) } == 0 { return Ok(()) }
        let e = std::io::Error::last_os_error();
        // a volume that cannot do it in one step (some shares): look, then rename - the best there is
        if e.raw_os_error() == Some(libc::ENOTSUP) { if std::fs::symlink_metadata(to).is_ok() { return Err(std::io::ErrorKind::AlreadyExists.into()) } return std::fs::rename(from, to) }
        Err(e)
    }
    #[cfg(windows)] {
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
        unsafe { MoveFileExW(&long(from), &long(to), MOVE_FILE_FLAGS(0)) }.map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xffff))
    }
    #[cfg(not(any(target_os = "macos", windows)))] { if std::fs::symlink_metadata(to).is_ok() { return Err(std::io::ErrorKind::AlreadyExists.into()) } std::fs::rename(from, to) }
}

/// The two names are ONE item (a volume that does not tell the case of letters apart shows it under both).
fn same_item(a: &Path, b: &Path) -> bool {
    #[cfg(unix)] { use std::os::unix::fs::MetadataExt; match (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) { (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(), _ => false } }
    #[cfg(not(unix))] { match (std::fs::canonicalize(a), std::fs::canonicalize(b)) { (Ok(x), Ok(y)) => x == y, _ => false } }
}
/// A rename that changes only the CASE of the name's letters. On a volume that does not tell them apart the new
/// name "is taken" by the item itself, and it is renamed all the same; on one that does, another item may truly
/// have the name - and is never replaced (it was, before: `Plate.exr` renamed to `plate.exr` took that file's place).
pub fn rename_case(from: &Path, to: &Path) -> std::io::Result<()> {
    match rename_no_replace(from, to) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && same_item(from, to) => std::fs::rename(from, to),
        r => r,
    }
}

/// What a copy is told while it runs; set `cancel` to stop it (the partial file is removed).
pub struct Progress<'a> { pub cancel: &'a AtomicBool, pub bytes: &'a mut dyn FnMut(u64) }

/// One file (or link), by the system's own routine, to a name that must be free. Everything of the file is kept:
/// its times, its permissions, its extended attributes; on a volume that can, the copy is a clone.
fn copy_file(src: &Path, dst: &Path, pr: &mut Progress) -> std::io::Result<()> {
    // (a clone is done in one step and asks nobody: what was called off is not begun)
    if pr.cancel.load(Ordering::Relaxed) { return Err(std::io::ErrorKind::Interrupted.into()) }
    #[cfg(target_os = "macos")] {
        use std::os::unix::ffi::OsStrExt;
        extern "C" fn status(what: libc::c_int, stage: libc::c_int, state: libc::copyfile_state_t, _src: *const libc::c_char, _dst: *const libc::c_char, ctx: *mut libc::c_void) -> libc::c_int {
            let pr = unsafe { &mut *(ctx as *mut Progress) };
            if pr.cancel.load(Ordering::Relaxed) { return libc::COPYFILE_QUIT }
            if what == libc::COPYFILE_COPY_DATA && stage == libc::COPYFILE_PROGRESS { let mut done: libc::off_t = 0; unsafe { libc::copyfile_state_get(state, libc::COPYFILE_STATE_COPIED as u32, &mut done as *mut _ as *mut libc::c_void); } (pr.bytes)(done as u64); }
            libc::COPYFILE_CONTINUE
        }
        let (a, b) = (std::ffi::CString::new(src.as_os_str().as_bytes())?, std::ffi::CString::new(dst.as_os_str().as_bytes())?);
        unsafe {
            let state = libc::copyfile_state_alloc();
            let cb: libc::copyfile_callback_t = Some(status);
            libc::copyfile_state_set(state, libc::COPYFILE_STATE_STATUS_CB as u32, std::mem::transmute::<libc::copyfile_callback_t, *const libc::c_void>(cb));
            libc::copyfile_state_set(state, libc::COPYFILE_STATE_STATUS_CTX as u32, pr as *mut Progress as *const libc::c_void);
            let r = libc::copyfile(a.as_ptr(), b.as_ptr(), state, libc::COPYFILE_METADATA | libc::COPYFILE_DATA | libc::COPYFILE_CLONE | libc::COPYFILE_EXCL | libc::COPYFILE_NOFOLLOW);
            let e = std::io::Error::last_os_error(); libc::copyfile_state_free(state);
            if r == 0 { Ok(()) } else if pr.cancel.load(Ordering::Relaxed) { Err(std::io::ErrorKind::Interrupted.into()) } else { Err(e) }
        }
    }
    #[cfg(windows)] {
        use windows::Win32::Storage::FileSystem::{CopyFileExW, COPYFILE_FLAGS};
        unsafe extern "system" fn routine(_total: i64, done: i64, _st: i64, _sd: i64, _n: u32, _why: windows::Win32::Storage::FileSystem::LPPROGRESS_ROUTINE_CALLBACK_REASON, _s: windows::Win32::Foundation::HANDLE, _d: windows::Win32::Foundation::HANDLE, ctx: *const std::ffi::c_void) -> windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS {
            use windows::Win32::Storage::FileSystem::COPYPROGRESSROUTINE_PROGRESS as P;
            let pr = unsafe { &mut *(ctx as *mut Progress) }; if pr.cancel.load(Ordering::Relaxed) { return P(1) }   // PROGRESS_CANCEL
            (pr.bytes)(done.max(0) as u64); P(0)   // PROGRESS_CONTINUE
        }
        // COPY_FILE_FAIL_IF_EXISTS | COPY_FILE_COPY_SYMLINK - and for a large file COPY_FILE_NO_BUFFERING (0x1000): its
        // bytes do not go through the system's cache, which a copy of many gigabytes otherwise fills until the machine drags
        let big = std::fs::symlink_metadata(src).is_ok_and(|m| m.is_file() && m.len() >= 256 << 20);
        let mut r = unsafe { CopyFileExW(&long(src), &long(dst), Some(routine), Some(pr as *mut Progress as *const std::ffi::c_void), None, COPYFILE_FLAGS(0x1 | 0x800 | if big { 0x1000 } else { 0 })) };
        // (a volume that will not have it unbuffered - ERROR_INVALID_PARAMETER: the usual way)
        if big && r.as_ref().is_err_and(|e| e.code().0 & 0xffff == 87) && !pr.cancel.load(Ordering::Relaxed) { r = unsafe { CopyFileExW(&long(src), &long(dst), Some(routine), Some(pr as *mut Progress as *const std::ffi::c_void), None, COPYFILE_FLAGS(0x1 | 0x800)) }; }
        r.map_err(|e| if pr.cancel.load(Ordering::Relaxed) { std::io::ErrorKind::Interrupted.into() } else { std::io::Error::from_raw_os_error(e.code().0 & 0xffff) })
    }
    #[cfg(not(any(target_os = "macos", windows)))] { if pr.cancel.load(Ordering::Relaxed) { return Err(std::io::ErrorKind::Interrupted.into()) } if std::fs::symlink_metadata(dst).is_ok() { return Err(std::io::ErrorKind::AlreadyExists.into()) } let n = std::fs::copy(src, dst)?; (pr.bytes)(n); Ok(()) }
}
/// A folder's own times and attributes onto its copy (after its entries are in: writing them changes its time).
fn copy_dir_meta(src: &Path, dst: &Path) {
    #[cfg(target_os = "macos")] { use std::os::unix::ffi::OsStrExt;
        if let (Ok(a), Ok(b)) = (std::ffi::CString::new(src.as_os_str().as_bytes()), std::ffi::CString::new(dst.as_os_str().as_bytes())) { unsafe { libc::copyfile(a.as_ptr(), b.as_ptr(), std::ptr::null_mut(), libc::COPYFILE_METADATA | libc::COPYFILE_STAT); } } }
    // (Windows: a folder is opened only with FILE_FLAG_BACKUP_SEMANTICS, and FILE_WRITE_ATTRIBUTES is all that is asked for - its time was never kept)
    #[cfg(windows)] { use std::os::windows::fs::OpenOptionsExt; if let (Ok(m), Ok(f)) = (std::fs::metadata(src), std::fs::OpenOptions::new().access_mode(0x0100).custom_flags(0x0200_0000).open(dst)) { if let Ok(t) = m.modified() { let _ = f.set_modified(t); } } }
    #[cfg(not(any(target_os = "macos", windows)))] { if let (Ok(m), Ok(f)) = (std::fs::metadata(src), std::fs::File::open(dst)) { if let Ok(t) = m.modified() { let _ = f.set_modified(t); } } }
}
/// The name a file has while its copy is not whole.
/// (A name near the longest a volume takes - 255 - has no room for what is put around it: it is cut, and told
/// apart by a number made of the whole name.)
fn partial(dst: &Path) -> PathBuf { beside(dst, "ufb-partial") }
/// A name of our own beside `dst`: `.<its name>.<tag>`.
fn beside(dst: &Path, tag: &str) -> PathBuf {
    let name = name_of(dst);
    if name.len() <= 200 { return dst.with_file_name(format!(".{name}.{tag}")) }
    let mut cut = 160; while !name.is_char_boundary(cut) { cut -= 1; }
    let sum = name.bytes().fold(0xcbf29ce484222325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100000001b3));
    dst.with_file_name(format!(".{}.{sum:016x}.{tag}", &name[..cut]))
}

/// A file marked "Locked" in the Finder. Its copy takes the mark with everything else of the file - and could then
/// neither be given its name nor be taken away again: the mark is lifted from the unfinished copy and set on the whole one.
fn is_locked(m: &std::fs::Metadata) -> bool { #[cfg(target_os = "macos")] { use std::os::macos::fs::MetadataExt; m.is_file() && m.st_flags() & libc::UF_IMMUTABLE != 0 } #[cfg(not(target_os = "macos"))] { let _ = m; false } }
fn set_lock(p: &Path, on: bool) {
    #[cfg(target_os = "macos")] { use std::os::macos::fs::MetadataExt; use std::os::unix::ffi::OsStrExt;
        let Ok(m) = std::fs::symlink_metadata(p) else { return }; if !m.is_file() { return }
        let (has, want) = (m.st_flags(), if on { m.st_flags() | libc::UF_IMMUTABLE } else { m.st_flags() & !libc::UF_IMMUTABLE });
        if has != want { if let Ok(c) = std::ffi::CString::new(p.as_os_str().as_bytes()) { unsafe { libc::chflags(c.as_ptr(), want); } } } }
    #[cfg(not(target_os = "macos"))] { let _ = (p, on); }
}
/// One file (or link) to `dst`, a name that must be free: it appears under that name only when it is whole. On
/// failure or cancel nothing of it is left.
fn copy_whole(src: &Path, dst: &Path, meta: &std::fs::Metadata, pr: &mut Progress) -> std::io::Result<()> {
    let part = partial(dst); if std::fs::remove_file(&part).is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied) { set_lock(&part, false); let _ = std::fs::remove_file(&part); }
    let locked = is_locked(meta);
    // (row 468, point 6: the system's routine is trusted; the sizes are compared)
    let whole = |_: ()| if meta.is_file() && std::fs::symlink_metadata(&part).map(|m| m.len()).ok() != Some(meta.len()) { Err(std::io::Error::other("the copy is not the size of the original")) } else { Ok(()) };
    let r = copy_file(src, &part, pr).and_then(whole).and_then(|_| { if locked { set_lock(&part, false); } rename_no_replace(&part, dst) });
    match &r { Ok(()) => if locked { set_lock(dst, true); }, Err(_) => { if locked { set_lock(&part, false); } let _ = std::fs::remove_file(&part); } }
    r
}

/// Copy a file, a link or a whole folder to `dst`, which must not exist - ALL of it or nothing: on failure or cancel
/// what this call made is removed again (it made all of it: `dst` was free). A duplicate and an undo use it; a copy
/// into another folder keeps what it could do ([`Run::tree`]).
pub fn copy_tree(src: &Path, dst: &Path, pr: &mut Progress) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(src)?;
    if !meta.is_dir() { return copy_whole(src, dst, &meta, pr) }
    std::fs::create_dir(dst)?;   // fails when the name is taken
    let r = (|| -> std::io::Result<()> {
        for e in std::fs::read_dir(src)? { let e = e?; if pr.cancel.load(Ordering::Relaxed) { return Err(std::io::ErrorKind::Interrupted.into()) } copy_tree(&e.path(), &dst.join(e.file_name()), pr)?; }
        Ok(())
    })();
    match r { Ok(()) => { copy_dir_meta(src, dst); Ok(()) } Err(e) => { let _ = std::fs::remove_dir_all(dst); Err(e) } }
}

/// Move to the Trash (the Recycle Bin). Ok: where the item is now, when the system says (macOS; it is what Undo
/// moves back). `Err(None)`: the volume has no trash - nothing was done.
fn trash(path: &Path) -> Result<Option<PathBuf>, Option<String>> {
    #[cfg(target_os = "macos")] {
        use objc2_foundation::{NSFileManager, NSString, NSURL};
        // (two items of one name sent to the Trash at the same moment - by another application, another thread - can
        // collide there: the system refuses one; asked again, it finds it a free name)
        let once = || objc2::rc::autoreleasepool(|_| {
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy())); let mut out = None;
            match NSFileManager::defaultManager().trashItemAtURL_resultingItemURL_error(&url, Some(&mut out)) {
                Ok(()) => { let at = out.and_then(|u| u.path()).map(|p| PathBuf::from(p.to_string())); #[cfg(test)] if let Some(at) = &at { tests::TRASHED.with(|t| t.borrow_mut().push(at.clone())); } Ok(at) }
                // NSFeatureUnsupportedError: the volume has no trash
                Err(e) if e.code() == 3328 => Err(None),
                Err(e) => Err(Some(e.localizedDescription().to_string())),
            }
        });
        let mut r = once(); for _ in 0..3 { if !matches!(r, Err(Some(_))) || std::fs::symlink_metadata(path).is_err() { break } std::thread::sleep(std::time::Duration::from_millis(40)); r = once(); }
        r
    }
    #[cfg(windows)] {
        let since = std::time::SystemTime::now(); let s = win_trash(path)?;
        let at = win_recycled(&[s], since).pop().flatten(); #[cfg(test)] if let Some(at) = &at { tests::TRASHED.with(|t| t.borrow_mut().push(at.clone())); } Ok(at)
    }
    #[cfg(not(any(target_os = "macos", windows)))] { let _ = path; Err(None) }
}

/// Windows: the item goes to the Recycle Bin. Ok: its path as the shell took it (where the bin put it is looked up
/// afterwards, [`win_recycled`] - once for all of them when there are many). `Err(None)`: there is no bin for it.
#[cfg(windows)]
fn win_trash(path: &Path) -> Result<String, Option<String>> {
    use windows::Win32::UI::Shell::{SHFileOperationW, SHFILEOPSTRUCTW};
    // the shell's own delete with "allow undo": the Recycle Bin, no question, no window of the shell's. (FO_DELETE = 3;
    // FOF_SILENT 0x4 | FOF_NOCONFIRMATION 0x10 | FOF_ALLOWUNDO 0x40 | FOF_NOERRORUI 0x400.) The shell takes an
    // absolute path with backslashes, never the `\\?\` form (S18), ended by two zeros.
    let s = path.to_string_lossy().replace('/', "\\"); let s = s.strip_prefix("\\\\?\\").unwrap_or(&s).to_string();
    // A share has NO Recycle Bin: asked to "delete, undo allowed" there the shell deletes for good - and we told it
    // to ask nothing. So it is not asked at all: the window asks the owner first (row 468, point 3).
    // And the same wherever the bin would not take it: a removable drive has none, a drive's bin can be switched off,
    // an item can be larger than its bin - there too the shell deletes for good, and says it succeeded.
    if s.starts_with("\\\\") || win_no_bin(&s, path) { return Err(None) }
    let from: Vec<u16> = s.encode_utf16().chain([0, 0]).collect();
    let mut op = SHFILEOPSTRUCTW { wFunc: 3, pFrom: windows::core::PCWSTR(from.as_ptr()), fFlags: 0x4 | 0x10 | 0x40 | 0x400, ..Default::default() };
    let r = unsafe { SHFileOperationW(&mut op) };
    if r == 0 && !op.fAnyOperationsAborted.as_bool() { Ok(s) } else { Err(Some(format!("it could not be moved to the Recycle Bin (code {r})"))) }
}

/// How many items and bytes a copy of `p` is (links are not followed).
fn measure(p: &Path, cancel: &AtomicBool, items: &mut u64, bytes: &mut u64) {
    if cancel.load(Ordering::Relaxed) { return }
    let Ok(m) = std::fs::symlink_metadata(p) else { return }; *items += 1;
    if m.is_dir() { if let Ok(rd) = std::fs::read_dir(p) { for e in rd.flatten() { measure(&e.path(), cancel, items, bytes); } } } else { *bytes += m.len(); }
}
/// The volume is another one: a rename cannot do it.
fn other_volume(e: &std::io::Error) -> bool { #[cfg(unix)] { e.raw_os_error() == Some(libc::EXDEV) } #[cfg(windows)] { e.raw_os_error() == Some(17) } #[cfg(not(any(unix, windows)))] { let _ = e; false } }
/// Move one item to a name that is free: a rename on one volume; across volumes a whole copy, and only then the
/// original goes.
fn move_one(from: &Path, to: &Path, pr: &mut Progress) -> std::io::Result<()> {
    match rename_no_replace(from, to) {
        Err(e) if other_volume(&e) => { copy_tree(from, to, pr)?; if std::fs::symlink_metadata(from)?.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) } }
        r => r,
    }
}

fn count(n: usize) -> String { if n == 1 { "1 item".into() } else { format!("{n} items") } }
impl Status {
    /// How far it is, 0 to 1: by its bytes when they were counted, else by its items.
    pub fn fraction(&self) -> f64 { (if self.bytes.1 > 0 { self.bytes.0 as f64 / self.bytes.1 as f64 } else if self.items.1 > 0 { self.items.0 as f64 / self.items.1 as f64 } else { 0.0 }).clamp(0.0, 1.0) }
    /// "12 of 340 · 85 MB/s · about 4 min left" - as much of it as is known.
    pub fn pace(&self) -> String {
        let mut parts = vec![]; if self.items.1 > 1 { parts.push(format!("{} of {}", self.items.0.min(self.items.1), self.items.1)); }
        if self.rate > 0 { parts.push(format!("{}/s", crate::format::size_text(self.rate, crate::format::DECIMAL))); }
        if let Some(s) = self.left { parts.push(if s < 60 { "less than a minute left".into() } else if s < 3600 { format!("about {} min left", (s + 30) / 60) } else { format!("about {} h {} min left", s / 3600, (s % 3600) / 60) }); }
        parts.join("  \u{b7}  ")
    }
}

/// How a running operation stands, told as it goes: at most ten times a second, with the pace of the last seconds
/// and the time left at that pace - and every window is woken to show it (a copy used to be drawn only when
/// something else made a window draw: the bar stood still under a pointer that did not move).
struct Meter<'a> { status: &'a Mutex<Option<Status>>, label: String, items: (u64, u64), bytes: (u64, u64), current: String, told: Option<std::time::Instant>, marks: std::collections::VecDeque<(std::time::Instant, u64)>, rate: u64 }
impl<'a> Meter<'a> {
    fn new(status: &'a Mutex<Option<Status>>, label: String) -> Meter<'a> { let mut m = Meter { status, label, items: (0, 0), bytes: (0, 0), current: String::new(), told: None, marks: Default::default(), rate: 0 }; m.tell(0, true); m }
    /// `within`: the bytes done of what is in hand. `now`: said at once, however lately it spoke.
    fn tell(&mut self, within: u64, now: bool) {
        use std::time::Duration;
        let t = std::time::Instant::now(); if !now && self.told.is_some_and(|l| t.duration_since(l) < Duration::from_millis(100)) { return } self.told = Some(t);
        let done = self.bytes.0 + within; let mut left = None;
        if self.bytes.1 > 0 {
            if self.marks.back().is_none_or(|m| t.duration_since(m.0) >= Duration::from_millis(500)) { self.marks.push_back((t, done)); }
            while self.marks.len() > 2 && self.marks.front().is_some_and(|m| t.duration_since(m.0) > Duration::from_secs(10)) { self.marks.pop_front(); }
            if let Some((t0, b0)) = self.marks.front().copied() { let span = t.duration_since(t0).as_secs_f64();
                if span >= 1.0 { self.rate = (done.saturating_sub(b0) as f64 / span) as u64; }
                if span >= 3.0 && self.rate > 0 { left = Some(self.bytes.1.saturating_sub(done) / self.rate); } }
        }
        *self.status.lock().unwrap() = Some(Status { label: self.label.clone(), items: self.items, bytes: (done, self.bytes.1), current: self.current.clone(), rate: self.rate, left, task: None });
        wake();
    }
    /// The next item is in hand.
    fn step(&mut self, name: &str) { self.items.0 += 1; self.current = name.to_string(); self.tell(0, false); }
}

/// The machine is kept awake, and the application out of the system's nap, while something that takes time runs (a
/// copy left for the evening stopped when the machine went to sleep, and crawled with its window covered).
struct Awake { #[cfg(target_os = "macos")] token: Option<objc2::rc::Retained<objc2::runtime::AnyObject>> }
impl Awake {
    fn new() -> Awake {
        #[cfg(target_os = "macos")] { use objc2::{class, msg_send, rc::Retained, runtime::AnyObject};
            // NSActivityUserInitiated (0x00FFFFFF): no sleep of an idle machine, no nap, no sudden end
            let token: Option<Retained<AnyObject>> = unsafe { let info: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo]; msg_send![&*info, beginActivityWithOptions: 0x00FF_FFFFu64, reason: &*objc2_foundation::NSString::from_str("A file operation is running")] };
            Awake { token } }
        // ES_CONTINUOUS | ES_SYSTEM_REQUIRED: it holds for this thread, until it is taken back
        #[cfg(windows)] { unsafe { windows::Win32::System::Power::SetThreadExecutionState(windows::Win32::System::Power::EXECUTION_STATE(0x8000_0000 | 0x1)); } Awake {} }
        #[cfg(not(any(target_os = "macos", windows)))] { Awake {} }
    }
}
impl Drop for Awake { fn drop(&mut self) {
    #[cfg(target_os = "macos")] { use objc2::{class, msg_send, rc::Retained, runtime::AnyObject}; if let Some(t) = self.token.take() { unsafe { let info: Retained<AnyObject> = msg_send![class!(NSProcessInfo), processInfo]; let _: () = msg_send![&*info, endActivity: &*t]; } } }
    #[cfg(windows)] { unsafe { windows::Win32::System::Power::SetThreadExecutionState(windows::Win32::System::Power::EXECUTION_STATE(0x8000_0000)); } }
} }

/// What the system itself leaves in every folder: never a question, never a reason to keep an emptied folder.
fn litter(name: &std::ffi::OsStr) -> bool { name == ".DS_Store" || name == "Thumbs.db" || name == "desktop.ini" }
/// A folder that was emptied goes - also when all that is left in it is the system's own litter.
fn remove_emptied(dir: &Path) -> bool {
    if std::fs::remove_dir(dir).is_ok() { return true }
    let Ok(rd) = std::fs::read_dir(dir) else { return false }; let left: Vec<std::fs::DirEntry> = rd.flatten().collect();
    if left.is_empty() || !left.iter().all(|e| litter(&e.file_name()) && e.file_type().is_ok_and(|t| t.is_file())) { return false }
    for e in &left { let _ = std::fs::remove_file(e.path()); }
    std::fs::remove_dir(dir).is_ok()
}
/// `item` is on the volume of the folder `dir` (a move there is a rename, and nothing has to be counted for it).
/// Windows: by the drive or the share the two paths begin with - should that be wrong, the rename says so.
fn same_volume(item: &Path, dir: &Path) -> bool {
    #[cfg(unix)] { use std::os::unix::fs::MetadataExt; matches!((std::fs::symlink_metadata(item), std::fs::metadata(dir)), (Ok(a), Ok(b)) if a.dev() == b.dev()) }
    #[cfg(windows)] { let root = |p: &Path| std::path::absolute(p).ok().and_then(|p| p.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase())); let (a, b) = (root(item), root(dir)); a.is_some() && a == b }
    #[cfg(not(any(unix, windows)))] { let _ = (item, dir); false }
}
/// The volume is full (or the owner's share of it is).
fn full(e: &std::io::Error) -> bool { #[cfg(unix)] { matches!(e.raw_os_error(), Some(libc::ENOSPC) | Some(libc::EDQUOT)) } #[cfg(windows)] { matches!(e.raw_os_error(), Some(112) | Some(39) | Some(1295)) } #[cfg(not(any(unix, windows)))] { let _ = e; false } }
/// Delete for good, entry by entry: it can be called off between two of them (what is gone is gone).
#[cfg_attr(windows, allow(clippy::permissions_set_readonly_false))]
fn remove_all(p: &Path, cancel: &AtomicBool, tell: &mut dyn FnMut(&Path)) -> std::io::Result<()> {
    if cancel.load(Ordering::Relaxed) { return Err(std::io::ErrorKind::Interrupted.into()) }
    let m = std::fs::symlink_metadata(p)?;
    if m.is_dir() { for e in std::fs::read_dir(p)? { remove_all(&e?.path(), cancel, tell)?; } return std::fs::remove_dir(p) }
    tell(p);
    match std::fs::remove_file(p) {
        // Windows: a link to a folder goes as a folder does; a file marked read-only goes once the mark is lifted
        #[cfg(windows)] Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => { if std::fs::remove_dir(p).is_ok() { return Ok(()) } let mut perm = m.permissions(); perm.set_readonly(false); std::fs::set_permissions(p, perm)?; std::fs::remove_file(p).map_err(|_| e) }
        r => r,
    }
}

/// The most failures a copy keeps by name (it counts the rest); the failures in a row at which it gives up - a share
/// that went away fails every file that is left, one after the other.
const FAILURES_KEPT: usize = 500;
const FAILURES_IN_A_ROW: u32 = 20;

/// A copy or a move while it runs.
///
/// What it holds to (the audit's second group, row 660): ONE file that cannot be copied is told and the rest goes on
/// - what was copied stays (a folder used to be taken away whole again for one file in it); called off, the files
/// that are whole stay and only the one in hand goes; a move to another volume lets each file go as its copy is
/// whole, so that nothing is ever on both volumes or on neither; the questions are asked BEFORE the start.
struct Run<'a> { mv: bool, cancel: &'a AtomicBool, ask: &'a mut dyn FnMut(&Conflict) -> (Choice, bool), all: Option<Choice>, stopped: bool, meter: Meter<'a>,
    /// the answers given before the start, by the item each is for; how much each item asked for is (items, bytes);
    /// whether the one in hand was counted entry by entry (a move within a volume is not: it is one rename)
    decided: std::collections::HashMap<PathBuf, Choice>, sizes: std::collections::HashMap<PathBuf, (u64, u64)>, walked: bool,
    copied: Vec<(PathBuf, Stamp)>, moved: Vec<(PathBuf, PathBuf)>, replaced: Vec<(PathBuf, PathBuf)>, /// folders a move made where it went (an undo takes them away again, emptied)
    dirs: Vec<PathBuf>, changed: Vec<PathBuf>, made: Vec<PathBuf>,
    failed: Vec<Failure>, more_failed: u64, streak: u32, /// why nothing more is tried (the volume is full, too many failed in a row)
    halt: Option<String> }
impl Run<'_> {
    fn note(&mut self, dir: &Path) { if !self.changed.iter().any(|c| c == dir) { self.changed.push(dir.to_path_buf()); } }
    /// Nothing more is begun: called off, stopped at a question, or given up.
    fn off(&self) -> bool { self.stopped || self.halt.is_some() || self.cancel.load(Ordering::Relaxed) }
    fn fails(&self) -> u64 { self.failed.len() as u64 + self.more_failed }
    fn fail(&mut self, src: &Path, dir: &Path, e: &std::io::Error, within: Option<&Path>) {
        if e.kind() == std::io::ErrorKind::Interrupted && self.cancel.load(Ordering::Relaxed) { return }   // (called off: no failure)
        if full(e) { self.halt = Some("the volume is full".into()); }
        self.fail_with(src, dir, plain(e), within);
    }
    fn fail_with(&mut self, src: &Path, dir: &Path, why: String, within: Option<&Path>) {
        if self.failed.len() < FAILURES_KEPT { self.failed.push(Failure { src: src.to_path_buf(), dir: dir.to_path_buf(), why, within: within.map(Path::to_path_buf) }); } else { self.more_failed += 1; }
        self.streak += 1; if self.streak >= FAILURES_IN_A_ROW && self.halt.is_none() { self.halt = Some(format!("{FAILURES_IN_A_ROW} items in a row could not be done")); }
    }
    /// The first name of the kind `name_of(n)` that nothing in `dir` has.
    fn free(dir: &Path, make: impl Fn(usize) -> String, from: usize) -> PathBuf { (from..100_000).map(|n| dir.join(make(n))).find(|p| std::fs::symlink_metadata(p).is_err()).unwrap_or_else(|| dir.join(make(0))) }
    /// An item that is not copied counts as done all the same.
    fn passed(&mut self, src: &Path, top: bool) {
        let (n, b) = if top { self.sizes.get(src).copied().unwrap_or((1, 0)) } else if self.walked { let (mut n, mut b) = (0, 0); measure(src, self.cancel, &mut n, &mut b); (n, b) } else { (0, 0) };
        self.meter.items.0 += n; self.meter.bytes.0 += b;
    }

    /// What is at `target` makes room for the new one, which is WHOLE beside it under `staged` (it was the other way
    /// round before: the old one went first, and a copy that then failed or was called off left neither). To the Trash
    /// where there is one - Undo brings it back; where there is none a file takes a file's place in one step, and
    /// anything else is removed at this moment and no sooner. Should the last step fail, what made room comes back.
    fn put_in_place(&mut self, staged: &Path, target: &Path) -> std::io::Result<()> {
        let over = match trash(target) {
            Ok(Some(at)) => { self.replaced.push((target.to_path_buf(), at)); false }
            Ok(None) => false,
            Err(None) => { let (tm, nm) = (std::fs::symlink_metadata(target)?, std::fs::symlink_metadata(staged)?);
                if tm.is_dir() { std::fs::remove_dir_all(target)?; false } else if nm.is_dir() { std::fs::remove_file(target)?; false } else { true } }
            Err(Some(why)) => return Err(std::io::Error::other(why)),
        };
        let r = if over { std::fs::rename(staged, target) } else { rename_no_replace(staged, target) };
        if r.is_err() { if let Some((orig, at)) = self.replaced.last().filter(|(o, _)| o == target).cloned() { if rename_no_replace(&at, &orig).is_ok() { restored(&at); forget_recycled(&at); self.replaced.pop(); } } }
        r
    }

    /// A name that is taken: what was answered before the start, what was answered for all, or the question now.
    fn decide(&mut self, src: &Path, name: &str, dir: &Path) -> Choice {
        if let Some(c) = self.decided.remove(src) { return c }
        if let Some(c) = self.all { return c }
        let (c, all) = (self.ask)(&Conflict { name: name.to_string(), dest: dir.to_path_buf(), mv: self.mv, room: None });
        if all && c != Choice::Stop { self.all = Some(c); }
        c
    }
    /// BEFORE anything is copied: the names that are taken are asked about - those asked for, and inside two folders
    /// of one name that will merge, as deep as both go. (The question used to come when the item was reached: hours
    /// into a copy left to run, which then stood still until somebody came back.) Answered "for all": no more is looked for.
    fn foresee(&mut self, src: &Path, dir: &Path) {
        if self.off() || self.all.is_some() || src.parent().is_some_and(|p| p == dir) { return }
        let target = dir.join(name_of(src));
        let (Ok(sm), Ok(tm)) = (std::fs::symlink_metadata(src), std::fs::symlink_metadata(&target)) else { return };
        if sm.is_dir() && tm.is_dir() { if let Ok(rd) = std::fs::read_dir(src) { for e in rd.flatten() { if !litter(&e.file_name()) { self.foresee(&e.path(), &target); } } } return }
        let (c, all) = (self.ask)(&Conflict { name: name_of(src), dest: dir.to_path_buf(), mv: self.mv, room: None });
        if c == Choice::Stop { self.stopped = true; } else if all { self.all = Some(c); } else { self.decided.insert(src.to_path_buf(), c); }
    }

    /// `src` to `dst`, a name that is free: a file under its name only when it is whole, a folder entry by entry.
    /// True: all of it came (and, of a move, all of it went). What could not be done is noted, and the rest goes on.
    /// `within`: the folder asked for that this is a part of.
    fn tree(&mut self, src: &Path, dst: &Path, sm: &std::fs::Metadata, within: Option<&Path>) -> bool {
        if self.off() { return false }
        let dir = dst.parent().unwrap_or(dst).to_path_buf();
        if !sm.is_dir() {
            self.meter.current = name_of(src); self.meter.tell(0, false);
            let r = { let cancel = self.cancel; let m = &mut self.meter; let mut bytes = |d: u64| m.tell(d, false); copy_whole(src, dst, sm, &mut Progress { cancel, bytes: &mut bytes }) };
            if let Err(e) = r { self.fail(src, &dir, &e, within); return false }
            self.meter.items.0 += 1; if sm.is_file() { self.meter.bytes.0 += sm.len(); } self.streak = 0;
            if self.mv { match std::fs::remove_file(src) {
                Ok(()) => self.moved.push((src.to_path_buf(), dst.to_path_buf())),
                // (it is a copy then, and Undo knows it as one - it used to be left with no entry at all)
                Err(e) => { if let Some(s) = stamp(dst) { self.copied.push((dst.to_path_buf(), s)); } self.fail_with(src, &dir, format!("it was copied, but the original could not be removed ({})", plain(&e)), within); return false }
            } }
            return true
        }
        if let Err(e) = std::fs::create_dir(dst) { self.fail(src, &dir, &e, within); return false }   // (it fails when the name is taken)
        self.meter.items.0 += 1; if self.mv { self.dirs.push(dst.to_path_buf()); }
        let rd = match std::fs::read_dir(src) { Ok(rd) => rd, Err(e) => { self.fail(src, &dir, &e, within); return false } };
        let part_of = within.unwrap_or(src); let mut whole = true;
        for e in rd {
            if self.off() { whole = false; break }
            let e = match e { Ok(e) => e, Err(err) => { self.fail(src, &dir, &err, within); whole = false; break } };
            let p = e.path();
            match std::fs::symlink_metadata(&p) { Ok(m) => whole &= self.tree(&p, &dst.join(e.file_name()), &m, Some(part_of)), Err(err) => { self.fail(&p, dst, &err, Some(part_of)); whole = false } }
        }
        copy_dir_meta(src, dst);
        if self.mv && whole { whole = remove_emptied(src); }
        whole
    }

    /// One item into `dir`. `top`: it is one of those asked for (not something inside a folder being merged).
    fn item(&mut self, src: &Path, dir: &Path, top: bool, within: Option<&Path>) {
        if self.off() { return }
        let name = name_of(src);
        let sm = match std::fs::symlink_metadata(src) { Ok(m) => m, Err(e) => { self.fail(src, dir, &e, within); return } };
        let mut target = dir.join(&name); let mut replace = false;
        // into the folder it is already in: a move is nothing; a copy is a duplicate, under the system's name for one
        if src.parent().is_some_and(|p| p == dir) { if self.mv { self.passed(src, top); return } target = Self::free(dir, |n| copy_name(&name, sm.is_dir(), n), 1); }
        else if let Ok(tm) = std::fs::symlink_metadata(&target) {
            // two folders of one name: they merge - what is inside goes by the same rules (row 468, point 5)
            if sm.is_dir() && tm.is_dir() {
                if top || self.walked { self.meter.items.0 += 1; }
                let part_of = within.unwrap_or(src);
                match std::fs::read_dir(src) {
                    Ok(rd) => for e in rd.flatten() {
                        if self.off() { break }
                        // (the system's litter is no question: the one that is there stays, and a move drops its own)
                        if litter(&e.file_name()) && std::fs::symlink_metadata(target.join(e.file_name())).is_ok() { if self.walked { self.meter.items.0 += 1; } if self.mv { let _ = std::fs::remove_file(e.path()); } continue }
                        self.item(&e.path(), &target, false, Some(part_of));
                    },
                    Err(e) => self.fail(src, dir, &e, within),
                }
                if self.mv { remove_emptied(src); if let Some(p) = src.parent() { self.note(p); } }   // (it goes only when nothing was left in it)
                self.note(dir); if top { self.made.push(target); }
                return
            }
            match self.decide(src, &name, dir) {
                Choice::Stop => { self.stopped = true; return }
                Choice::Skip => { self.passed(src, top); return }
                Choice::KeepBoth => target = Self::free(dir, |n| keep_both_name(&name, sm.is_dir(), n), 2),
                // what is replaced makes room only when the new one is WHOLE beside it ([`Run::put_in_place`])
                Choice::Replace => replace = true,
            }
        }
        self.meter.current = name.clone(); self.meter.tell(0, false);
        // (replacing: the new one is brought beside the old one under a name of our own first; a leftover of that name is ours)
        let staged = replace.then(|| beside(&target, "ufb-new"));
        let clear = |st: &Path| if let Ok(m) = std::fs::symlink_metadata(st) { let _ = if m.is_dir() { std::fs::remove_dir_all(st) } else { set_lock(st, false); std::fs::remove_file(st) }; };
        if let Some(st) = &staged { clear(st); }
        if self.mv {
            // a move on one volume is a rename
            let direct = match &staged {
                Some(st) => match rename_no_replace(src, st) { Ok(()) => self.put_in_place(st, &target).inspect_err(|_| { let _ = rename_no_replace(st, src); }), e => e },
                None => rename_no_replace(src, &target),
            };
            match direct {
                Ok(()) => { self.moved.push((src.to_path_buf(), target.clone())); self.passed(src, top); self.streak = 0; self.note(dir); if let Some(p) = src.parent() { self.note(p); } if top { self.made.push(target); } return }
                // another volume after all: it is counted now
                Err(e) if other_volume(&e) => if !self.walked { let (mut n, mut b) = (0, 0); measure(src, self.cancel, &mut n, &mut b); self.meter.items.1 += n.saturating_sub(top as u64); self.meter.bytes.1 += b; self.walked = true; },
                Err(e) => { self.fail(src, dir, &e, within); return }
            }
        }
        // a copy (or a move to another volume)
        if let Some(st) = &staged {
            // replacing: ALL of the new one first, as a copy - the original of a move goes only when it stands in the old one's place
            let (f0, more0, before) = (self.failed.len(), self.more_failed, self.fails());
            let mv = std::mem::replace(&mut self.mv, false); let whole = self.tree(src, st, &sm, within); self.mv = mv;
            if !whole {
                let why = (self.fails() > before).then(|| self.failed.get(f0).map(|f| f.why.clone()).unwrap_or_else(|| "not all of it could be copied".into()));
                self.failed.truncate(f0); self.more_failed = more0; clear(st);
                if let Some(why) = why { self.fail_with(src, dir, why, within); }
                return
            }
            if let Err(e) = self.put_in_place(st, &target) { clear(st); self.fail(src, dir, &e, within); return }
            self.note(dir); if top { self.made.push(target.clone()); }
            if self.mv { match if sm.is_dir() { std::fs::remove_dir_all(src) } else { std::fs::remove_file(src) } {
                Ok(()) => { self.moved.push((src.to_path_buf(), target)); if let Some(p) = src.parent() { self.note(p); } }
                Err(e) => { if let Some(s) = stamp(&target) { self.copied.push((target, s)); } self.fail_with(src, dir, format!("it was copied, but the original could not be removed ({})", plain(&e)), within); }
            } } else if let Some(s) = stamp(&target) { self.copied.push((target, s)); }
            return
        }
        let (m0, d0) = (self.moved.len(), self.dirs.len());
        let whole = self.tree(src, &target, &sm, within);
        if std::fs::symlink_metadata(&target).is_err() { return }   // (nothing of it came)
        self.note(dir); if top { self.made.push(target.clone()); }
        if self.mv {
            if let Some(p) = src.parent() { self.note(p); }
            // all of a folder went: ONE entry says so (a folder of a hundred thousand files is not as many entries)
            if whole && sm.is_dir() { self.moved.truncate(m0); self.dirs.truncate(d0); self.moved.push((src.to_path_buf(), target)); }
        } else if let Some(s) = stamp(&target) { self.copied.push((target, s)); }
    }
}

/// Windows: the Recycle Bin would not take this item - its drive is not a fixed disk (a share, a removable drive: no
/// bin), the drive's bin is switched off ("Don't move files to the Recycle Bin"), or the item is larger than the bin
/// is allowed to grow. The shell keeps these per volume under the user's key, by the volume's name.
#[cfg(windows)]
fn win_no_bin(path: &str, item: &Path) -> bool {
    use windows::core::PCWSTR; use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetVolumeNameForVolumeMountPointW}; use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let b = path.as_bytes(); if b.len() < 2 || b[1] != b':' { return false }
    let root: Vec<u16> = format!("{}\\", &path[..2]).encode_utf16().chain(Some(0)).collect();
    if unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } != 3 { return true }   // DRIVE_FIXED
    let mut vol = [0u16; 64]; if unsafe { GetVolumeNameForVolumeMountPointW(PCWSTR(root.as_ptr()), &mut vol) }.is_err() { return false }
    let vol = String::from_utf16_lossy(&vol[..vol.iter().position(|c| *c == 0).unwrap_or(0)]);   // \\?\Volume{...}\
    let Some(guid) = vol.find('{').zip(vol.find('}')).map(|(a, z)| &vol[a..=z]) else { return false };
    let key: Vec<u16> = format!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\BitBucket\\Volume\\{guid}").encode_utf16().chain(Some(0)).collect();
    let read = |name: &str| -> Option<u32> { let n: Vec<u16> = name.encode_utf16().chain(Some(0)).collect(); let (mut v, mut len) = (0u32, 4u32);
        unsafe { RegGetValueW(HKEY_CURRENT_USER, PCWSTR(key.as_ptr()), PCWSTR(n.as_ptr()), RRF_RT_REG_DWORD, None, Some(&mut v as *mut u32 as *mut std::ffi::c_void), Some(&mut len)) }.is_ok().then_some(v) };
    if read("NukeOnDelete") == Some(1) { return true }
    // (its size in megabytes; the item is measured only when there is a limit to hold it against)
    if let Some(mb) = read("MaxCapacity") { let (mut n, mut bytes) = (0, 0); measure(item, &AtomicBool::new(false), &mut n, &mut bytes); if bytes > mb as u64 * 1024 * 1024 { return true } }
    false
}
/// Windows: where the Recycle Bin put what was just deleted from `orig` - so that Undo can bring it back. The bin
/// keeps, for every item, a small `$I...` file that names where it came from, beside the item itself (`$R...`): the
/// newest one written since `since` that names `orig` is ours. None: not found (Undo then leaves it in the bin).
#[cfg(windows)]
fn win_recycled(origs: &[String], since: std::time::SystemTime) -> Vec<Option<PathBuf>> {
    let mut best: Vec<Option<(std::time::SystemTime, PathBuf)>> = vec![None; origs.len()]; let since = since - std::time::Duration::from_secs(3);
    let index: std::collections::HashMap<String, usize> = origs.iter().enumerate().map(|(i, o)| (o.to_lowercase(), i)).collect();
    let mut drives: Vec<&str> = origs.iter().filter_map(|o| o.get(..2)).collect(); drives.sort_unstable(); drives.dedup();
    for drive in drives {
        // (one folder a user; only our own can be read)
        let Ok(users) = std::fs::read_dir(format!("{drive}\\$Recycle.Bin")) else { continue };
        for user in users.flatten() {
            let Ok(rd) = std::fs::read_dir(user.path()) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().into_owned(); if !name.starts_with("$I") { continue }
                let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue }; if t < since { continue }
                let Ok(b) = std::fs::read(e.path()) else { continue }; if b.len() < 28 { continue }
                // version 2 (Windows 10 on): the path's length in characters at 24, the path from 28; version 1: the path from 24
                let from = if b[0..8] == 2u64.to_le_bytes() { 28 } else { 24 };
                let wide: Vec<u16> = b[from.min(b.len())..].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
                let Some(&i) = index.get(&String::from_utf16_lossy(&wide).to_lowercase()) else { continue };
                let item = e.path().with_file_name(format!("$R{}", &name[2..]));
                if std::fs::symlink_metadata(&item).is_ok() && best[i].as_ref().is_none_or(|(bt, _)| t > *bt) { best[i] = Some((t, item)); }
            }
        }
    }
    best.into_iter().map(|b| b.map(|b| b.1)).collect()
}
/// Windows: an item was taken back out of the Recycle Bin: the bin's note of it goes too.
fn forget_recycled(at: &Path) { #[cfg(windows)] { if let Some(name) = at.file_name().map(|n| n.to_string_lossy().into_owned()).filter(|n| n.starts_with("$R")) { let _ = std::fs::remove_file(at.with_file_name(format!("$I{}", &name[2..]))); } } #[cfg(not(windows))] { let _ = at; } }

// ---------------------------------------------------------------- the operations

/// What can be undone and done again: ONE pair of lists for the application, shared by the engine's lanes. Each entry
/// has a number; what can be undone carries the operation that made it (none: something another worker made).
#[derive(Default)]
struct Lists { undo: Vec<(u64, Record, Option<Op>)>, /// what was undone and can be done again, the newest last
    redo: Vec<(u64, Op)>, next: u64 }
/// An engine: the guard, the lists, and what it has in hand (`fresh`: asked for anew, not done again by Redo).
pub struct Engine { pub guard: Guard, lists: Arc<Mutex<Lists>>, running: Option<Op>, fresh: bool }
/// An operation's name as the Edit menu says it after "Redo".
/// The names a stamped folder tries, in order: the stamp, then the stamp with a letter (1.4.2's `find_available_path`).
pub fn stamped_names(base: &str) -> Vec<String> { std::iter::once(base.to_string()).chain(('a'..='z').map(|c| format!("{base}{c}"))).collect() }
/// The name "New UFB Folder" would give `label` in `dir` today (the question shows this very name).
pub fn dated_folder_name(dir: &Path, label: &str) -> Result<String, String> {
    let label = label.trim(); ufb_projtype::check_name("name", label)?;
    let folders: Vec<String> = std::fs::read_dir(dir).map_err(|e| format!("{}: {}", dir.display(), plain(&e)))?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    ufb_projtype::dated_name(&folders, &crate::jobview::today(), label)
}
fn op_name(op: &Op) -> &'static str { match op { Op::NewFolder { .. } | Op::NewStamped { .. } | Op::NewDated { .. } => "New Folder", Op::Rename { .. } | Op::RenameMany { .. } => "Rename", Op::Duplicate { .. } | Op::DuplicateSequence { .. } => "Duplicate", Op::Trash { .. } => "Move to Trash", Op::Delete { .. } => "Delete", Op::Transfer { mv, .. } | Op::Retry { mv, .. } => if *mv { "Move" } else { "Copy" }, Op::NewJob { .. } => "New Job", Op::AddItem { .. } => "Add Item", Op::NewLink { .. } => "New Web Link", Op::NewNote { .. } => "New minNote", Op::Note { .. } | Op::Undo | Op::Redo | Op::UndoOf(_) | Op::RedoOf(_) => "" } }
impl Engine {
    #[cfg(test)]
    pub fn new(guard: Guard) -> Engine { Engine::sharing(guard, Arc::new(Mutex::new(Lists { next: 1, ..Default::default() }))) }
    /// An engine of another lane: its own work, the application's ONE pair of lists.
    fn sharing(guard: Guard, lists: Arc<Mutex<Lists>>) -> Engine { Engine { guard, lists, running: None, fresh: true } }
    /// What Undo would undo, as the Edit menu names it.
    #[cfg(test)]
    pub fn undo_label(&self) -> Option<String> { self.lists.lock().unwrap().undo.last().map(|r| r.1.label()) }
    /// Both lists as the menus need them: each entry's number and name, the newest last.
    #[cfg(test)]
    pub fn undo_list(&self) -> Vec<(u64, String)> { self.lists.lock().unwrap().undo.iter().map(|r| (r.0, r.1.label())).collect() }
    #[cfg(test)]
    pub fn redo_list(&self) -> Vec<(u64, String)> { self.lists.lock().unwrap().redo.iter().map(|r| (r.0, op_name(&r.1).to_string())).collect() }
    /// What Redo would do again.
    #[cfg(test)]
    pub fn redo_label(&self) -> Option<String> { self.lists.lock().unwrap().redo.last().map(|r| op_name(&r.1).to_string()) }
    /// Something was done that can be undone. Done anew (not again by Redo), it empties what could be redone.
    fn done(&mut self, r: Record) { let mut l = self.lists.lock().unwrap(); let id = l.next; l.next += 1; l.undo.push((id, r, self.running.clone())); if l.undo.len() > 200 { l.undo.remove(0); } if self.fresh { l.redo.clear(); } }

    /// An operation that asks nobody (a name that is taken stops it) and tells nobody how it stands.
    #[cfg(test)]
    pub fn run(&mut self, op: Op) -> Report { let (cancel, status) = (AtomicBool::new(false), Mutex::new(None)); let mut ask = |_: &Conflict| (Choice::Stop, false); self.run_with(op, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }) }
    /// Redo (row 527): an operation that was undone is carried out AGAIN, as it was asked for the first time (it asks
    /// again about a name that is taken; it is undone again by Undo). Whatever is done anew empties what could be redone.
    pub fn run_with(&mut self, op: Op, ctl: &mut Ctl) -> Report {
        match op {
            Op::Undo | Op::UndoOf(_) => self.run_op(op, ctl),
            Op::Redo | Op::RedoOf(_) => {
                let again = { let mut l = self.lists.lock().unwrap(); let at = match op { Op::RedoOf(id) => l.redo.iter().position(|r| r.0 == id), _ => l.redo.len().checked_sub(1) }; at.map(|i| l.redo.remove(i).1) };
                let Some(again) = again else { return Report { kind: Some(Kind::Undo), ..Default::default() } }; self.running = Some(again.clone()); self.fresh = false; self.run_op(again, ctl) }
            op => { self.running = if matches!(op, Op::Note { .. }) { None } else { Some(op.clone()) }; self.fresh = true; self.run_op(op, ctl) }
        }
    }
    fn run_op(&mut self, op: Op, ctl: &mut Ctl) -> Report {
        let cancel = ctl.cancel;
        match op {
            Op::Transfer { paths, dest, mv } => { let label = format!("{} {} to \u{201c}{}\u{201d}", if mv { "Moving" } else { "Copying" }, count(paths.len()), name_of(&dest)); self.transfer(paths.into_iter().map(|p| (p, dest.clone(), None)).collect(), mv, label, ctl) }
            Op::Retry { items, mv } => { let label = format!("{} {} again", if mv { "Moving" } else { "Copying" }, count(items.len())); self.transfer(items.into_iter().map(|f| (f.src, f.dir, f.within)).collect(), mv, label, ctl) }
            Op::NewFolder { dir } => {
                let mut rep = Report { kind: Some(Kind::NewFolder), ..Default::default() };
                if let Err(e) = self.guard.check(&dir.join("x")) { rep.error = Some(e); return rep }
                for n in 1..10_000 {
                    let p = dir.join(new_folder_name(n));
                    match std::fs::create_dir(&p) {
                        Ok(()) => { rep.changed.push(dir.clone()); rep.made.push(p.clone()); self.done(Record::NewFolder(p)); return rep }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(e) => { rep.error = Some(format!("The folder could not be made: {}.", plain(&e))); return rep }
                    }
                }
                rep.error = Some("The folder could not be made.".into()); rep
            }
            Op::RenameMany { pairs } => {
                let mut rep = Report { kind: Some(Kind::Rename), ..Default::default() };
                // everything is looked at first: a name that will not do, a place this build may not change, two that would
                // take one name, a name that is taken - and then nothing is renamed
                let mut plan: Vec<(PathBuf, PathBuf, bool)> = vec![]; let mut seen: Vec<String> = vec![];
                for (path, name) in &pairs {
                    let old = name_of(path); if *name == old { continue }
                    if let Some(why) = name_fault(name) { rep.error = Some(why); return rep }
                    let to = path.with_file_name(name);
                    if let Err(e) = self.guard.check(path).and_then(|_| self.guard.check(&to)) { rep.error = Some(e); return rep }
                    let key = to.to_string_lossy().to_lowercase(); if seen.contains(&key) { rep.error = Some(format!("Two of them would be called \u{201c}{name}\u{201d}.")); return rep } seen.push(key);
                    let same = old.to_lowercase() == name.to_lowercase();
                    if std::fs::symlink_metadata(&to).is_ok() && !(same && same_item(path, &to)) { rep.error = Some(taken(name)); return rep }
                    plan.push((path.clone(), to, same));
                }
                let mut done: Vec<(PathBuf, PathBuf)> = vec![];
                for (from, to, same) in plan {
                    if cancel.load(Ordering::Relaxed) { break }
                    match if same { rename_case(&from, &to) } else { rename_no_replace(&from, &to) } {
                        Ok(()) => done.push((from, to)),
                        // one will not: those already renamed are given their names back - all of them, or none
                        Err(e) => { for (a, b) in done.drain(..).rev() { let _ = rename_no_replace(&b, &a); } rep.error = Some(if e.kind() == std::io::ErrorKind::AlreadyExists { taken(&name_of(&to)) } else { format!("\u{201c}{}\u{201d} could not be renamed: {}. Nothing was renamed.", name_of(&from), plain(&e)) }); return rep }
                    }
                }
                for (from, to) in &done { if let Some(dir) = from.parent() { if !rep.changed.iter().any(|c| c == dir) { rep.changed.push(dir.to_path_buf()); } } rep.made.push(to.clone()); rep.moved.push((from.clone(), to.clone())); }
                if !done.is_empty() { self.done(Record::Renames(done)); }
                rep
            }
            Op::Rename { path, name } => {
                let mut rep = Report { kind: Some(Kind::Rename), ..Default::default() };
                let old = name_of(&path); if name == old { return rep }
                if let Some(why) = name_fault(&name) { rep.error = Some(why); return rep }
                let to = path.with_file_name(&name);
                if let Err(e) = self.guard.check(&path).and_then(|_| self.guard.check(&to)) { rep.error = Some(e); return rep }
                // only the case of its letters changes: on a volume that does not tell them apart the name IS its own
                let same = old.to_lowercase() == name.to_lowercase();
                let r = if same { rename_case(&path, &to) } else { rename_no_replace(&path, &to) };
                match r {
                    Ok(()) => { rep.changed.extend(path.parent().map(Path::to_path_buf)); rep.made.push(to.clone()); rep.moved.push((path.clone(), to.clone())); self.done(Record::Rename { from: path, to }); }
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => rep.error = Some(taken(&name)),
                    Err(e) => rep.error = Some(format!("\u{201c}{old}\u{201d} could not be renamed: {}.", plain(&e))),
                }
                rep
            }
            Op::Duplicate { paths } => {
                let mut rep = Report { kind: Some(Kind::Duplicate), ..Default::default() }; let mut made = vec![];
                let mut meter = Meter::new(ctl.status, format!("Duplicating {}", count(paths.len())));
                let sizes: Vec<(u64, u64)> = paths.iter().map(|p| { let (mut n, mut b) = (0, 0); measure(p, cancel, &mut n, &mut b); meter.items.1 += n; meter.bytes.1 += b; (n, b) }).collect();
                for (src, (n, size)) in paths.into_iter().zip(sizes) {
                    if cancel.load(Ordering::Relaxed) { break }
                    let (Some(dir), name) = (src.parent().map(Path::to_path_buf), name_of(&src)) else { continue };
                    if let Err(e) = self.guard.check(&src) { rep.error = Some(e); break }
                    let is_dir = std::fs::symlink_metadata(&src).map(|m| m.is_dir()).unwrap_or(false); meter.current = name.clone();
                    let mut r = Err(std::io::ErrorKind::AlreadyExists.into()); let mut dst = PathBuf::new();
                    // the name is looked for FIRST (a file was copied whole under every name that then turned out to be taken)
                    for k in 1..10_000 { dst = dir.join(copy_name(&name, is_dir, k)); if std::fs::symlink_metadata(&dst).is_ok() { continue }
                        let (mut within, mut last) = (0u64, 0u64); let m = &mut meter;
                        let mut bytes = |d: u64| { if d < last { within += last; } last = d; m.tell(within + d, false) };   // (a folder's files come one after another)
                        r = copy_tree(&src, &dst, &mut Progress { cancel, bytes: &mut bytes }); if !matches!(&r, Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists) { break } }
                    meter.items.0 += n; meter.bytes.0 += size;
                    match r {
                        Ok(()) => { if !rep.changed.contains(&dir) { rep.changed.push(dir); } if let Some(s) = stamp(&dst) { made.push((dst.clone(), s)); } rep.made.push(dst); }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted && cancel.load(Ordering::Relaxed) => break,
                        Err(e) => { rep.error = Some(format!("\u{201c}{name}\u{201d} could not be duplicated: {}.", plain(&e))); break }
                    }
                }
                *ctl.status.lock().unwrap() = None;
                if !made.is_empty() { self.done(Record::Copies(made)); }
                rep
            }
            Op::DuplicateSequence { frames } => {
                let mut rep = Report { kind: Some(Kind::Duplicate), ..Default::default() }; let mut made = vec![];
                let Some(dir) = frames.first().and_then(|f| f.0.parent()).map(Path::to_path_buf) else { return rep };
                if let Some(e) = frames.iter().find_map(|f| self.guard.check(&f.0).err()) { rep.error = Some(e); return rep }
                // ONE copy name for the whole sequence: the first under which no frame's name is taken
                let Some(n) = (1..10_000).find(|n| frames.iter().all(|(_, base, tail)| std::fs::symlink_metadata(dir.join(format!("{}{tail}", copy_name(base, true, *n)))).is_err())) else { rep.error = Some("The sequence could not be duplicated.".into()); return rep };
                let mut meter = Meter::new(ctl.status, format!("Duplicating a sequence of {} frames", frames.len())); meter.items.1 = frames.len() as u64; let mut none = |_: u64| {};
                for (src, base, tail) in &frames {
                    if cancel.load(Ordering::Relaxed) { break }
                    let dst = dir.join(format!("{}{tail}", copy_name(base, true, n))); meter.step(&name_of(src));
                    match copy_tree(src, &dst, &mut Progress { cancel, bytes: &mut none }) { Ok(()) => { if let Some(s) = stamp(&dst) { made.push((dst.clone(), s)); } rep.made.push(dst); }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted && cancel.load(Ordering::Relaxed) => break,
                        Err(e) => { rep.error = Some(format!("\u{201c}{}\u{201d} could not be duplicated: {}.", name_of(src), plain(&e))); break } }
                }
                *ctl.status.lock().unwrap() = None;
                if !made.is_empty() { rep.changed.push(dir); self.done(Record::Copies(made)); }
                rep
            }
            Op::Trash { paths } => {
                let mut rep = Report { kind: Some(Kind::Trash), ..Default::default() }; let mut moved: Vec<(PathBuf, PathBuf)> = vec![];
                let mut meter = Meter::new(ctl.status, format!("Moving {} to the Trash", count(paths.len()))); meter.items.1 = paths.len() as u64;
                #[cfg(windows)] let (since, mut sent) = (std::time::SystemTime::now(), Vec::<(PathBuf, String)>::new());
                for p in paths {
                    // (called off: what went, went - and comes back by Undo. It used not to be looked at here at all.)
                    if cancel.load(Ordering::Relaxed) { rep.stopped = true; break }
                    if let Err(e) = self.guard.check(&p) { rep.error = Some(e); break }
                    meter.step(&name_of(&p));
                    #[cfg(windows)] let r = win_trash(&p).map(|s| -> Option<PathBuf> { sent.push((p.clone(), s)); None });
                    #[cfg(not(windows))] let r = trash(&p);
                    match r {
                        Ok(at) => { if let Some(dir) = p.parent() { if !rep.changed.iter().any(|c| c == dir) { rep.changed.push(dir.to_path_buf()); } } if let Some(at) = at { moved.push((p, at)); } }
                        Err(None) => rep.no_trash.push(p),
                        Err(Some(why)) => { rep.error = Some(format!("\u{201c}{}\u{201d} could not be moved to the Trash: {why}", name_of(&p))); break }
                    }
                }
                // Windows: where the bin put them is looked up ONCE for all of them (it was read through for every item)
                #[cfg(windows)] { let found = win_recycled(&sent.iter().map(|s| s.1.clone()).collect::<Vec<_>>(), since);
                    for ((p, _), at) in sent.into_iter().zip(found) { if let Some(at) = at { #[cfg(test)] tests::TRASHED.with(|t| t.borrow_mut().push(at.clone())); moved.push((p, at)); } } }
                *ctl.status.lock().unwrap() = None;
                if !moved.is_empty() { self.done(Record::Trash(moved)); }
                rep
            }
            Op::Delete { paths } => {
                let mut rep = Report { kind: Some(Kind::Delete), ..Default::default() };
                let mut meter = Meter::new(ctl.status, format!("Deleting {}", count(paths.len()))); meter.items.1 = paths.len() as u64;
                for p in paths {
                    if cancel.load(Ordering::Relaxed) { rep.stopped = true; break }
                    if let Err(e) = self.guard.check(&p) { rep.error = Some(e); break }
                    meter.step(&name_of(&p));
                    let r = remove_all(&p, cancel, &mut |f: &Path| { if meter.told.is_none_or(|t| t.elapsed() >= std::time::Duration::from_millis(100)) { meter.current = name_of(f); meter.tell(0, false); } });
                    // (whatever of it went, its folder shows)
                    if let Some(dir) = p.parent() { if !rep.changed.iter().any(|c| c == dir) { rep.changed.push(dir.to_path_buf()); } }
                    match r { Ok(()) => {}
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted && cancel.load(Ordering::Relaxed) => { rep.stopped = true; break }
                        Err(e) => { rep.error = Some(format!("\u{201c}{}\u{201d} could not be deleted: {}.", name_of(&p), plain(&e))); break } }
                }
                *ctl.status.lock().unwrap() = None;
                rep
            }
            Op::NewJob { parent, number, name } => {
                let mut rep = Report { kind: Some(Kind::NewJob), ..Default::default() };
                if let Err(e) = self.guard.check(&parent.join("x")) { rep.error = Some(e); return rep }
                match crate::jobview::type_for(&parent).ty.new_job(&parent, &number, &name) {
                    Ok(job) => { rep.changed.push(parent); rep.made.push(job.clone()); self.done(Record::Made { path: job, job: true }); }
                    Err(e) => rep.error = Some(e),
                }
                rep
            }
            Op::AddItem { dir, name } => {
                let mut rep = Report { kind: Some(Kind::AddItem), ..Default::default() };
                if let Err(e) = self.guard.check(&dir.join("x")) { rep.error = Some(e); return rep }
                let at = crate::jobview::type_for(&dir);
                match at.ty.add_item(&dir, &name, &at.skeletons, &crate::jobview::today()) {
                    Ok(item) => { rep.changed.push(dir); rep.made.push(item.clone()); self.done(Record::Made { path: item, job: false }); }
                    Err(e) => rep.error = Some(e),
                }
                rep
            }
            Op::NewStamped { dir, base } => {
                let mut rep = Report { kind: Some(Kind::NewStamped), ..Default::default() };
                if let Err(e) = self.guard.check(&dir.join("x")) { rep.error = Some(e); return rep }
                for name in stamped_names(&base) {
                    let p = dir.join(&name);
                    match std::fs::create_dir(&p) {
                        Ok(()) => { rep.changed.push(dir.clone()); rep.made.push(p.clone()); self.done(Record::NewFolder(p)); return rep }
                        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                        Err(e) => { rep.error = Some(format!("The folder could not be made: {}.", plain(&e))); return rep }
                    }
                }
                rep.error = Some(format!("Every name for {base} is taken ({base}, {base}a to {base}z).")); rep
            }
            Op::NewDated { dir, label } => {
                let mut rep = Report { kind: Some(Kind::NewStamped), ..Default::default() };
                if let Err(e) = self.guard.check(&dir.join("x")) { rep.error = Some(e); return rep }
                match dated_folder_name(&dir, &label) {
                    Ok(name) => { let p = dir.join(name); match std::fs::create_dir(&p) { Ok(()) => { rep.changed.push(dir); rep.made.push(p.clone()); self.done(Record::NewFolder(p)); } Err(e) => rep.error = Some(format!("The folder could not be made: {}.", plain(&e))) } }
                    Err(e) => rep.error = Some(e),
                }
                rep
            }
            // (each is undone as what a worker made: to the Trash)
            Op::NewLink { dir, name, url } => {
                let mut rep = Report { kind: Some(Kind::NewLink), ..Default::default() };
                if let Err(e) = self.guard.check(&dir.join("x")) { rep.error = Some(e); return rep }
                match crate::weblink::create(&dir, &name, &url) { Ok(p) => { rep.changed.push(dir); rep.made.push(p.clone()); self.done(Record::Result { path: p, label: "New Web Link" }); } Err(e) => rep.error = Some(e) }
                rep
            }
            Op::NewNote { dir, name } => {
                let mut rep = Report { kind: Some(Kind::NewNote), ..Default::default() };
                if let Err(e) = self.guard.check(&dir.join("x")) { rep.error = Some(e); return rep }
                match crate::mnote::create(&dir, &name, &crate::jobview::today()) { Ok(p) => { rep.changed.push(dir); rep.made.push(p.clone()); self.done(Record::Result { path: p, label: "New minNote" }); } Err(e) => rep.error = Some(e) }
                rep
            }
            Op::Note { made, label } => { self.done(Record::Result { path: made, label }); Report::default() }
            Op::Undo => { let last = self.lists.lock().unwrap().undo.pop(); self.undo_one(last, ctl) }
            Op::UndoOf(id) => { let one = { let mut l = self.lists.lock().unwrap(); l.undo.iter().position(|r| r.0 == id).map(|i| l.undo.remove(i)) }; self.undo_one(one, ctl) }
            Op::Redo | Op::RedoOf(_) => Report::default(),   // (taken in `run_with`)
        }
    }

    /// Copy or move: each item (what, the folder it goes into, the folder asked for that it is a part of).
    fn transfer(&mut self, items: Vec<(PathBuf, PathBuf, Option<PathBuf>)>, mv: bool, label: String, ctl: &mut Ctl) -> Report {
        let mut rep = Report { kind: Some(if mv { Kind::Move } else { Kind::Copy }), ..Default::default() };
        let done = if mv { "moved" } else { "copied" };
        let mut dirs: Vec<&PathBuf> = vec![]; for (_, d, _) in &items { if !dirs.contains(&d) { dirs.push(d); } }
        // the folder they go into must be one this build may change; a moved item's own place too (a copy only reads)
        for d in &dirs { if let Err(e) = self.guard.check(&d.join("x")) { rep.error = Some(e); return rep } }
        if mv { if let Some(e) = items.iter().find_map(|i| self.guard.check(&i.0).err()) { rep.error = Some(e); return rep } }
        for d in &dirs {
            let Ok(real) = std::fs::canonicalize(d) else { rep.error = Some("The folder to put them in is not there.".into()); return rep };
            for (p, pd, _) in &items { if pd == *d && std::fs::canonicalize(p).is_ok_and(|r| real.starts_with(&r)) { rep.error = Some(format!("\u{201c}{}\u{201d} cannot be {done} into itself.", name_of(p))); return rep } }
        }
        let mut run = Run { mv, cancel: ctl.cancel, ask: ctl.ask, all: None, stopped: false, meter: Meter::new(ctl.status, label), decided: Default::default(), sizes: Default::default(), walked: true,
            copied: vec![], moved: vec![], replaced: vec![], dirs: vec![], changed: vec![], made: vec![], failed: vec![], more_failed: 0, streak: 0, halt: None };
        // how much there is - counted ONCE (it was counted before the start and again item by item, which on a share
        // is the slow part twice). A move within one volume is a rename: its items count, nothing in them is looked at.
        let mut walked = vec![]; let mut need = 0u64;
        for (p, d, _) in &items {
            if run.off() { break }
            let near = same_volume(p, d);
            if mv && near { run.sizes.insert(p.clone(), (1, 0)); run.meter.items.1 += 1; walked.push(false); continue }
            let (mut n, mut b) = (0, 0); measure(p, ctl.cancel, &mut n, &mut b); run.sizes.insert(p.clone(), (n, b)); run.meter.items.1 += n; run.meter.bytes.1 += b; walked.push(true);
            // (on macOS a copy within one volume is a clone where the volume can, and takes no room)
            if !(cfg!(target_os = "macos") && near) { need += b; }
            run.meter.tell(0, false);
        }
        // the questions come BEFORE the start: whether there is room, and every name that is taken
        if !run.off() && need > 0 { if let Some(free) = dirs.first().and_then(|d| crate::lister::free_space(d)).filter(|f| *f > 0 && need > *f) {
            let (c, _) = (run.ask)(&Conflict { name: String::new(), dest: dirs[0].clone(), mv, room: Some((need, free)) }); if c != Choice::KeepBoth { run.stopped = true; } } }
        for (p, d, _) in &items { if run.off() { break } run.foresee(p, d); }
        run.meter.tell(0, true);
        for (i, (p, d, within)) in items.iter().enumerate() {
            if run.off() { break }
            run.walked = walked.get(i).copied().unwrap_or(true); run.item(p, d, true, within.as_deref());
            // (a move tried again: the folders it empties behind it go, up to the one that was asked for)
            if let (true, Some(top)) = (mv, within) { let mut up = p.parent(); while let Some(u) = up { if !u.starts_with(top) || !remove_emptied(u) { break } if let Some(pp) = u.parent() { run.note(pp); } up = u.parent(); } }
        }
        *ctl.status.lock().unwrap() = None; rep.stopped = run.stopped;
        rep.changed = run.changed; rep.made = run.made; if mv { rep.moved = run.moved.clone(); }
        rep.error = match (run.failed.len() as u64 + run.more_failed, &run.halt) {
            (0, None) => None,
            (0, Some(h)) => Some(format!("It was stopped: {h}.")),
            (1, _) if !run.failed.is_empty() => Some(format!("\u{201c}{}\u{201d} could not be {done}: {}.", name_of(&run.failed[0].src), run.failed[0].why)),
            (n, None) => Some(format!("{n} items could not be {done}. The rest was.")),
            (n, Some(h)) => Some(format!("{n} items could not be {done}, and it was stopped: {h}.")),
        };
        rep.failed = run.failed; rep.more_failed = run.more_failed;
        if !(run.copied.is_empty() && run.moved.is_empty() && run.replaced.is_empty() && run.dirs.is_empty()) { self.done(Record::Transfer { mv, copied: run.copied, moved: run.moved, replaced: run.replaced, dirs: run.dirs }); }
        rep
    }

    /// One entry is taken back. What takes time of it - copies to the Trash, a move back across volumes - tells how
    /// it stands and can be called off: what was not yet taken back then STAYS an entry of the list, under its number.
    fn undo_one(&mut self, one: Option<(u64, Record, Option<Op>)>, ctl: &mut Ctl) -> Report {
        let mut rep = Report { kind: Some(Kind::Undo), ..Default::default() };
        let Some((id, rec, again)) = one else { return rep };
        let (cancel, status) = (ctl.cancel, ctl.status); let off = || cancel.load(Ordering::Relaxed);
        let note = |rep: &mut Report, dir: Option<&Path>| { if let Some(d) = dir { if !rep.changed.iter().any(|c| c == d) { rep.changed.push(d.to_path_buf()); } } };
        // (an undo never deletes: where there is no Trash the item stays - and that is the reason given, not "changed since")
        let bare_words = |n: usize| if n == 1 { "One item is on a volume that has no Trash and was left where it is: an undo deletes nothing.".to_string() } else { format!("{n} items are on a volume that has no Trash and were left where they are: an undo deletes nothing.") };
        let mut rest: Option<Record> = None;
        match rec {
            // the folder goes to the Trash, whatever came into it since: nothing is deleted by an undo
            Record::NewFolder(p) => match trash(&p) { Ok(_) => note(&mut rep, p.parent()), Err(why) => rep.error = Some(format!("The new folder could not be taken back{}", why.map(|w| format!(": {w}")).unwrap_or_else(|| ": its volume has no Trash.".into()))) },
            // a job or an item made by the project type: as a new folder - to the Trash with whatever came into it since
            Record::Made { path, job } => match trash(&path) {
                Ok(_) => { note(&mut rep, path.parent()); if job { rep.unmade.push(path); } }
                Err(why) => rep.error = Some(format!("\u{201c}{}\u{201d} could not be taken back{}", name_of(&path), why.map(|w| format!(": {w}")).unwrap_or_else(|| ": its volume has no Trash.".into()))),
            },
            Record::Result { path, .. } => match trash(&path) {
                Ok(_) => note(&mut rep, path.parent()),
                Err(why) => rep.error = Some(format!("\u{201c}{}\u{201d} could not be taken back{}", name_of(&path), why.map(|w| format!(": {w}")).unwrap_or_else(|| ": its volume has no Trash.".into()))),
            },
            Record::Renames(pairs) => { let mut left = 0;
                for (from, to) in pairs.into_iter().rev() { match rename_no_replace(&to, &from) { Ok(()) => { note(&mut rep, from.parent()); rep.moved.push((to, from.clone())); rep.made.push(from); } Err(_) => left += 1 } }
                if left > 0 { rep.error = Some(if left == 1 { "One item could not be given its old name back: it is taken again, or the item is gone.".into() } else { format!("{left} items could not be given their old names back: the names are taken again, or the items are gone.") }); } }
            Record::Rename { from, to } => match rename_no_replace(&to, &from) {
                Ok(()) => { note(&mut rep, from.parent()); rep.moved.push((to.clone(), from.clone())); rep.made.push(from); }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => rep.error = Some(format!("The rename could not be undone: \u{201c}{}\u{201d} is taken again.", name_of(&from))),
                Err(e) => rep.error = Some(format!("The rename could not be undone: {}.", plain(&e))),
            },
            Record::Copies(mut made) => { let (mut left, mut bare) = (0, 0);
                let mut meter = Meter::new(status, format!("Taking back the duplicate of {}", count(made.len()))); meter.items.1 = made.len() as u64;
                while let Some((p, was)) = made.pop() {
                    if off() { made.push((p, was)); break }
                    meter.step(&name_of(&p));
                    // changed since it was made (or gone): left alone
                    if stamp(&p) != Some(was) { if std::fs::symlink_metadata(&p).is_ok() { left += 1; } continue }
                    match trash(&p) { Ok(_) => note(&mut rep, p.parent()), Err(None) => bare += 1, Err(Some(_)) => left += 1 }
                }
                if !made.is_empty() { rest = Some(Record::Copies(made)); }
                if left > 0 { rep.error = Some(if left == 1 { "One copy was changed since it was made and was left where it is.".into() } else { format!("{left} copies were changed since they were made and were left where they are.") }); } else if bare > 0 { rep.error = Some(bare_words(bare)); } }
            Record::Transfer { mv, mut copied, mut moved, mut replaced, mut dirs } => { let (mut left, mut bare) = (0, 0);
                let mut meter = Meter::new(status, format!("Taking back the {} of {}", if mv { "move" } else { "copy" }, count(copied.len() + moved.len()))); meter.items.1 = (copied.len() + moved.len() + replaced.len()) as u64;
                // the copies to the Trash (one changed since stays); what was moved, back; then what they replaced, back from the Trash
                while let Some((p, was)) = copied.pop() {
                    if off() { copied.push((p, was)); break }
                    meter.step(&name_of(&p));
                    if stamp(&p) != Some(was) { if std::fs::symlink_metadata(&p).is_ok() { left += 1; } continue }
                    match trash(&p) { Ok(_) => note(&mut rep, p.parent()), Err(None) => bare += 1, Err(Some(_)) => left += 1 }
                }
                while let Some((from, to)) = moved.pop() {
                    if off() { moved.push((from, to)); break }
                    meter.step(&name_of(&to)); if let Some(dir) = from.parent() { let _ = std::fs::create_dir_all(dir); }
                    let r = { let m = &mut meter; let mut bytes = |d: u64| m.tell(d, false); move_one(&to, &from, &mut Progress { cancel, bytes: &mut bytes }) };
                    match r {
                        Ok(()) => { note(&mut rep, from.parent()); note(&mut rep, to.parent()); rep.moved.push((to.clone(), from.clone())); rep.made.push(from); }
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted && off() => { moved.push((from, to)); break }
                        Err(_) => left += 1,
                    }
                }
                // (the folders the move made where it went: they go when they are empty again)
                if !off() { for d in dirs.drain(..).rev() { if remove_emptied(&d) { note(&mut rep, d.parent()); } } }
                while let Some((orig, at)) = replaced.pop() {
                    if off() { replaced.push((orig, at)); break }
                    meter.step(&name_of(&orig));
                    match rename_no_replace(&at, &orig) { Ok(()) => { { restored(&at); forget_recycled(&at) }; note(&mut rep, orig.parent()) } Err(_) => left += 1 }
                }
                if !(copied.is_empty() && moved.is_empty() && replaced.is_empty() && dirs.is_empty()) { rest = Some(Record::Transfer { mv, copied, moved, replaced, dirs }); }
                if left > 0 { rep.error = Some(if left == 1 { "One item was changed since, or is in the way, and was left where it is.".into() } else { format!("{left} items were changed since, or are in the way, and were left where they are.") }); } else if bare > 0 { rep.error = Some(bare_words(bare)); } }
            Record::Trash(mut moved) => { let mut left = 0;
                let mut meter = Meter::new(status, format!("Putting back {}", count(moved.len()))); meter.items.1 = moved.len() as u64;
                while let Some((orig, at)) = moved.pop() {
                    if off() { moved.push((orig, at)); break }
                    meter.step(&name_of(&orig));
                    match rename_no_replace(&at, &orig) { Ok(()) => { { restored(&at); forget_recycled(&at) }; note(&mut rep, orig.parent()); rep.made.push(orig); } Err(_) => left += 1 }
                }
                if !moved.is_empty() { rest = Some(Record::Trash(moved)); }
                if left > 0 { rep.error = Some(if left == 1 { "One item could not be put back: its name is taken, or it is no longer in the Trash.".into() } else { format!("{left} items could not be put back: their names are taken, or they are no longer in the Trash.") }); } }
        }
        *status.lock().unwrap() = None;
        let mut l = self.lists.lock().unwrap();
        if let Some(r) = rest { let at = l.undo.iter().position(|e| e.0 > id).unwrap_or(l.undo.len()); l.undo.insert(at, (id, r, again)); rep.stopped = true; return rep }
        // (what was taken back whole can be done again)
        if let (Some(op), None) = (again, &rep.error) { let id = l.next; l.next += 1; l.redo.push((id, op)); if l.redo.len() > 200 { l.redo.remove(0); } }
        rep
    }
}

/// An item came back out of the Trash. (Under test: it is no longer one of those the test sweeps out of the Trash when
/// it ends - the place it had there may by then be ANOTHER test's item of the same name; that was the suite's
/// intermittent failure, rows 474 and 527.)
fn restored(at: &Path) { #[cfg(test)] tests::TRASHED.with(|t| t.borrow_mut().retain(|p| p != at)); let _ = at; }

// ---------------------------------------------------------------- the application's one engine

/// A question the engine waits on: asked of the window that started the operation.
#[derive(Debug)]
pub struct Question { pub id: u64, pub origin: u64, pub conflict: Conflict }
/// What a lane is sent: the window that asked, the operation, its task of the list (its number, the flag that calls it off).
type Job = (u64, Op, Option<(u64, Arc<AtomicBool>)>);
/// ONE operation after another - in each of three lanes (the audit's second group, row 660). It was one lane for
/// everything: a new folder, a rename, an item sent to the Trash waited until a copy of hours was through.
/// 0: copies, moves, duplicates (a second long copy still waits for the first: two at once on one share are slower
/// than one after the other). 1: the Trash and Delete. 2: what is over at once.
/// An Undo or a Redo runs in the lane of what it takes back or does again.
struct Lane { tx: Sender<Job>, /// the operation that runs now: the flag that calls it off, its task
    current: Arc<Mutex<(Arc<AtomicBool>, Option<u64>)>>, /// how it stands; what waits behind it (what the status bar says of each)
    status: Arc<Mutex<Option<Status>>>, waiting: Arc<Mutex<Vec<String>>> }
struct Shared { lanes: Vec<Lane>, lists: Arc<Mutex<Lists>>, /// entries an Undo or a Redo that waits its turn has already taken
    claimed: Arc<Mutex<Vec<u64>>>, guard: Guard, ports: Arc<Mutex<Vec<(u64, crate::lister::Port)>>>,
    /// the answers to the engine's questions; the question that is open (its number, the window asked)
    answers: Sender<(u64, Choice, bool)>, open: Arc<Mutex<Option<(u64, u64)>>> }
static SHARED: OnceLock<Shared> = OnceLock::new();
fn lane_of(op: &Op) -> usize { match op { Op::Transfer { .. } | Op::Retry { .. } | Op::Duplicate { .. } | Op::DuplicateSequence { .. } => 0, Op::Trash { .. } | Op::Delete { .. } => 1, _ => 2 } }
fn lane_of_record(r: &Record) -> usize { match r { Record::Transfer { .. } | Record::Copies(_) => 0, Record::Trash(_) => 1, _ => 2 } }

fn label_of(op: &Op) -> String {
    // (one item is said by its name: the tasks' panel shows several of these under one another)
    let what = |paths: &[PathBuf]| if paths.len() == 1 { format!("\u{201c}{}\u{201d}", name_of(&paths[0])) } else { format!("{} items", paths.len()) };
    match op { Op::NewFolder { .. } | Op::NewStamped { .. } | Op::NewDated { .. } => "New folder".into(), Op::Rename { .. } => "Rename".into(), Op::RenameMany { pairs } => format!("Rename {} items", pairs.len()), Op::Duplicate { paths } => format!("Duplicate {}", what(paths)), Op::DuplicateSequence { frames } => format!("Duplicate a sequence of {} frames", frames.len()), Op::Trash { paths } => format!("Move {} to the Trash", what(paths)), Op::Delete { paths } => format!("Delete {}", what(paths)),
        Op::Transfer { paths, dest, mv } => format!("{} {} to \u{201c}{}\u{201d}", if *mv { "Move" } else { "Copy" }, what(paths), name_of(dest)),
        Op::Retry { items, mv } => format!("{} {} again", if *mv { "Move" } else { "Copy" }, if items.len() == 1 { format!("\u{201c}{}\u{201d}", name_of(&items[0].src)) } else { format!("{} items", items.len()) }),
        Op::Note { .. } => "Note".into(), Op::NewJob { .. } => "New job".into(), Op::AddItem { name, .. } => format!("Add \u{201c}{name}\u{201d}"), Op::NewLink { .. } => "New web link".into(), Op::NewNote { .. } => "New minNote".into(), Op::Undo | Op::UndoOf(_) => "Undo".into(), Op::Redo | Op::RedoOf(_) => "Redo".into() }
}

/// Start the engine's threads. `roots`: the folders this build may change things in.
pub fn init(roots: &[PathBuf]) {
    let (answers, answered) = channel::<(u64, Choice, bool)>(); let answered = Arc::new(Mutex::new(answered));
    let lists = Arc::new(Mutex::new(Lists { next: 1, ..Default::default() })); let claimed: Arc<Mutex<Vec<u64>>> = Arc::new(Mutex::new(vec![]));
    let ports: Arc<Mutex<Vec<(u64, crate::lister::Port)>>> = Arc::new(Mutex::new(vec![])); let guard = if crate::identity::belt() { Guard::new(roots) } else { Guard::none() };
    let open: Arc<Mutex<Option<(u64, u64)>>> = Arc::new(Mutex::new(None)); let asked = Arc::new(std::sync::atomic::AtomicU64::new(1));
    let mut lanes = vec![];
    for name in ["ufb-ops", "ufb-ops-remove", "ufb-ops-quick"] {
        let (tx, rx) = channel::<Job>();
        let lane = Lane { tx, current: Arc::new(Mutex::new((Arc::new(AtomicBool::new(false)), None))), status: Arc::new(Mutex::new(None)), waiting: Arc::new(Mutex::new(Vec::<String>::new())) };
        let (cur, st, wa) = (lane.current.clone(), lane.status.clone(), lane.waiting.clone());
        let (g, l, cl, p, op, answered, asked) = (guard.clone(), lists.clone(), claimed.clone(), ports.clone(), open.clone(), answered.clone(), asked.clone());
        let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
            let mut engine = Engine::sharing(g, l);
            while let Ok((origin, job, task)) = rx.recv() {
                { let mut w = wa.lock().unwrap(); if !w.is_empty() { w.remove(0); } }
                // (a task called off while it waited never starts; one that runs is called off by its own flag)
                let ca = match &task { Some((_, flag)) => flag.clone(), None => Arc::new(AtomicBool::new(false)) };
                let took = match &job { Op::UndoOf(id) | Op::RedoOf(id) => Some(*id), _ => None };
                if ca.load(Ordering::Relaxed) { if let Some(id) = took { cl.lock().unwrap().retain(|c| *c != id); } continue }
                *cur.lock().unwrap() = (ca.clone(), task.as_ref().map(|t| t.0)); if let Some((id, _)) = &task { crate::tasks::start(*id); }
                // what takes time keeps the machine awake while it runs
                let awake = task.is_some().then(Awake::new);
                // a question goes to the window that asked for the operation, and the engine waits: for its answer, for the
                // operation being called off, or for that window to be gone
                let nobody = std::cell::Cell::new(false);
                let mut ask = |c: &Conflict| -> (Choice, bool) {
                    let id = asked.fetch_add(1, Ordering::Relaxed); *op.lock().unwrap() = Some((id, origin));
                    let q = Arc::new(Question { id, origin, conflict: c.clone() }); let mut sent = false;
                    for (w, port) in p.lock().unwrap().iter() { if *w == origin { port.send(crate::lister::Msg::Ask(q.clone())); sent = true; } }
                    let mut got = (Choice::Stop, false); if !sent { nobody.set(true); }
                    let answered = answered.lock().unwrap();
                    while sent { match answered.recv_timeout(std::time::Duration::from_millis(100)) { Ok((a, choice, all)) if a == id => { got = (choice, all); break } Ok(_) => {} Err(_) => if ca.load(Ordering::Relaxed) { break } } }
                    *op.lock().unwrap() = None; got
                };
                let mut rep = engine.run_with(job, &mut Ctl { cancel: &ca, status: &st, ask: &mut ask }); rep.origin = origin; *st.lock().unwrap() = None; drop(awake);
                if let Some(id) = took { cl.lock().unwrap().retain(|c| *c != id); }
                // what ended at a question is not "done": stopped by the answer - or, with the window that asked for it closed,
                // by there being nobody to ask, and then it says so (it used to end as "Done" with most of it not copied)
                if rep.stopped && rep.error.is_none() { if nobody.get() { rep.error = Some("It stopped at a question: the window it was started from is closed, and there was nobody to ask. What was done stays done.".into()); } else { ca.store(true, Ordering::Relaxed); } }
                if let Some((id, _)) = &task { crate::tasks::finish(*id, match &rep.error { Some(e) => Err(e.clone()), None => Ok(None) }); }
                *cur.lock().unwrap() = (Arc::new(AtomicBool::new(false)), None);
                // every window hears of it (a folder may be shown in several)
                let rep = Arc::new(rep); for (_, port) in p.lock().unwrap().iter() { port.send(crate::lister::Msg::Op(rep.clone())); }
            }
        });
        lanes.push(lane);
    }
    let _ = SHARED.set(Shared { lanes, lists, claimed, guard, ports, answers, open });
}
/// A window's port: it hears of every operation from now on, and is asked the questions of its own.
pub fn subscribe(window: u64, port: crate::lister::Port) { if let Some(s) = SHARED.get() { s.ports.lock().unwrap().push((window, port)); } }
/// A window is gone: a question that waits on it is answered "stop".
pub fn unsubscribe(window: u64) { if let Some(s) = SHARED.get() { s.ports.lock().unwrap().retain(|(w, _)| *w != window); if let Some((id, w)) = *s.open.lock().unwrap() { if w == window { let _ = s.answers.send((id, Choice::Stop, false)); } } } }
/// What takes time is a task of the list (row 508): a copy, a move, a duplicate, a delete - and the Undo or Redo of
/// one. The rest is over at once.
pub fn submit(origin: u64, op: Op) { if let Some(s) = SHARED.get() {
    // Undo and Redo name their entry NOW - the newest that no earlier press has taken - and keep it while they wait
    let (op, lane, label) = match op {
        Op::Undo | Op::Redo => { let undo = op == Op::Undo; let mut taken = s.claimed.lock().unwrap(); let l = s.lists.lock().unwrap();
            let found = if undo { l.undo.iter().rev().find(|e| !taken.contains(&e.0)).map(|e| (e.0, e.1.label(), lane_of_record(&e.1))) } else { l.redo.iter().rev().find(|e| !taken.contains(&e.0)).map(|e| (e.0, op_name(&e.1).to_string(), lane_of(&e.1))) };
            let Some((id, name, lane)) = found else { return }; taken.push(id);
            (if undo { Op::UndoOf(id) } else { Op::RedoOf(id) }, lane, format!("{} {name}", if undo { "Undo" } else { "Redo" })) }
        op => { let (lane, label) = (lane_of(&op), label_of(&op)); (op, lane, label) }
    };
    let task = (lane < 2).then(|| crate::tasks::add(&label));
    let lane = &s.lanes[lane]; lane.waiting.lock().unwrap().push(label); let _ = lane.tx.send((origin, op, task)); } }
/// What a worker outside the engine did is told to every window, as the engine's own reports are.
pub fn announce(rep: Report) { if let Some(s) = SHARED.get() { let rep = Arc::new(rep); for (_, port) in s.ports.lock().unwrap().iter() { port.send(crate::lister::Msg::Op(rep.clone())); } } }
/// The windows look again (a task has moved on).
pub fn wake() { if let Some(s) = SHARED.get() { for (_, port) in s.ports.lock().unwrap().iter() { port.send(crate::lister::Msg::Icon); } } }
pub fn answer(question: u64, choice: Choice, all: bool) { if let Some(s) = SHARED.get() { let _ = s.answers.send((question, choice, all)); } }
/// What Undo and Redo would take now: the newest entry that no press that still waits has taken.
pub fn undo_label() -> Option<String> { let s = SHARED.get()?; let taken = s.claimed.lock().unwrap(); let l = s.lists.lock().unwrap(); l.undo.iter().rev().find(|e| !taken.contains(&e.0)).map(|e| e.1.label()) }
pub fn redo_label() -> Option<String> { let s = SHARED.get()?; let taken = s.claimed.lock().unwrap(); let l = s.lists.lock().unwrap(); l.redo.iter().rev().find(|e| !taken.contains(&e.0)).map(|e| op_name(&e.1).to_string()) }
/// What runs now, each with its task: the copies' lane first.
pub fn statuses() -> Vec<Status> { SHARED.get().map(|s| s.lanes.iter().filter_map(|l| { let mut st = l.status.lock().unwrap().clone()?; st.task = l.current.lock().unwrap().1; Some(st) }).collect()).unwrap_or_default() }
/// The operation the status bar shows, and what waits behind any of them.
pub fn status() -> Option<Status> { statuses().into_iter().next() }
pub fn waiting() -> Vec<String> { SHARED.get().map(|s| s.lanes.iter().flat_map(|l| l.waiting.lock().unwrap().clone()).collect()).unwrap_or_default() }
/// Call the operation the status bar shows off: what it has done stays done (and can be undone).
pub fn cancel() { if let Some(s) = SHARED.get() { if let Some(l) = s.lanes.iter().find(|l| l.status.lock().unwrap().is_some()) { l.current.lock().unwrap().0.store(true, Ordering::Relaxed); } } }
/// The application quits: everything that runs or waits is called off, and the quit WAITS for it (a moment, at most
/// five seconds) - a copy in hand takes its unfinished file away again instead of leaving it behind under a hidden name.
pub fn shutdown() {
    for t in crate::tasks::list() { if !t.state.over() { crate::tasks::cancel(t.id); } }
    if let Some(s) = SHARED.get() { for l in &s.lanes { l.current.lock().unwrap().0.store(true, Ordering::Relaxed); } }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while crate::tasks::busy() && std::time::Instant::now() < until { std::thread::sleep(std::time::Duration::from_millis(20)); }
}
/// Whether this build may change things in `dir` (the menus say so before anything is tried).
pub fn allowed_in(dir: &Path) -> bool { SHARED.get().is_some_and(|s| s.guard.allows(&dir.join("x"))) }

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lister::tests::Temp;
    fn engine(t: &Temp) -> Engine { Engine::new(Guard::new(&[t.0.clone()])) }
    fn names(dir: &Path) -> Vec<String> { let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect(); v.sort(); v }
    fn ok(r: Report) -> Report { assert_eq!(r.error, None); r }
    // what a test moved to the Trash is taken out of it again when the test ends: the owner's Trash is not a test's place
    thread_local! { pub static TRASHED: std::cell::RefCell<Vec<PathBuf>> = const { std::cell::RefCell::new(Vec::new()) }; }
    struct Sweep; impl Drop for Sweep { fn drop(&mut self) { TRASHED.with(|t| for p in t.borrow_mut().drain(..) { let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) }; forget_recycled(&p); }); } }

    // ---- the audit's second group (row 660)

    /// A file nobody can read, while `f` runs: Unix by its permissions, Windows by holding it open for ourselves alone.
    fn unreadable(p: &Path, f: impl FnOnce()) {
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o000)).unwrap(); f(); std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap(); }
        #[cfg(windows)] { use std::os::windows::fs::OpenOptionsExt; let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(p).unwrap(); f(); drop(held); }
    }
    /// One file that cannot be copied is told by name, and the rest goes on and stays; it can be tried again.
    #[test]
    fn one_file_that_fails_does_not_take_the_rest_back() {
        let t = Temp::new("ops-keep-going"); let _s = Sweep; for i in 0..5 { t.file(&format!("src/shots/f{i}.exr"), 100); } t.file("src/shots/deep/g.exr", 7); t.dir("dst");
        let (src, dst) = (t.0.join("src/shots"), t.0.join("dst")); let mut e = engine(&t); let mut first = None;
        unreadable(&src.join("f2.exr"), || first = Some(transfer(&mut e, vec![src.clone()], &dst, false, (Choice::Stop, false)).0));
        let r = first.unwrap(); assert!(r.error.as_ref().is_some_and(|w| w.contains("f2.exr") && w.contains("could not be copied")), "{:?}", r.error);
        assert_eq!(r.failed.len(), 1); assert_eq!((r.failed[0].src.clone(), r.failed[0].dir.clone(), r.failed[0].within.clone()), (src.join("f2.exr"), dst.join("shots"), Some(src.clone())));
        assert_eq!(names(&dst.join("shots")), ["deep", "f0.exr", "f1.exr", "f3.exr", "f4.exr"], "the rest came, and nothing of ours is left beside it"); assert_eq!(len(&dst.join("shots/deep/g.exr")), 7);
        assert_eq!(r.made, [dst.join("shots")]); assert_eq!(e.undo_label().as_deref(), Some("Copy of 1 Item"));
        // tried again: the one file comes
        let again = ok(e.run(Op::Retry { items: r.failed.clone(), mv: false })); assert_eq!(len(&dst.join("shots/f2.exr")), 100); assert_eq!(again.made, [dst.join("shots/f2.exr")]);
        // a folder keeps its own time (on Windows it never did)
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400 * 3); t.dir("src/aged"); t.file("src/aged/a.exr", 1); std::fs::File::open(t.0.join("src/aged/a.exr")).unwrap();
        #[cfg(unix)] { std::fs::File::open(t.0.join("src/aged")).unwrap().set_modified(old).unwrap(); }
        #[cfg(windows)] { use std::os::windows::fs::OpenOptionsExt; std::fs::OpenOptions::new().access_mode(0x0100).custom_flags(0x0200_0000).open(t.0.join("src/aged")).unwrap().set_modified(old).unwrap(); }
        let was = std::fs::metadata(t.0.join("src/aged")).unwrap().modified().unwrap();
        ok(transfer(&mut e, vec![t.0.join("src/aged")], &dst, false, (Choice::Stop, false)).0); assert_eq!(std::fs::metadata(dst.join("aged")).unwrap().modified().unwrap(), was);
    }
    /// Called off: the files that are whole stay, the one in hand leaves nothing, and Undo knows what came.
    #[test]
    fn a_copy_called_off_keeps_what_is_whole() {
        let t = Temp::new("ops-stop-keeps"); let _s = Sweep; for i in 0..3000 { t.file(&format!("src/f{i:04}.exr"), 10); } t.dir("dst"); let mut e = engine(&t);
        let (cancel, status) = (std::sync::Arc::new(AtomicBool::new(false)), Mutex::new(None)); let mut ask = |_: &Conflict| (Choice::Stop, false);
        let (flag, there) = (cancel.clone(), t.0.join("dst/src"));
        let watch = std::thread::spawn(move || { for _ in 0..200_000 { if std::fs::read_dir(&there).is_ok_and(|mut d| d.next().is_some()) { break } std::thread::sleep(std::time::Duration::from_micros(200)); } flag.store(true, Ordering::Relaxed); });
        let r = e.run_with(Op::Transfer { paths: vec![t.0.join("src")], dest: t.0.join("dst"), mv: false }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }); watch.join().unwrap();
        assert_eq!(r.error, None, "calling off is not a failure"); let came = names(&t.0.join("dst/src"));
        assert!(!came.is_empty() && came.len() < 3000, "{} came", came.len()); assert!(came.iter().all(|n| n.starts_with('f') && len(&t.0.join("dst/src").join(n)) == 10), "only whole files, under their own names");
        assert_eq!(names(&t.0.join("src")).len(), 3000); assert_eq!(e.undo_label().as_deref(), Some("Copy of 1 Item"));
        // an undo that is called off keeps its entry; carried through, what came goes to the Trash
        cancel.store(true, Ordering::Relaxed); let r = e.run_with(Op::Undo, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }); assert!(r.stopped && t.0.join("dst/src").exists()); assert_eq!(e.undo_label().as_deref(), Some("Copy of 1 Item")); assert!(e.redo_label().is_none());
        cancel.store(false, Ordering::Relaxed); ok(e.run(Op::Undo)); assert!(!t.0.join("dst/src").exists()); assert!(e.undo_label().is_none());
        // Delete and the Trash are called off too: nothing goes
        cancel.store(true, Ordering::Relaxed);
        for op in [Op::Delete { paths: vec![t.0.join("src")] }, Op::Trash { paths: vec![t.0.join("src")] }] { let r = e.run_with(op, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }); assert!(r.stopped); assert_eq!(names(&t.0.join("src")).len(), 3000); }
    }
    /// The questions come before anything is copied: stopped at one, nothing was done - not even what came before it in the list.
    #[test]
    fn the_questions_come_before_the_start() {
        let t = Temp::new("ops-foresee"); let _s = Sweep; t.file("src/a.exr", 10); t.file("src/b.exr", 20); t.file("src/shots/010/comp.nk", 30); t.file("src/shots/.DS_Store", 4); t.file("dst/shots/010/comp.nk", 2); t.file("dst/shots/.DS_Store", 9);
        let (src, dst) = (t.0.join("src"), t.0.join("dst")); let mut e = engine(&t);
        let (r, asked) = transfer(&mut e, vec![src.join("a.exr"), src.join("b.exr"), src.join("shots")], &dst, false, (Choice::Stop, false));
        assert!(r.stopped && r.error.is_none()); assert_eq!(asked, 1); assert_eq!(names(&dst), ["shots"], "a.exr and b.exr stood before the question in the list, and did not come"); assert!(e.undo_label().is_none());
        // what the system leaves in every folder is no question; a move drops its own and the emptied folder goes
        let (r, asked) = transfer(&mut e, vec![src.join("shots")], &dst, true, (Choice::Replace, false)); assert_eq!((r.error, asked), (None, 1));
        assert_eq!(len(&dst.join("shots/010/comp.nk")), 30); assert_eq!(len(&dst.join("shots/.DS_Store")), 9); assert!(!src.join("shots").exists(), "the folder that was emptied went, its litter with it");
    }
    /// The lanes are engines of their own on ONE pair of lists: what one did, another takes back.
    #[test]
    fn the_lanes_share_what_can_be_undone() {
        let t = Temp::new("ops-lanes"); t.file("a.exr", 3); let mut copies = engine(&t); let mut quick = Engine::sharing(copies.guard.clone(), copies.lists.clone());
        ok(quick.run(Op::Rename { path: t.0.join("a.exr"), name: "b.exr".into() })); t.dir("dst"); ok(copies.run(Op::Transfer { paths: vec![t.0.join("b.exr")], dest: t.0.join("dst"), mv: true }));
        assert_eq!(quick.undo_list().iter().map(|l| l.1.as_str()).collect::<Vec<_>>(), ["Rename", "Move of 1 Item"]);
        ok(quick.run(Op::Undo)); assert!(t.0.join("b.exr").exists()); ok(copies.run(Op::Undo)); assert!(t.0.join("a.exr").exists()); assert_eq!(copies.redo_list().len(), 2);
        ok(quick.run(Op::NewFolder { dir: t.0.clone() })); assert!(copies.redo_label().is_none(), "something new empties Redo, whichever lane did it");
    }
    /// A file locked in the Finder is copied, and its copy is locked as it was (the lock went to the unfinished copy,
    /// which could then neither take its name nor be removed).
    #[cfg(target_os = "macos")]
    #[test]
    fn a_locked_file_is_copied_with_its_lock() {
        let t = Temp::new("ops-locked"); t.file("src/plate.exr", 50); t.dir("dst"); let mut e = engine(&t); let (a, b) = (t.0.join("src/plate.exr"), t.0.join("dst/plate.exr"));
        set_lock(&a, true); let r = e.run(Op::Transfer { paths: vec![a.clone()], dest: t.0.join("dst"), mv: false });
        let locked = std::fs::metadata(&b).is_ok_and(|m| is_locked(&m)); let there = names(&t.0.join("dst")); set_lock(&a, false); set_lock(&b, false); set_lock(&partial(&b), false);
        assert_eq!(r.error, None); assert_eq!(there, ["plate.exr"]); assert!(locked, "the copy is locked like its original");
    }
    /// A move to ANOTHER volume (`UFB_TEST_OTHER_VOLUME`: a folder on one): each file goes as its copy is whole; a file
    /// that cannot be read stays where it is, alone; tried again, it follows and the emptied folder goes; Undo brings all back.
    #[test]
    fn a_move_to_another_volume_lets_go_file_by_file() {
        let Some(vol) = std::env::var_os("UFB_TEST_OTHER_VOLUME") else { return };
        let t = Temp::new("ops-across"); let _s = Sweep; for i in 0..4 { t.file(&format!("shots/f{i}.exr"), 100); } t.file("shots/deep/g.exr", 7); t.file("whole/a.exr", 5);
        let dst = PathBuf::from(vol).join("ufb-across-test"); let _ = std::fs::remove_dir_all(&dst); std::fs::create_dir_all(&dst).unwrap(); let mut e = Engine::new(Guard::none());
        // all of a folder: one entry, and back by Undo
        let r = ok(transfer(&mut e, vec![t.0.join("whole")], &dst, true, (Choice::Stop, false)).0); assert_eq!(r.moved, [(t.0.join("whole"), dst.join("whole"))]); assert!(!t.0.join("whole").exists() && len(&dst.join("whole/a.exr")) == 5);
        ok(e.run(Op::Undo)); assert!(len(&t.0.join("whole/a.exr")) == 5 && !dst.join("whole").exists());
        let mut first = None; unreadable(&t.0.join("shots/f1.exr"), || first = Some(transfer(&mut e, vec![t.0.join("shots")], &dst, true, (Choice::Stop, false)).0)); let r = first.unwrap();
        assert_eq!(r.failed.len(), 1); assert_eq!(names(&t.0.join("shots")), ["f1.exr"], "what was moved is gone from here; what could not be stays"); assert_eq!(names(&dst.join("shots")), ["deep", "f0.exr", "f2.exr", "f3.exr"]);
        ok(e.run(Op::Retry { items: r.failed.clone(), mv: true })); assert!(!t.0.join("shots").exists(), "the folder it emptied went"); assert_eq!(len(&dst.join("shots/f1.exr")), 100);
        ok(e.run(Op::Undo)); ok(e.run(Op::Undo)); assert_eq!(names(&t.0.join("shots")), ["deep", "f0.exr", "f1.exr", "f2.exr", "f3.exr"]); assert!(!dst.join("shots").exists(), "the folders the move made went with it");
        let _ = std::fs::remove_dir_all(&dst);
    }
    /// Undo by its entry (the newest when the key was pressed), whatever was done since; Redo is emptied by a new
    /// operation also when the undo list is full.
    #[test]
    fn undo_takes_the_entry_it_was_pressed_for() {
        let t = Temp::new("ops-undo-of"); let _s = Sweep; t.file("a.exr", 3); let mut e = engine(&t);
        ok(e.run(Op::Rename { path: t.0.join("a.exr"), name: "b.exr".into() })); let rename = e.undo_list().last().unwrap().0;
        // (a long copy ended meanwhile: it is the newest now)
        t.dir("dst"); ok(e.run(Op::Transfer { paths: vec![t.0.join("b.exr")], dest: t.0.join("dst"), mv: false }));
        ok(e.run(Op::UndoOf(rename))); assert!(t.0.join("a.exr").exists() && !t.0.join("b.exr").exists(), "the rename is undone"); assert!(t.0.join("dst/b.exr").exists(), "the copy stays");
        assert_eq!(e.undo_label().as_deref(), Some("Copy of 1 Item")); assert_eq!(e.redo_label().as_deref(), Some("Rename"));
        // an entry that is gone: nothing
        let r = ok(e.run(Op::UndoOf(rename))); assert!(r.changed.is_empty());
        let again = e.redo_list().last().unwrap().0; ok(e.run(Op::RedoOf(again))); assert!(t.0.join("b.exr").exists()); assert!(e.redo_label().is_none());
        // a full list: the newest operation still empties what could be redone
        t.dir("many"); for _ in 0..205 { ok(e.run(Op::NewStamped { dir: t.0.join("many"), base: format!("f{}", e.undo_list().last().map(|l| l.0).unwrap_or(0)) })); }
        assert_eq!(e.undo_list().len(), 200); ok(e.run(Op::Undo)); assert!(e.redo_label().is_some());
        ok(e.run(Op::NewStamped { dir: t.0.join("many"), base: "last".into() })); assert!(e.redo_label().is_none(), "a new operation empties Redo with the list full");
    }
    /// A rename that changes only the case of letters: the item itself on a volume that does not tell them apart;
    /// on one that does (given by `UFB_TEST_CASE_VOLUME`), another item of that name is never replaced.
    #[test]
    fn a_rename_of_the_case_alone_replaces_nothing() {
        let t = Temp::new("ops-case"); t.file("Plate.exr", 3); let mut e = engine(&t);
        ok(e.run(Op::Rename { path: t.0.join("Plate.exr"), name: "plate.exr".into() })); assert_eq!(names(&t.0), ["plate.exr"]);
        if let Some(vol) = std::env::var_os("UFB_TEST_CASE_VOLUME") {
            let d = PathBuf::from(vol).join("ufb-case-test"); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("Plate.exr"), b"one").unwrap(); std::fs::write(d.join("plate.exr"), b"other!").unwrap();
            let mut e = Engine::new(Guard::none());
            assert!(e.run(Op::Rename { path: d.join("Plate.exr"), name: "plate.exr".into() }).error.is_some_and(|w| w.contains("already taken")));
            assert!(e.run(Op::RenameMany { pairs: vec![(d.join("Plate.exr"), "plate.exr".into())] }).error.is_some_and(|w| w.contains("already taken")));
            assert_eq!(std::fs::read(d.join("plate.exr")).unwrap(), b"other!"); assert_eq!(std::fs::read(d.join("Plate.exr")).unwrap(), b"one");
            let _ = std::fs::remove_dir_all(&d);
        }
    }
    /// Replace: what is there makes room only when the new one is whole - a copy called off leaves it where it was.
    #[test]
    fn what_is_replaced_stays_until_the_new_one_is_whole() {
        let t = Temp::new("ops-replace-late"); let _s = Sweep; t.dir("src"); t.dir("dst"); t.file("src/a.exr", 10); t.file("dst/a.exr", 1);
        let mut e = engine(&t); let (cancel, status) = (AtomicBool::new(false), Mutex::new(None));
        // (called off at the very answer: the copy does not begin)
        let mut ask = |_: &Conflict| { cancel.store(true, Ordering::Relaxed); (Choice::Replace, false) };
        let r = e.run_with(Op::Transfer { paths: vec![t.0.join("src/a.exr")], dest: t.0.join("dst"), mv: false }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask });
        assert_eq!(r.error, None); assert_eq!(std::fs::metadata(t.0.join("dst/a.exr")).unwrap().len(), 1, "the old one is still there"); assert_eq!(names(&t.0.join("dst")), ["a.exr"]); assert!(e.undo_label().is_none());
        // carried through: the new one is there, the old one comes back by Undo (where there is a Trash to bring it back from)
        cancel.store(false, Ordering::Relaxed); let mut ask = |_: &Conflict| (Choice::Replace, false);
        for mv in [false, true] {
            t.file("src/a.exr", 10); std::fs::write(t.0.join("dst/a.exr"), b"x").unwrap();
            ok(e.run_with(Op::Transfer { paths: vec![t.0.join("src/a.exr")], dest: t.0.join("dst"), mv }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }));
            assert_eq!(std::fs::metadata(t.0.join("dst/a.exr")).unwrap().len(), 10); assert_eq!(names(&t.0.join("dst")), ["a.exr"], "nothing of ours is left beside it"); assert_eq!(t.0.join("src/a.exr").exists(), !mv);
            #[cfg(target_os = "macos")] { ok(e.run(Op::Undo)); assert_eq!(std::fs::metadata(t.0.join("dst/a.exr")).unwrap().len(), 1, "what was replaced is back"); assert!(t.0.join("src/a.exr").exists()); }
        }
        // a question answered Stop is told as such
        t.file("src/a.exr", 10); let mut ask = |_: &Conflict| (Choice::Stop, false);
        let r = e.run_with(Op::Transfer { paths: vec![t.0.join("src/a.exr")], dest: t.0.join("dst"), mv: false }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }); assert!(r.stopped && r.error.is_none());
    }
    /// A name near the longest a volume takes is copied all the same (the name of the unfinished copy is cut to fit).
    #[test]
    fn a_very_long_name_is_copied() {
        let t = Temp::new("ops-long"); let _s = Sweep; t.dir("dst"); let name = format!("{}.exr", "n".repeat(246)); t.file(&name, 5); let mut e = engine(&t);
        ok(e.run(Op::Transfer { paths: vec![t.0.join(&name)], dest: t.0.join("dst"), mv: false })); assert_eq!(names(&t.0.join("dst")), [name.clone()]);
        assert!(name_of(&partial(&t.0.join(&name))).len() <= 255);
    }
    #[test]
    fn the_names_each_system_gives() {
        #[cfg(not(windows))] { assert_eq!(new_folder_name(1), "untitled folder"); assert_eq!(new_folder_name(3), "untitled folder 3");
            assert_eq!(copy_name("plate.exr", false, 1), "plate copy.exr"); assert_eq!(copy_name("plate.exr", false, 2), "plate copy 2.exr"); assert_eq!(copy_name("renders.v2", true, 1), "renders.v2 copy"); assert_eq!(copy_name("README", false, 1), "README copy"); assert_eq!(copy_name(".env", false, 1), ".env copy"); }
        #[cfg(windows)] { assert_eq!(new_folder_name(2), "New folder (2)"); assert_eq!(copy_name("plate.exr", false, 2), "plate - Copy (2).exr"); }
        assert!(name_fault("").is_some() && name_fault("a/b").is_some() && name_fault("..").is_some()); assert_eq!(name_fault("shot_010 v2.exr"), None);
    }
    #[test]
    fn the_belt_holds_everything_to_the_folders_given() {
        let t = Temp::new("ops-guard"); t.dir("job"); t.file("job/a.txt", 1); t.file("outside.txt", 1);
        let g = Guard::new(&[t.0.join("job")]);
        assert!(g.allows(&t.0.join("job/a.txt")) && g.allows(&t.0.join("job/new-name")), "a name inside is allowed"); assert!(!g.allows(&t.0.join("job/sub/b")), "an enclosing folder that is not there is not");
        assert!(!g.allows(&t.0.join("outside.txt")) && !g.allows(&t.0.join("job")), "not beside the folder, and not the folder itself"); assert!(!g.allows(&t.0.join("job/../outside.txt")), "a way round is resolved");
        #[cfg(unix)] { std::os::unix::fs::symlink(&t.0, t.0.join("job/link")).unwrap(); assert!(!g.allows(&t.0.join("job/link/outside.txt")), "a link does not lead outside"); }
        let mut e = Engine::new(g);
        for op in [Op::Rename { path: t.0.join("outside.txt"), name: "x.txt".into() }, Op::Trash { paths: vec![t.0.join("outside.txt")] }, Op::Delete { paths: vec![t.0.join("outside.txt")] }, Op::Duplicate { paths: vec![t.0.join("outside.txt")] }, Op::NewFolder { dir: t.0.clone() }] {
            assert_eq!(e.run(op).error.as_deref(), Some(GUARDED)); }
        assert_eq!(names(&t.0), ["job", "outside.txt"], "nothing outside was touched"); assert!(e.undo_label().is_none());
        assert!(Engine::new(Guard::new(&[])).run(Op::NewFolder { dir: t.0.join("job") }).error.is_some(), "started with no folder: nothing may be changed");
    }
    #[test]
    fn a_job_and_an_item_are_made_by_the_type_and_taken_back() {
        let _sweep = Sweep; let t = Temp::new("made"); t.dir("job"); let mut e = Engine::new(Guard::new(&[t.0.join("job")])); let jobs = t.0.join("job");
        // behind the belt: nothing is made outside
        assert!(e.run(Op::NewJob { parent: t.0.clone(), number: "1".into(), name: "x".into() }).error.is_some()); assert!(!t.0.join("1_x").exists());
        let r = ok(e.run(Op::NewJob { parent: jobs.clone(), number: "000123".into(), name: "A Film".into() })); let job = jobs.join("000123_A_Film");
        assert_eq!(r.made, [job.clone()]); assert_eq!(r.kind, Some(Kind::NewJob)); assert!(job.join("3d/assets").is_dir()); assert_eq!(e.undo_label().as_deref(), Some("New Job"));
        // the same again is refused, and leaves nothing to undo twice
        assert!(e.run(Op::NewJob { parent: jobs.clone(), number: "000123".into(), name: "A Film".into() }).error.is_some_and(|w| w.contains("already exists")));
        // an item in a folder the type does not name is a plain folder
        std::fs::create_dir(job.join("misc")).unwrap();
        let r = ok(e.run(Op::AddItem { dir: job.join("misc"), name: "one".into() })); assert_eq!(r.made, [job.join("misc/one")]); assert_eq!(r.changed, [job.join("misc")]); assert_eq!(e.undo_label().as_deref(), Some("Add Item"));
        #[cfg(target_os = "macos")] {
            let u = ok(e.run(Op::Undo)); assert!(!job.join("misc/one").exists() && u.unmade.is_empty()); assert_eq!(e.undo_label().as_deref(), Some("New Job"));
            let u = ok(e.run(Op::Undo)); assert!(!job.exists(), "the job went to the Trash"); assert_eq!(u.unmade, [job.clone()]); assert_eq!(u.changed, [jobs]); assert!(e.undo_label().is_none());
        }
    }
    #[cfg(target_os = "macos")]
    #[test]
    fn what_was_undone_is_done_again_until_something_new_is_done() {
        let _sweep = Sweep; let t = Temp::new("redo"); let mut e = engine(&t); t.file("a.exr", 3);
        ok(e.run(Op::Rename { path: t.0.join("a.exr"), name: "plate.exr".into() })); let made = ok(e.run(Op::NewFolder { dir: t.0.clone() })).made[0].clone();
        assert!(e.redo_label().is_none(), "nothing was undone yet"); assert!(e.run(Op::Redo).changed.is_empty());
        // two undone, then done again in the order they were made
        ok(e.run(Op::Undo)); assert!(!made.exists()); assert_eq!(e.redo_label().as_deref(), Some("New Folder"));
        ok(e.run(Op::Undo)); assert!(t.0.join("a.exr").exists()); assert_eq!(e.redo_label().as_deref(), Some("Rename"));
        ok(e.run(Op::Redo)); assert!(t.0.join("plate.exr").exists() && !t.0.join("a.exr").exists()); assert_eq!(e.undo_label().as_deref(), Some("Rename")); assert_eq!(e.redo_label().as_deref(), Some("New Folder"));
        ok(e.run(Op::Redo)); assert!(made.exists()); assert!(e.redo_label().is_none()); assert_eq!(e.undo_label().as_deref(), Some("New Folder"));
        // what was done again is undone again; and something NEW empties what could be done again
        ok(e.run(Op::Undo)); assert!(!made.exists()); assert_eq!(e.redo_label().as_deref(), Some("New Folder"));
        t.file("b.exr", 1); ok(e.run(Op::Trash { paths: vec![t.0.join("b.exr")] })); assert!(e.redo_label().is_none(), "a new operation: nothing to do again");
        ok(e.run(Op::Undo)); assert!(t.0.join("b.exr").exists()); assert_eq!(e.redo_label().as_deref(), Some("Move to Trash")); ok(e.run(Op::Redo)); assert!(!t.0.join("b.exr").exists());
    }
    #[test]
    fn several_are_renamed_in_one_step_all_or_none() {
        let t = Temp::new("many"); let mut e = engine(&t); for n in ["shot_010.1001.exr", "shot_010.1002.exr", "shot_010_notes.txt", "other.txt"] { t.file(n, 2); } t.dir("shot_010.v2");
        assert_eq!(replaced_name("shot_010.1001.exr", false, "010", "020"), "shot_020.1001.exr"); assert_eq!(replaced_name("a.exr", false, "exr", "png"), "a.exr", "the extension is not touched");
        assert_eq!(replaced_name("shot_010.v2", true, "v2", "v3"), "shot_010.v3", "a folder has no extension"); assert_eq!(replaced_name("x.txt", false, "", "y"), "x.txt");
        let pairs = |find: &str, with: &str| -> Vec<(PathBuf, String)> { names(&t.0).into_iter().map(|n| { let p = t.0.join(&n); let d = p.is_dir(); (p, replaced_name(&n, d, find, with)) }).collect() };
        let r = ok(e.run(Op::RenameMany { pairs: pairs("shot_010", "shot_020") })); assert_eq!(r.made.len(), 4); assert_eq!(r.moved.len(), 4);
        assert_eq!(names(&t.0), ["other.txt", "shot_020.1001.exr", "shot_020.1002.exr", "shot_020.v2", "shot_020_notes.txt"]); assert_eq!(e.undo_label().as_deref(), Some("Rename of 4 Items"));
        // one step back, and one step forward again
        ok(e.run(Op::Undo)); assert!(names(&t.0).contains(&"shot_010.1001.exr".to_string()) && !names(&t.0).iter().any(|n| n.contains("020")));
        ok(e.run(Op::Redo)); assert!(names(&t.0).contains(&"shot_020.1001.exr".to_string()));
        // a name that is taken, two that would be one, a name that will not do: nothing is renamed
        t.file("shot_030.1001.exr", 1);
        let before = names(&t.0);
        assert!(e.run(Op::RenameMany { pairs: vec![(t.0.join("shot_020.1001.exr"), "shot_030.1001.exr".into()), (t.0.join("shot_020.1002.exr"), "fine.exr".into())] }).error.is_some_and(|w| w.contains("already taken")));
        assert!(e.run(Op::RenameMany { pairs: vec![(t.0.join("shot_020.1001.exr"), "same.exr".into()), (t.0.join("shot_020.1002.exr"), "SAME.exr".into())] }).error.is_some_and(|w| w.contains("Two of them")));
        assert!(e.run(Op::RenameMany { pairs: vec![(t.0.join("shot_020.1001.exr"), "a/b.exr".into())] }).error.is_some());
        assert_eq!(names(&t.0), before);
    }
    #[test]
    fn a_new_folder_and_a_rename_and_their_undo() {
        let _sweep = Sweep;
        let t = Temp::new("ops-rename"); t.file("a.exr", 3); t.file("b.exr", 4); let mut e = engine(&t);
        let r = ok(e.run(Op::NewFolder { dir: t.0.clone() })); let first = r.made[0].clone(); assert_eq!(r.changed, [t.0.clone()]); assert!(first.is_dir());
        let second = ok(e.run(Op::NewFolder { dir: t.0.clone() })).made[0].clone(); assert_ne!(first, second); assert_eq!(name_of(&second), new_folder_name(2));
        assert_eq!(e.undo_label().as_deref(), Some("New Folder"));
        // a name that is taken is refused, and nothing changes; a free one is taken
        let r = e.run(Op::Rename { path: t.0.join("a.exr"), name: "b.exr".into() }); assert_eq!(r.error, Some(taken("b.exr"))); assert_eq!(std::fs::metadata(t.0.join("b.exr")).unwrap().len(), 4, "the other file is as it was");
        assert!(e.run(Op::Rename { path: t.0.join("a.exr"), name: "x/y".into() }).error.is_some());
        let r = ok(e.run(Op::Rename { path: t.0.join("a.exr"), name: "plate.exr".into() })); assert_eq!(r.made, [t.0.join("plate.exr")]); assert!(!t.0.join("a.exr").exists()); assert_eq!(e.undo_label().as_deref(), Some("Rename"));
        // only the case of its letters
        ok(e.run(Op::Rename { path: t.0.join("plate.exr"), name: "Plate.EXR".into() })); assert!(names(&t.0).contains(&"Plate.EXR".to_string()));
        // undo, newest first: the case, the rename, the second folder, the first
        ok(e.run(Op::Undo)); assert!(names(&t.0).contains(&"plate.exr".to_string()));
        let r = ok(e.run(Op::Undo)); assert_eq!(r.made, [t.0.join("a.exr")]); assert_eq!(std::fs::metadata(t.0.join("a.exr")).unwrap().len(), 3);
        // an undo whose old name is taken again says so and replaces nothing
        ok(e.run(Op::Rename { path: t.0.join("a.exr"), name: "c.exr".into() })); t.file("a.exr", 9);
        assert!(e.run(Op::Undo).error.is_some_and(|w| w.contains("taken again"))); assert_eq!(std::fs::metadata(t.0.join("a.exr")).unwrap().len(), 9); assert!(t.0.join("c.exr").exists());
        #[cfg(target_os = "macos")] { ok(e.run(Op::Undo)); assert!(!second.exists(), "the folder made last went to the Trash"); ok(e.run(Op::Undo)); assert!(!first.exists()); assert!(e.undo_label().is_none()); assert!(e.run(Op::Undo).changed.is_empty(), "nothing left to undo"); }
    }
    #[test]
    fn a_duplicate_is_whole_keeps_its_times_and_never_replaces() {
        let _sweep = Sweep;
        let t = Temp::new("ops-dup"); t.file("plate.exr", 5000); t.file("shots/010/comp.nk", 20); t.file("shots/010/renders/beauty.exr", 300);
        // the name the first copy would take is taken
        let first = copy_name("plate.exr", false, 1); t.file(&first, 1);
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(t.0.join("plate.exr")).unwrap().set_modified(old).unwrap();
        let mut e = engine(&t);
        let r = ok(e.run(Op::Duplicate { paths: vec![t.0.join("plate.exr"), t.0.join("shots")] }));
        assert_eq!(r.made, [t.0.join(copy_name("plate.exr", false, 2)), t.0.join(copy_name("shots", true, 1))], "the first copy's name was taken: the second is given"); assert_eq!(std::fs::metadata(t.0.join(&first)).unwrap().len(), 1, "what was there is as it was");
        let copy = &r.made[0]; let m = std::fs::metadata(copy).unwrap(); assert_eq!(m.len(), 5000); assert_eq!(m.modified().unwrap(), old, "the copy keeps the file's time");
        assert_eq!(std::fs::metadata(r.made[1].join("010/renders/beauty.exr")).unwrap().len(), 300, "a folder is copied with everything in it");
        assert!(!names(&t.0).iter().any(|n| n.contains("ufb-partial")), "no partial file is left"); assert_eq!(e.undo_label().as_deref(), Some("Duplicate of 2 Items"));
        // undo: the copies go to the Trash - but one that was changed since stays, and that is said
        #[cfg(target_os = "macos")] {
            std::fs::write(copy, b"edited since").unwrap();
            let u = e.run(Op::Undo); assert!(u.error.is_some_and(|w| w.contains("left where it is"))); assert!(copy.exists(), "the changed copy stays"); assert!(!r.made[1].exists(), "the untouched one went to the Trash");
            assert!(t.0.join("plate.exr").exists() && t.0.join("shots/010/comp.nk").exists(), "the originals are untouched");
        }
        // a SEQUENCE is duplicated as a sequence: the copy's name goes on its base, the frame numbers stay; one name for all its frames
        for f in 1..=3 { t.file(&format!("seq.{f:04}.exr"), 10 * f); } t.file(&format!("{}.0002.exr", copy_name("seq", true, 1)), 1);
        let frames: Vec<(PathBuf, String, String)> = (1..=3).map(|f| (t.0.join(format!("seq.{f:04}.exr")), "seq".to_string(), format!(".{f:04}.exr"))).collect();
        let r = ok(e.run(Op::DuplicateSequence { frames })); let second = copy_name("seq", true, 2);
        assert_eq!(r.made, (1..=3).map(|f| t.0.join(format!("{second}.{f:04}.exr"))).collect::<Vec<_>>(), "the first copy name was taken by ONE frame: the whole sequence takes the second"); assert_eq!(std::fs::metadata(&r.made[2]).unwrap().len(), 30);
        assert_eq!(min_paths::sequence::group(&names(&t.0), &Default::default()).iter().map(|g| g.display_name()).collect::<Vec<_>>(), [format!("{second}.[0001-0003].exr"), "seq.[0001-0003].exr".to_string()], "and the copy is a sequence too");
        // a copy that is called off leaves nothing behind
        let cancel = AtomicBool::new(true); let mut none = |_: u64| {}; let dst = t.0.join("never.exr");
        assert!(copy_tree(&t.0.join("plate.exr"), &dst, &mut Progress { cancel: &cancel, bytes: &mut none }).is_err()); assert!(!dst.exists() && !partial(&dst).exists());
        let dst = t.0.join("never-folder"); assert!(copy_tree(&t.0.join("shots"), &dst, &mut Progress { cancel: &cancel, bytes: &mut none }).is_err()); assert!(!dst.exists());
        // ... and a copy onto a name that is taken is refused, the file there untouched
        let cancel = AtomicBool::new(false); assert_eq!(copy_tree(&t.0.join("plate.exr"), &t.0.join(&first), &mut Progress { cancel: &cancel, bytes: &mut none }).unwrap_err().kind(), std::io::ErrorKind::AlreadyExists); assert_eq!(std::fs::metadata(t.0.join(&first)).unwrap().len(), 1);
    }
    /// Run a copy or a move with a fixed answer to every question; how often it was asked comes back too.
    fn transfer(e: &mut Engine, paths: Vec<PathBuf>, dest: &Path, mv: bool, answer: (Choice, bool)) -> (Report, usize) {
        let (cancel, status) = (AtomicBool::new(false), Mutex::new(None)); let mut asked = 0; let mut ask = |_: &Conflict| { asked += 1; answer };
        let r = e.run_with(Op::Transfer { paths, dest: dest.to_path_buf(), mv }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }); assert!(status.lock().unwrap().is_none(), "nothing runs any more"); (r, asked)
    }
    fn len(p: &Path) -> u64 { std::fs::metadata(p).unwrap().len() }
    #[test]
    fn a_copy_into_a_folder_asks_about_a_taken_name_and_merges_folders() {
        let _sweep = Sweep;
        let t = Temp::new("ops-copy"); t.file("src/a.exr", 10); t.file("src/b.exr", 20); t.file("src/shots/010/comp.nk", 30); t.file("src/shots/020/comp.nk", 40);
        t.file("dst/a.exr", 1); t.file("dst/shots/010/comp.nk", 2); t.file("dst/shots/010/notes.txt", 3);
        let (src, dst) = (t.0.join("src"), t.0.join("dst")); let all = || vec![src.join("a.exr"), src.join("b.exr"), src.join("shots")]; let mut e = engine(&t);
        // asked, and stopped at the first question: nothing of the rest is done, nothing replaced
        let (r, asked) = transfer(&mut e, all(), &dst, false, (Choice::Stop, false)); assert_eq!((r.error.clone(), asked), (None, 1)); assert_eq!(names(&dst), ["a.exr", "shots"]); assert_eq!(len(&dst.join("a.exr")), 1);
        // skip, one at a time: asked for each of the two taken names; b.exr and what is new in the folders come; the folders MERGED
        let (r, asked) = transfer(&mut e, all(), &dst, false, (Choice::Skip, false)); assert_eq!((r.error.clone(), asked), (None, 2));
        assert_eq!(names(&dst), ["a.exr", "b.exr", "shots"]); assert_eq!(len(&dst.join("a.exr")), 1); assert_eq!(len(&dst.join("shots/010/comp.nk")), 2, "skipped inside the merged folder too");
        assert_eq!(len(&dst.join("shots/020/comp.nk")), 40, "what was not there came"); assert_eq!(len(&dst.join("shots/010/notes.txt")), 3, "what only the destination had stays"); assert!(r.changed.contains(&dst)); assert!(src.join("shots/020/comp.nk").exists(), "a copy leaves its source");
        assert_eq!(e.undo_label().as_deref(), Some("Copy of 2 Items"), "b.exr and the folder 020");
        // keep both, for all: asked once; each gets the second one's name
        let (r, asked) = transfer(&mut e, vec![src.join("a.exr"), src.join("b.exr")], &dst, false, (Choice::KeepBoth, true)); assert_eq!((r.error.clone(), asked), (None, 1));
        let (a2, b2) = (keep_both_name("a.exr", false, 2), keep_both_name("b.exr", false, 2)); assert_eq!(len(&dst.join(&a2)), 10); assert_eq!(len(&dst.join(&b2)), 20); assert_eq!(len(&dst.join("a.exr")), 1); assert_eq!(r.made, [dst.join(&a2), dst.join(&b2)]);
        // undo takes exactly those two back
        ok(e.run(Op::Undo)); assert!(!dst.join(&a2).exists() && !dst.join(&b2).exists() && dst.join("b.exr").exists());
        // replace: the new one is there, whole; and undo brings the old one back (macOS: it went to the Trash)
        let (r, _) = transfer(&mut e, vec![src.join("a.exr")], &dst, false, (Choice::Replace, false)); assert_eq!(r.error, None); assert_eq!(len(&dst.join("a.exr")), 10);
        #[cfg(target_os = "macos")] { ok(e.run(Op::Undo)); assert_eq!(len(&dst.join("a.exr")), 1, "what was replaced is back"); }
        // into the folder it is in: a duplicate, under the system's name for one; into itself: refused
        let (r, asked) = transfer(&mut e, vec![src.join("b.exr")], &src, false, (Choice::Stop, false)); assert_eq!((r.error, asked), (None, 0)); assert_eq!(len(&src.join(copy_name("b.exr", false, 1))), 20);
        let (r, _) = transfer(&mut e, vec![src.join("shots")], &src.join("shots/010"), false, (Choice::Stop, false)); assert!(r.error.is_some_and(|w| w.contains("into itself"))); assert_eq!(names(&src.join("shots/010")), ["comp.nk"]);
        // from outside the belt INTO it is a copy like any other (the source is only read); out of it is refused
        let o = Temp::new("ops-copy-outside"); o.file("plate.mov", 77);
        let (r, _) = transfer(&mut e, vec![o.0.join("plate.mov")], &dst, false, (Choice::Stop, false)); assert_eq!(r.error, None); assert_eq!(len(&dst.join("plate.mov")), 77);
        let (r, _) = transfer(&mut e, vec![dst.join("plate.mov")], &o.0, false, (Choice::Stop, false)); assert_eq!(r.error.as_deref(), Some(GUARDED)); assert_eq!(names(&o.0), ["plate.mov"]);
        let (r, _) = transfer(&mut e, vec![o.0.join("plate.mov")], &dst.join("shots"), true, (Choice::Stop, false)); assert_eq!(r.error.as_deref(), Some(GUARDED), "a move takes the source away: it must be inside the belt too"); assert!(o.0.join("plate.mov").exists());
    }
    #[test]
    fn a_move_is_a_rename_merges_and_is_undone() {
        let _sweep = Sweep;
        let t = Temp::new("ops-move"); t.file("src/a.exr", 10); t.file("src/shots/010/comp.nk", 30); t.file("src/shots/020/comp.nk", 40); t.file("dst/shots/010/comp.nk", 2); t.dir("dst/empty");
        let (src, dst) = (t.0.join("src"), t.0.join("dst")); let mut e = engine(&t);
        let (r, asked) = transfer(&mut e, vec![src.join("a.exr"), src.join("shots")], &dst, true, (Choice::Skip, false)); assert_eq!((r.error.clone(), asked), (None, 1));
        assert!(!src.join("a.exr").exists()); assert_eq!(len(&dst.join("a.exr")), 10); assert_eq!(len(&dst.join("shots/020/comp.nk")), 40); assert!(!src.join("shots/020").exists(), "what moved is gone from its place");
        assert_eq!(len(&src.join("shots/010/comp.nk")), 30, "what was skipped stays where it was - and so its folders stay"); assert_eq!(len(&dst.join("shots/010/comp.nk")), 2);
        assert!(r.changed.contains(&dst) && r.changed.contains(&src)); assert_eq!(e.undo_label().as_deref(), Some("Move of 2 Items"));
        // into the folder it is in: nothing; into its own subfolder: refused
        let (r, _) = transfer(&mut e, vec![dst.join("a.exr")], &dst, true, (Choice::Stop, false)); assert_eq!(r.error, None); assert!(dst.join("a.exr").exists());
        let (r, _) = transfer(&mut e, vec![dst.join("shots")], &dst.join("shots/020"), true, (Choice::Stop, false)); assert!(r.error.is_some_and(|w| w.contains("into itself"))); assert!(dst.join("shots/020/comp.nk").exists());
        // undo: everything that moved is back where it was
        ok(e.run(Op::Undo)); assert_eq!(len(&src.join("a.exr")), 10); assert_eq!(len(&src.join("shots/020/comp.nk")), 40); assert!(!dst.join("a.exr").exists() && !dst.join("shots/020").exists()); assert_eq!(len(&dst.join("shots/010/comp.nk")), 2);
        // a move that replaces: asked; the old one out of the way, the moved one in its place
        let (r, _) = transfer(&mut e, vec![src.join("shots/010/comp.nk")], &dst.join("shots/010"), true, (Choice::Replace, false)); assert_eq!(r.error, None); assert_eq!(len(&dst.join("shots/010/comp.nk")), 30); assert!(!src.join("shots/010/comp.nk").exists());
        #[cfg(target_os = "macos")] { ok(e.run(Op::Undo)); assert_eq!(len(&src.join("shots/010/comp.nk")), 30); assert_eq!(len(&dst.join("shots/010/comp.nk")), 2, "what was replaced is back"); }
    }
    #[test]
    fn a_copy_tells_how_it_stands_and_can_be_called_off() {
        let t = Temp::new("ops-cancel"); for i in 0..40 { t.file(&format!("src/f{i:02}.exr"), 1000); } t.dir("dst"); let mut e = engine(&t);
        let (cancel, status) = (AtomicBool::new(false), Mutex::new(None)); let mut ask = |_: &Conflict| (Choice::Stop, false);
        // called off before it starts: nothing comes, nothing to undo
        cancel.store(true, Ordering::Relaxed);
        let r = e.run_with(Op::Transfer { paths: vec![t.0.join("src")], dest: t.0.join("dst"), mv: false }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask });
        assert_eq!(r.error, None, "calling off is not a failure"); assert!(names(&t.0.join("dst")).is_empty()); assert!(e.undo_label().is_none());
        // how it stands: the items and bytes counted before it began
        cancel.store(false, Ordering::Relaxed); let seen = std::sync::Arc::new(Mutex::new(Vec::<Status>::new())); let files: Vec<PathBuf> = (0..40).map(|i| t.0.join(format!("src/f{i:02}.exr"))).collect();
        let mut n = 0; let mut measured = 0; for f in &files { measure(f, &cancel, &mut n, &mut measured); } assert_eq!((n, measured), (40, 40_000));
        let r = e.run_with(Op::Transfer { paths: files, dest: t.0.join("dst"), mv: false }, &mut Ctl { cancel: &cancel, status: &status, ask: &mut ask }); assert_eq!(r.error, None); assert_eq!(names(&t.0.join("dst")).len(), 40); let _ = seen;
        assert_eq!(e.undo_label().as_deref(), Some("Copy of 40 Items"));
    }
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn the_trash_and_back() {
        let _sweep = Sweep;
        let t = Temp::new("ops-trash"); t.file("a.exr", 3); t.file("folder/b.exr", 4); let mut e = engine(&t);
        let r = ok(e.run(Op::Trash { paths: vec![t.0.join("a.exr"), t.0.join("folder")] })); assert_eq!(r.changed, [t.0.clone()]); assert!(names(&t.0).is_empty()); assert_eq!(e.undo_label().as_deref(), Some("Move to Trash of 2 Items"));
        let r = ok(e.run(Op::Undo)); assert_eq!(names(&t.0), ["a.exr", "folder"]); assert_eq!(r.made.len(), 2); assert_eq!(std::fs::metadata(t.0.join("folder/b.exr")).unwrap().len(), 4);
        // put back onto a name that is taken again: refused, said, nothing replaced
        ok(e.run(Op::Trash { paths: vec![t.0.join("a.exr")] })); t.file("a.exr", 9);
        assert!(e.run(Op::Undo).error.is_some_and(|w| w.contains("could not be put back"))); assert_eq!(std::fs::metadata(t.0.join("a.exr")).unwrap().len(), 9);
        // for good
        ok(e.run(Op::Delete { paths: vec![t.0.join("a.exr"), t.0.join("folder")] })); assert!(names(&t.0).is_empty()); assert!(e.undo_label().is_none(), "what is deleted for good is not in the list");
    }
}
