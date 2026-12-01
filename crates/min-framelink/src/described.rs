//! How a provider makes itself known. One JSON file a provider in a per-user folder:
//!
//! ```json
//! { "version": 1, "name": "Example Reader", "executable": "/path/to/reader", "args": ["serve"], "extensions": ["xyz"] }
//! ```
//!
//! A provider writes its own file (at its first start, or its installer does). A host reads the folder when it
//! starts and learns which file types it may hand to which program: none of that is written into the host.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Described {
    /// The description's own version: 1.
    pub version: u32,
    /// The provider's name as a person reads it.
    pub name: String,
    pub executable: PathBuf,
    /// What the executable is started with to speak the link on its standard input and output.
    #[serde(default)] pub args: Vec<String>,
    /// File extensions it opens, lower case, without the dot.
    pub extensions: Vec<String>,
}

/// The folder: `MIN_FRAMELINK_DIR` when set, else `minplatform/frame-providers` in the user's application-support
/// folder (macOS `~/Library/Application Support`, else `$XDG_CONFIG_HOME` or `~/.config`) - on Windows in the user's
/// profile folder itself, `%USERPROFILE%\minplatform\frame-providers`: a program installed as a package has what it
/// writes under `%APPDATA%` put into a store of its own, where a host does not see it.
pub fn dir() -> Option<PathBuf> {
    if let Some(d) = std::env::var_os("MIN_FRAMELINK_DIR") { if !d.is_empty() { return Some(PathBuf::from(d)) } }
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    let base = if cfg!(target_os = "macos") { home.map(|h| h.join("Library").join("Application Support")) }
        else if cfg!(windows) { std::env::var_os("USERPROFILE").map(PathBuf::from).or(home) }
        else { std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()).map(PathBuf::from).or_else(|| home.map(|h| h.join(".config"))) };
    base.map(|b| b.join("minplatform").join("frame-providers"))
}
/// Windows, where the folder was until the first packaged provider (`%APPDATA%\minplatform\frame-providers`): still
/// read, after the folder of today, for providers that wrote their description there.
fn dir_before() -> Option<PathBuf> {
    if !cfg!(windows) || std::env::var_os("MIN_FRAMELINK_DIR").is_some_and(|d| !d.is_empty()) { return None }
    std::env::var_os("APPDATA").map(PathBuf::from).map(|b| b.join("minplatform").join("frame-providers"))
}

/// A provider a host knows of from a table of its own, whether or not it is installed: the host can then say what a
/// file needs and where to get it, and can start a provider that is installed but has not described itself yet (one
/// that came from a store has run no code of its own before its user starts it).
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
pub struct Known {
    pub name: String,
    /// Lower case, without the dot.
    pub extensions: Vec<String>,
    /// A web page (`https://`) where a person gets the provider.
    pub page: String,
    /// Where its executable would be on this system, most likely first. `~/` is the home folder, `%NAME%` an
    /// environment variable.
    #[serde(default)] pub places: Vec<String>,
    #[serde(default)] pub args: Vec<String>,
}
static KNOWN: std::sync::OnceLock<Vec<Known>> = std::sync::OnceLock::new();
/// A host's call, once, before it first asks what is installed.
pub fn host_knows(list: Vec<Known>) { let _ = KNOWN.set(list); }
pub fn known() -> &'static [Known] { KNOWN.get().map(Vec::as_slice).unwrap_or(&[]) }
/// The known provider that opens this extension and is not among `installed`.
pub fn missing(installed: &[Described], extension_lower: &str) -> Option<&'static Known> {
    if installed.iter().any(|d| d.extensions.iter().any(|e| e == extension_lower)) { return None }
    known().iter().find(|k| k.extensions.iter().any(|e| e == extension_lower))
}
fn expand(place: &str) -> Option<PathBuf> {
    let home = || std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from);
    if let Some(rest) = place.strip_prefix("~/") { return home().map(|h| h.join(rest)) }
    let mut out = String::new(); let mut rest = place;
    while let Some(i) = rest.find('%') {
        let Some(j) = rest[i + 1..].find('%') else { break };
        out.push_str(&rest[..i]); out.push_str(&std::env::var(&rest[i + 1..i + 1 + j]).ok()?); rest = &rest[i + j + 2..];
    }
    out.push_str(rest); Some(PathBuf::from(out))
}
fn there(p: &Path) -> bool { p.is_file() || (cfg!(windows) && std::fs::symlink_metadata(p).is_ok()) }
fn found_at_a_place(k: &Known) -> Option<Described> {
    let executable = k.places.iter().filter_map(|p| expand(p)).find(|p| there(p))?;
    Some(Described { version: 1, name: k.name.clone(), executable, args: k.args.clone(), extensions: k.extensions.clone() })
}

/// Every provider described in the folder whose executable is there, by file name; after them, a provider the host
/// knows of that has no description and is found at one of its places. A file that does not parse, is of
/// another version, or names a program that is gone is passed over.
pub fn installed() -> Vec<Described> {
    let mut all = dir().map(|d| installed_in(&d)).unwrap_or_default();
    for d in dir_before().map(|d| installed_in(&d)).unwrap_or_default() { if !all.iter().any(|a| a.name == d.name) { all.push(d) } }
    for k in known() { if !all.iter().any(|a| a.name == k.name) { if let Some(d) = found_at_a_place(k) { all.push(d) } } }
    all
}
pub fn installed_in(dir: &Path) -> Vec<Described> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    // (the program is there: a file, or - Windows - the alias a packaged program is started by, which is a link the
    // plain question about a file may not follow)
    files.iter().filter_map(|f| serde_json::from_slice::<Described>(&std::fs::read(f).ok()?).ok()).filter(|d| d.version == 1 && there(&d.executable))
        .map(|mut d| { d.extensions = d.extensions.iter().map(|e| e.trim_start_matches('.').to_ascii_lowercase()).filter(|e| !e.is_empty()).collect(); d }).collect()
}

/// A provider's own call: write (or renew) its description as `<file_stem>.json`. Nothing is written when the file
/// already says the same.
pub fn describe(file_stem: &str, d: &Described) -> std::io::Result<()> {
    let dir = dir().ok_or_else(|| std::io::Error::other("no folder for provider descriptions"))?;
    let file = dir.join(format!("{file_stem}.json"));
    let text = serde_json::to_vec_pretty(d).map_err(std::io::Error::other)?;
    if std::fs::read(&file).is_ok_and(|old| old == text) { return Ok(()) }
    std::fs::create_dir_all(&dir)?;
    std::fs::write(file, text)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn a_known_provider_is_found_at_its_place() {
        let exe = std::env::current_exe().unwrap();
        let k = Known { name: "K".into(), extensions: vec!["kkk".into()], page: "https://example.com".into(), places: vec!["/nowhere/at/all".into(), exe.to_string_lossy().into_owned()], args: vec!["serve".into()] };
        let d = found_at_a_place(&k).unwrap();
        assert_eq!(d.executable, exe); assert_eq!(d.args, vec!["serve"]);
        assert!(found_at_a_place(&Known { places: vec!["%NO_SUCH_VARIABLE_HERE%/x".into(), "~/no/such/program".into()], ..k }).is_none());
        let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" }; let home = PathBuf::from(std::env::var_os(var).unwrap());
        assert_eq!(expand(&format!("%{var}%/a/b")), Some(PathBuf::from(format!("{}/a/b", home.to_string_lossy()))));
        assert_eq!(expand("~/a"), Some(home.join("a")));
        assert_eq!(expand("plain/50%"), Some(PathBuf::from("plain/50%")));
    }
    #[test] fn only_what_is_there_and_parses() {
        let dir = std::env::temp_dir().join(format!("min-framelink-described-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); std::fs::create_dir_all(&dir).unwrap();
        let exe = std::env::current_exe().unwrap();
        let good = Described { version: 1, name: "A".into(), executable: exe.clone(), args: vec!["serve".into()], extensions: vec![".XYZ".into(), "abc".into()] };
        std::fs::write(dir.join("a.json"), serde_json::to_vec(&good).unwrap()).unwrap();
        std::fs::write(dir.join("b.json"), serde_json::to_vec(&Described { executable: "/nowhere/at/all".into(), ..good.clone() }).unwrap()).unwrap();
        std::fs::write(dir.join("c.json"), b"not json").unwrap();
        std::fs::write(dir.join("d.json"), serde_json::to_vec(&Described { version: 2, ..good.clone() }).unwrap()).unwrap();
        let found = installed_in(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].extensions, vec!["xyz", "abc"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
