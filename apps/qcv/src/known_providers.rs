//! The providers QCView knows of without their being installed (canon row 640): for each, the file types it opens,
//! the page where a person gets it, and where its program would be. A file of such a type met while no provider
//! opens it gets a notice with a button to that page; a provider found at one of its places is used although it has
//! not described itself yet.
//!
//! The table has one row since QCView 3.0.8 (row 642): QCRAW, a program of its own that plays camera RAW clips and
//! is released beside QCView. `QCV_KNOWN_PROVIDERS` names a JSON file with more entries, for tests:
//! `[{ "name": "...", "extensions": ["..."], "page": "https://...", "places": ["~/..."], "args": ["serve"] }]`.
use min_framelink::described::Known;

fn table() -> Vec<Known> {
    let places: &[&str] = if cfg!(target_os = "macos") { &["/Applications/QCRAW.app/Contents/MacOS/qcraw", "~/Applications/QCRAW.app/Contents/MacOS/qcraw"] }
        else if cfg!(windows) { &["%LOCALAPPDATA%\\Microsoft\\WindowsApps\\qcraw.exe"] } else { &[] };
    vec![Known { name: "QCRAW".into(), extensions: vec!["braw".into(), "r3d".into(), "nev".into()], page: "https://qcview.app/qcraw/".into(), places: places.iter().map(|p| p.to_string()).collect(), args: vec!["serve".into()] }]
}

pub fn list() -> Vec<Known> {
    let mut all = table();
    if let Some(f) = std::env::var_os("QCV_KNOWN_PROVIDERS") { match std::fs::read(&f).map_err(|e| e.to_string()).and_then(|b| serde_json::from_slice::<Vec<Known>>(&b).map_err(|e| e.to_string())) { Ok(more) => all.extend(more), Err(e) => eprintln!("QCV_KNOWN_PROVIDERS: {e}") } }
    for k in &mut all { k.extensions = k.extensions.iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()).filter(|e| !e.is_empty()).collect(); }
    // a page is opened by the system: only a web address is taken
    all.retain(|k| k.page.starts_with("https://") && !k.name.is_empty());
    all
}
