//! What is remembered between starts. `MT_SETTINGS_DIR` moves it (tests, walks).
use min_settings::{Key, Schema, Settings};
pub const FOLDER: &str = "output/folder"; /// the deliveries of the batch started last, as JSON
pub const LAST: &str = "batch/deliveries"; pub const OWN_TAIL: &str = "output/own_tail"; pub const LOOP: &str = "player/loop"; pub const MUTED: &str = "player/muted"; pub const VOLUME: &str = "player/volume"; pub const DRAWER: &str = "color/open"; pub const DRAWER_HEIGHT: &str = "color/height";
static SCHEMA: Schema = Schema { keys: &[Key::str(FOLDER, ""), Key::str(LAST, ""), Key::int(OWN_TAIL, 0, 0, 240), Key::bool(LOOP, true), Key::bool(MUTED, false), Key::float(VOLUME, 1.0, 0.0, 1.0), Key::bool(DRAWER, false), Key::int(DRAWER_HEIGHT, 300, 200, 600)] };
pub fn open() -> Settings { Settings::open("minTranscode", "MT", &SCHEMA) }
/// The application's own folder: its settings, its queue.
pub fn folder() -> Option<std::path::PathBuf> { open().path().and_then(|p| p.parent()).map(Into::into) }
