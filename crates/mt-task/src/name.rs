//! File names. A repeat becomes `_v002`, then `_v003`; the first has no number (the owner, 2026-12-17). Names work on both
//! systems, whichever one makes the file.
use crate::Rate;

pub const DEFAULT_PATTERN: &str = "{name}_{delivery}";
pub const TOKENS: [&str; 6] = ["name", "delivery", "shape", "size", "rate", "date"];
/// Room for a version and the working name inside the 255 bytes a file name may have.
const LONGEST: usize = 200;

pub struct Values<'a> { pub name: &'a str, pub delivery: &'a str, pub width: u32, pub height: u32, pub rate: Rate, /// 2026-12-17
    pub date: &'a str }

/// The pattern's parts: `Ok` a token, `Err` plain text.
fn parts(pattern: &str) -> Vec<Result<&str, &str>> {
    let mut out = vec![]; let mut rest = pattern;
    while let Some(a) = rest.find('{') {
        let Some(len) = rest[a..].find('}') else { break };
        if a > 0 { out.push(Err(&rest[..a])); }
        out.push(Ok(&rest[a + 1..a + len])); rest = &rest[a + len + 1..];
    }
    if !rest.is_empty() { out.push(Err(rest)); }
    out
}
pub fn check_pattern(pattern: &str) -> Result<(), String> {
    let p = parts(pattern);
    for t in p.iter().flatten() { if !TOKENS.contains(t) { return Err(format!("{{{t}}} is not something a file name can be made from.")) } }
    if p.iter().flatten().next().is_none() { return Err("Every file would get the same name: the pattern needs {name}.".into()) }
    Ok(())
}
/// The name without its extension.
pub fn fill(pattern: &str, v: &Values) -> String {
    let mut s = String::new();
    for p in parts(pattern) {
        match p {
            Err(text) => s += text,
            Ok("name") => s += v.name, Ok("delivery") => s += v.delivery, Ok("date") => s += v.date,
            Ok("shape") => s += &crate::shape::label(v.width, v.height), Ok("size") => s += &format!("{}x{}", v.width, v.height),
            Ok("rate") => s += &rate_label(v.rate),
            Ok(_) => {}
        }
    }
    clean(&s)
}
/// 23976, 24, 2997: without a dot, which some programs take for the extension.
fn rate_label(r: Rate) -> String { if r.den == 1 { r.num.to_string() } else { let s = format!("{:.3}", r.as_f64()); s.trim_end_matches('0').trim_end_matches('.').replace('.', "") } }

/// Make a name that macOS and Windows both take.
pub fn clean(s: &str) -> String {
    let mut out: String = s.chars().map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '-' } else { c }).collect();
    while out.len() > LONGEST { out.pop(); }
    let mut out = out.trim_start().trim_end_matches(['.', ' ']).to_string();
    let stem = out.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let numbered = |p: &str| stem.strip_prefix(p).is_some_and(|r| r.len() == 1 && r != "0" && r.as_bytes()[0].is_ascii_digit());
    if ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") { out.insert(0, '_'); }
    // hidden on macOS, and a leading dot is how working files are named
    if out.starts_with('.') { out.insert(0, '_'); }
    if out.is_empty() { "untitled".into() } else { out }
}

/// The name to finish under, given the names in the folder. Upper and lower case are the same name, as on both systems' disks.
/// Between looking and renaming someone else may take it: the caller renames without replacing, and asks again if refused.
pub fn free<S: AsRef<str>>(base: &str, extension: &str, taken: &[S]) -> String {
    let (b, e) = (base.to_lowercase(), format!(".{}", extension.to_lowercase()));
    let (mut base_taken, mut highest) = (false, 1u32);
    for t in taken {
        let t = t.as_ref().to_lowercase();
        let Some(rest) = t.strip_suffix(&e).and_then(|t| t.strip_prefix(&b)) else { continue };
        if rest.is_empty() { base_taken = true; }
        else if let Some(n) = rest.strip_prefix("_v").filter(|n| (3..=6).contains(&n.len()) && n.bytes().all(|c| c.is_ascii_digit())) { highest = highest.max(n.parse().unwrap_or(1)); }
    }
    // without the plain name, `Spot_v003` is the output of another file, not a third version of `Spot`
    if base_taken { format!("{base}_v{:03}.{extension}", highest + 1) } else { format!("{base}.{extension}") }
}

/// What an output is called until it is whole.
pub fn working(output_id: &str, extension: &str) -> String { format!(".mt-{output_id}.part.{extension}") }
pub fn is_working(name: &str) -> bool { name.starts_with(".mt-") && name.contains(".part.") }

#[cfg(test)]
mod tests {
    use super::*;
    fn v<'a>(name: &'a str, delivery: &'a str) -> Values<'a> { Values { name, delivery, width: 1080, height: 1920, rate: Rate::new(24000, 1001), date: "2026-12-17" } }
    #[test] fn patterns_fill() {
        assert_eq!(fill(DEFAULT_PATTERN, &v("Spot_30", "Social 9x16")), "Spot_30_Social 9x16");
        assert_eq!(fill("{date} {name} {shape} {size} {rate}", &v("A", "x")), "2026-12-17 A 9x16 1080x1920 23976");
        assert!(check_pattern("{name}").is_ok()); assert!(check_pattern("master").is_err()); assert!(check_pattern("{name}_{isci}").unwrap_err().contains("{isci}"));
    }
    #[test] fn names_both_systems_take() {
        for (a, b) in [("A/B: cut?", "A-B- cut-"), ("con", "_con"), ("COM1.final", "_COM1.final"), ("COM10", "COM10"), ("Spot. . ", "Spot"), (".hidden", "_.hidden"), ("  ", "untitled"), ("Été 30", "Été 30")] { assert_eq!(clean(a), b); }
        let long = clean(&"é".repeat(300)); assert!(long.len() <= LONGEST && long.chars().all(|c| c == 'é'));
    }
    #[test] fn a_repeat_is_v002() {
        let none: [&str; 0] = [];
        assert_eq!(free("Spot", "mov", &none), "Spot.mov");
        assert_eq!(free("Spot", "mov", &["Spot.mov"]), "Spot_v002.mov");
        assert_eq!(free("Spot", "mov", &["spot.MOV", "SPOT_V002.mov"]), "Spot_v003.mov");
        assert_eq!(free("Spot", "mov", &["Spot.mov", "Spot_v007.mov"]), "Spot_v008.mov");
        assert_eq!(free("Spot", "mov", &["Spot.mp4", "Spot_30.mov", "Spot_v003.mov"]), "Spot.mov");
        assert_eq!(free("Spot", "mov", &["Spot.mov", "Spot_v2.mov", "Spot_vfinal.mov", "Spot_v99999999999.mov"]), "Spot_v002.mov");
        // an editor's own version is part of the name and is not counted up
        assert_eq!(free("Spot_v003", "mov", &["Spot_v003.mov"]), "Spot_v003_v002.mov");
    }
    #[test] fn working_names_are_known_again() { let w = working("ab12", "mov"); assert!(is_working(&w) && w.ends_with(".mov")); assert!(!is_working("Spot.mov")); }
}
