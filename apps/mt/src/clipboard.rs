pub fn set(t: &str) { if let Ok(mut c) = arboard::Clipboard::new() { let _ = c.set_text(t.to_string()); } }
pub fn get() -> Option<String> { arboard::Clipboard::new().ok()?.get_text().ok() }
