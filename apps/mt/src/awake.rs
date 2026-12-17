//! While something is being made the computer does not go to sleep by itself (its screen may).
#[derive(Default)]
pub struct Awake { #[cfg(target_os = "macos")] held: Option<std::process::Child>, #[cfg(windows)] held: Option<std::sync::mpsc::Sender<()>> }
impl Awake {
    #[cfg(target_os = "macos")]
    pub fn set(&mut self, on: bool) { if on == self.held.is_some() { return } if on { self.held = std::process::Command::new("/usr/bin/caffeinate").args(["-i", "-w", &std::process::id().to_string()]).spawn().ok(); } else if let Some(mut c) = self.held.take() { let _ = c.kill(); let _ = c.wait(); } }
    /// The wish belongs to the thread that made it: one stays for as long as it holds.
    #[cfg(windows)]
    pub fn set(&mut self, on: bool) { use windows_sys::Win32::System::Power::*; if on == self.held.is_some() { return } if on { let (tx, rx) = std::sync::mpsc::channel::<()>(); std::thread::spawn(move || unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED); let _ = rx.recv(); SetThreadExecutionState(ES_CONTINUOUS); }); self.held = Some(tx); } else { self.held = None; } }
    #[cfg(not(any(target_os = "macos", windows)))]
    pub fn set(&mut self, _on: bool) {}
}
#[cfg(target_os = "macos")]
impl Drop for Awake { fn drop(&mut self) { self.set(false); } }
