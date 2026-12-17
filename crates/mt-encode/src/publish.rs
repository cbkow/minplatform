//! From the working name to the real one, never over a file that is there.
use mt_task::name;
use std::{io::ErrorKind, path::{Path, PathBuf}};

#[cfg(target_os = "macos")]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let c = |p: &Path| std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| std::io::Error::from(ErrorKind::InvalidInput));
    if unsafe { libc::renamex_np(c(from)?.as_ptr(), c(to)?.as_ptr(), libc::RENAME_EXCL) } == 0 { return Ok(()) }
    let e = std::io::Error::last_os_error();
    // storage without that call (some shares): look, then rename
    if matches!(e.raw_os_error(), Some(libc::ENOTSUP | libc::EINVAL)) { return look_then_rename(from, to) }
    Err(e)
}
#[cfg(windows)]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    let w = |p: &Path| p.as_os_str().encode_wide().chain([0]).collect::<Vec<u16>>();
    if unsafe { windows_sys::Win32::Storage::FileSystem::MoveFileExW(w(from).as_ptr(), w(to).as_ptr(), 0) } != 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}
#[cfg(not(any(target_os = "macos", windows)))]
fn rename_new(from: &Path, to: &Path) -> std::io::Result<()> { look_then_rename(from, to) }
#[cfg(not(windows))]
fn look_then_rename(from: &Path, to: &Path) -> std::io::Result<()> { if to.symlink_metadata().is_ok() { return Err(ErrorKind::AlreadyExists.into()) } std::fs::rename(from, to) }

/// The file under its name: `base`, or `base_v002` and on when that is taken.
pub fn publish(working: &Path, folder: &Path, base: &str, extension: &str) -> Result<PathBuf, String> {
    for _ in 0..50 {
        let taken: Vec<String> = std::fs::read_dir(folder).map_err(|e| format!("The output folder cannot be read: {e}."))?.filter_map(|e| Some(e.ok()?.file_name().to_string_lossy().into_owned())).collect();
        let to = folder.join(name::free(base, extension, &taken));
        match rename_new(working, &to) { Ok(()) => return Ok(to), Err(e) if e.kind() == ErrorKind::AlreadyExists => continue, Err(e) => return Err(format!("The finished file could not be given its name: {e}.")) }
    }
    Err("No free name was found for the finished file.".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn never_over_a_file() {
        let d = std::env::temp_dir().join(format!("mt-publish-{}", std::process::id())); std::fs::create_dir_all(&d).unwrap();
        for (i, want) in ["Spot.mov", "Spot_v002.mov", "Spot_v003.mov"].iter().enumerate() { let w = d.join(format!(".mt-{i}.part.mov")); std::fs::write(&w, want).unwrap(); let p = publish(&w, &d, "Spot", "mov").unwrap(); assert_eq!(p.file_name().unwrap().to_str().unwrap(), *want); assert!(!w.exists()); }
        for want in ["Spot.mov", "Spot_v002.mov", "Spot_v003.mov"] { assert_eq!(std::fs::read_to_string(d.join(want)).unwrap(), want); }
        std::fs::write(d.join("x"), "new").unwrap(); assert_eq!(rename_new(&d.join("x"), &d.join("Spot.mov")).unwrap_err().kind(), ErrorKind::AlreadyExists);
        // eight at once, one name
        std::thread::scope(|s| for i in 0..8 { let d = &d; s.spawn(move || { let w = d.join(format!(".mt-t{i}.part.mov")); std::fs::write(&w, "t").unwrap(); publish(&w, d, "Race", "mov").unwrap(); }); });
        assert_eq!(std::fs::read_dir(&d).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("Race")).count(), 8);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
