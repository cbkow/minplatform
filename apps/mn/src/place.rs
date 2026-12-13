//! A link to a place in the open collection (canon row 646): a note, or a block of a note.
//! `minnotes:note/<note>` names a note; `minnotes:note/<note>/<block>?t=<words>` a block in it, with the first words of
//! the block's text for the day the block is gone: the same words are then looked for in the note. A block keeps its
//! identity when it is moved, so the address holds where the block goes.

use mn_doc::{BlockId, Doc};

pub const LINK: &str = "minnotes:note/";
const WORDS: usize = 48;

fn enc(s: &str) -> String { let mut o = String::new(); for b in s.bytes() { if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { o.push(b as char) } else { o.push_str(&format!("%{b:02X}")) } } o }
fn dec(s: &str) -> String { let b = s.as_bytes(); let (mut o, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() { match (b[i], s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) { (b'%', Some(v)) => { o.push(v); i += 3; } (c, _) => { o.push(c); i += 1; } } }
    String::from_utf8_lossy(&o).into_owned() }

/// A link to a file kept beside the collection (canon row 651): `minnotes:file/<path>`, the path from the collection's
/// own folder, so the link holds when the folder is moved. It names nothing outside that folder.
pub const FILE: &str = "minnotes:file/";
#[cfg(test)]
pub fn file_link(rel: &str) -> String { format!("{FILE}{}", rel.split('/').map(enc).collect::<Vec<_>>().join("/")) }
/// The file such an address names, under `folder`: none for an address that would leave it.
pub fn file(u: &str, folder: &std::path::Path) -> Option<std::path::PathBuf> {
    let rest = u.strip_prefix(FILE)?; let rest = rest.split(['?', '#']).next().unwrap_or(rest); let mut p = folder.to_path_buf(); let mut any = false;
    for part in rest.split('/') { let part = dec(part); if part.is_empty() || part == "." || part == ".." || part.contains(['/', '\\', ':']) { return None } p.push(part); any = true; }
    any.then_some(p)
}

/// The first words of a block's text, as an address carries them.
pub fn words(text: &str) -> String { let t = text.split_whitespace().collect::<Vec<_>>().join(" "); let mut end = t.len().min(WORDS); while !t.is_char_boundary(end) { end -= 1; } t[..end].to_string() }

pub fn make(note: BlockId, block: Option<(BlockId, &str)>) -> String {
    match block { None => format!("{LINK}{note}"), Some((b, text)) => { let w = words(text); if w.is_empty() { format!("{LINK}{note}/{b}") } else { format!("{LINK}{note}/{b}?t={}", enc(&w)) } } }
}

/// The note, the block and the words an address names.
pub fn parse(u: &str) -> Option<(BlockId, Option<BlockId>, String)> {
    let rest = u.strip_prefix(LINK)?; let (path, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (note, block) = path.split_once('/').unwrap_or((path, ""));
    let words = query.split('&').find_map(|p| p.strip_prefix("t=")).map(dec).unwrap_or_default();
    Some((BlockId::parse(note)?, BlockId::parse(block), words))
}

/// The block an address means in its note as the note is now: the block itself, else the first text block that
/// holds the address's words (`true`: found by its words).
pub fn find(doc: &Doc, block: Option<BlockId>, words: &str) -> Option<(BlockId, bool)> {
    if let Some(b) = block.filter(|b| doc.get(*b).is_some()) { return Some((b, false)) }
    let want = words.to_lowercase(); if want.is_empty() { return None }
    doc.walk().iter().find(|b| b.kind.is_text() && b.text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().contains(&want)).map(|b| (b.id, true))
}

#[cfg(test)]
mod tests {
    use super::*; use mn_doc::Kind;
    #[test]
    fn a_file_address_stays_inside_the_collections_folder() {
        let base = std::path::Path::new("/jobs/one");
        let u = file_link("Decks/Brief v2/slides/03.html"); assert_eq!(u, "minnotes:file/Decks/Brief%20v2/slides/03.html");
        assert_eq!(file(&u, base), Some(base.join("Decks").join("Brief v2").join("slides").join("03.html")));
        for bad in ["minnotes:file/../x", "minnotes:file/a/%2E%2E/x", "minnotes:file//etc/passwd", "minnotes:file/", "minnotes:file/a%2Fb", "minnotes:note/x"] { assert_eq!(file(bad, base), None, "{bad}"); }
    }
    #[test]
    fn an_address_names_a_note_a_block_and_its_words_and_finds_the_block_again() {
        let (note, block) = (BlockId::new(), BlockId::new());
        assert_eq!(parse(&make(note, None)), Some((note, None, String::new())));
        let u = make(note, Some((block, "Lower  third: 50% & more \u{2014} caf\u{e9}"))); assert!(u.starts_with(LINK) && !u.contains(' '), "{u}");
        assert_eq!(parse(&u), Some((note, Some(block), "Lower third: 50% & more \u{2014} caf\u{e9}".to_string())));
        assert_eq!(parse("minnotes:guide/editing"), None); assert_eq!(parse("minnotes:note/nothing"), None);
        assert_eq!(words(&"\u{e9}".repeat(40)).chars().count(), 24);
        // the block itself while it is there, wherever it stands; its words once it is gone; nothing when neither is
        let mut d = Doc::new(); let other = BlockId::new();
        d.insert(None, 0, other, Kind::Paragraph, "Something else").unwrap(); d.insert(None, 1, block, Kind::Paragraph, "The LOWER third:  50% & more").unwrap();
        assert_eq!(find(&d, Some(block), "no such words"), Some((block, false)));
        assert_eq!(find(&d, Some(BlockId::new()), "lower third: 50%"), Some((block, true)));
        assert_eq!(find(&d, Some(BlockId::new()), "no such words"), None); assert_eq!(find(&d, None, ""), None);
    }
}
