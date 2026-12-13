//! Work done without a window, for a script or an assistant's skill (canon row 647):
//!   minNotes --job-import <collection.mnd> <file> [<file> ...] [--job-first | --job-summary] [--job-out <list.json>]
//!   minNotes --job-list <collection.mnd> [--job-out <list.json>]
//! `--job-import` makes the collection when it is not there, imports each file as File > Import does (a note named
//! after the file, light paper for a document made for white paper, pictures kept beside the collection) and lists
//! the notes it made; `--job-list` lists every note. The list is JSON, to the file named or to standard output: each
//! note with its blocks in reading order, each block with its text and its address (`place`), so that what is
//! written about the notes can point into them. A table is listed by its rows, a row's cells joined by " | ".

use mn_doc::{BlockId, Doc, Kind};
use mn_store::{Collection, DocKind};
use std::path::{Path, PathBuf};

fn text_under(doc: &Doc, id: BlockId, out: &mut Vec<String>) {
    let Some(b) = doc.get(id) else { return };
    match &b.kind { Kind::Media { .. } => out.push("[picture]".into()), k if k.is_text() => { let t = b.text.split_whitespace().collect::<Vec<_>>().join(" "); if !t.is_empty() { out.push(t) } } _ => {} }
    for c in &b.children { text_under(doc, *c, out); }
}
fn media_kind(descriptor: &str) -> &'static str {
    match serde_json::from_str::<serde_json::Value>(descriptor).ok().and_then(|v| v.get("kind").and_then(|k| k.as_str()).map(str::to_string)).as_deref() { Some("pdf") => "pdf", Some("video") => "video", Some("file") => "file", Some("audio") => "audio", _ => "picture" }
}
fn list(doc: &Doc, note: BlockId, parent: Option<BlockId>, out: &mut Vec<serde_json::Value>) {
    for id in doc.children(parent).to_vec() {
        let Some(b) = doc.get(id) else { continue };
        let mut row = |kind: &str, text: String, extra: Option<(&str, serde_json::Value)>| {
            let mut v = serde_json::json!({ "id": id.to_string(), "kind": kind, "text": text, "link": crate::place::make(note, Some((id, &text))) });
            if let Some((k, x)) = extra { v[k] = x; } out.push(v) };
        let plain = || b.text.split_whitespace().collect::<Vec<_>>().join(" ");
        match &b.kind {
            Kind::Heading { level } => row("heading", plain(), Some(("level", (*level).into()))),
            Kind::Paragraph => if !b.text.trim().is_empty() { row("paragraph", plain(), None) },
            Kind::Quote => row("quote", plain(), None), Kind::Code { .. } => row("code", b.text.clone(), None),
            Kind::Bullet { depth } | Kind::Numbered { depth } => row("item", plain(), Some(("depth", (*depth).into()))),
            Kind::Task { depth, state } => row(match state { 2 => "task-done", 1 => "task-doing", _ => "task" }, plain(), Some(("depth", (*depth).into()))),
            Kind::Media { descriptor } => row(media_kind(descriptor), String::new(), None),
            Kind::Row { .. } => { let cells: Vec<String> = b.children.iter().map(|c| { let mut t = vec![]; text_under(doc, *c, &mut t); t.join(" ") }).collect();
                let n = doc.get(b.parent.unwrap_or(id)).map(|t| t.children.iter().position(|r| *r == id).unwrap_or(0) + 1).unwrap_or(0);
                if cells.iter().any(|c| !c.is_empty()) { row("row", cells.join(" | "), Some(("row", n.into()))) } }
            Kind::Divider => {}
            _ => list(doc, note, Some(id), out),   // a table, columns, a column: what is inside
        }
    }
}

pub fn listed(col: &Collection, notes: &[(BlockId, Option<(PathBuf, usize)>)]) -> Result<Vec<serde_json::Value>, String> {
    let mut out = vec![];
    for (id, from) in notes {
        let Some(e) = col.entry(*id).map_err(|e| e.to_string())? else { continue }; if !e.kind.has_doc() { continue }
        let doc = col.load_note(*id).map_err(|e| e.to_string())?; let mut blocks = vec![]; list(&doc, *id, None, &mut blocks);
        let kind = match e.kind { DocKind::Summary => "summary", DocKind::Page => "page", DocKind::Pdf => "pdf", _ => "note" };
        let mut v = serde_json::json!({ "id": id.to_string(), "title": e.title, "kind": kind, "link": crate::place::make(*id, None), "blocks": blocks });
        if let Some((p, lost)) = from { v["from"] = p.to_string_lossy().into_owned().into(); v["pictures_not_found"] = (*lost).into(); }
        out.push(v);
    }
    Ok(out)
}
pub fn every_note(col: &Collection, parent: Option<BlockId>, out: &mut Vec<(BlockId, Option<(PathBuf, usize)>)>) -> Result<(), String> {
    for e in col.list(parent).map_err(|e| e.to_string())? { match e.kind { DocKind::Note | DocKind::Page | DocKind::Summary | DocKind::Pdf => out.push((e.id, None)), DocKind::Folder => every_note(col, Some(e.id), out)?, _ => {} } }
    Ok(())
}

/// The files become notes of the collection at `path` (made when it is not there); what was made, in the files' order.
pub fn import(path: &Path, files: &[PathBuf]) -> Result<(Collection, Vec<(BlockId, Option<(PathBuf, usize)>)>, Vec<String>), String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) { std::fs::create_dir_all(dir).map_err(|e| e.to_string())?; }
    let mut col = Collection::open(path).map_err(|e| e.to_string())?;
    // nothing is waiting to be saved here: a picture goes straight to the folder the collection keeps its media in
    let base = path.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let places = crate::media::Places::at(Some(base.clone())).staged_in(base.join(crate::media::SIDE));
    let (made, failed) = import_into(&mut col, &places, None, files)?;
    Ok((col, made, failed))
}
/// These files become entries of a collection, under `parent`, as File > Import makes them: what was made, and what could not be read.
#[allow(clippy::type_complexity)]
pub fn import_into(col: &mut Collection, places: &crate::media::Places, parent: Option<BlockId>, files: &[PathBuf]) -> Result<(Vec<(BlockId, Option<(PathBuf, usize)>)>, Vec<String>), String> {
    let (mut made, mut failed) = (vec![], vec![]);
    for f in files {
        match crate::import::read(f, places) {
            Err(e) => failed.push(format!("{}: {e}", f.display())),
            Ok(mut done) => {
                if done.big.is_some() { crate::import::cut(&mut done.clip); failed.push(format!("{}: a very large table was cut to its first rows", f.display())); }
                let doc = crate::import::doc_of(&done.clip);
                // a document whose first lines link to a deck's own page is that deck's words: its entry is a page, shown as the deck (row 653)
                let page = doc.children(None).iter().take(4).any(|b| doc.get(*b).is_some_and(|b| b.spans.as_slice().iter().any(|sp| matches!(&sp.mark, mn_doc::Mark::Link(u) if u.starts_with(crate::place::FILE) && u.ends_with("/index.html")))));
                let id = col.create(parent, if done.pdf { DocKind::Pdf } else if page { DocKind::Page } else { DocKind::Note }, &done.title).and_then(|id| col.save_note(id, &doc).map(|_| id)).map_err(|e| e.to_string())?;
                if done.light { let _ = col.set_paper(id, "light"); }
                made.push((id, Some((f.clone(), done.lost))));
            }
        }
    }
    Ok((made, failed))
}
/// What was made becomes a summary (row 654) at the head of the collection's list, in the order made.
pub fn head_as_summary(col: &Collection, made: &[(BlockId, Option<(PathBuf, usize)>)], summary: bool) -> Result<(), String> {
    if summary { for m in made { col.set_kind(m.0, DocKind::Summary).map_err(|e| e.to_string())?; } }
    let ids: Vec<BlockId> = made.iter().map(|m| m.0).collect();
    if let Some(head) = col.list(None).map_err(|e| e.to_string())?.into_iter().map(|e| e.id).find(|id| !ids.contains(id)) { for id in &ids { col.move_entry(*id, None, Some(head)).map_err(|e| e.to_string())?; } }
    Ok(())
}

/// The command line's job, when it names one: `Some(exit code)`.
pub fn run(args: &[String]) -> Option<i32> {
    let at = |k: &str| args.iter().position(|a| a == k);
    let out = at("--job-out").and_then(|i| args.get(i + 1)).map(PathBuf::from);
    let rest = |i: usize| -> Vec<PathBuf> { args[i + 1..].iter().take_while(|a| !a.starts_with("--")).map(PathBuf::from).collect() };
    let (path, result) = if let Some(i) = at("--job-import") {
        let mut v = rest(i); if v.len() < 2 { eprintln!("--job-import <collection.mnd> <file> [<file> ...]"); return Some(2) } let path = v.remove(0);
        // `--job-summary`: what is made is a summary (row 654), and heads the list as with `--job-first`
        let summary = at("--job-summary").is_some(); let first = summary || at("--job-first").is_some();
        let r = import(&path, &v).and_then(|(col, made, failed)| {
            // `--job-first`: what was made goes to the head of the collection's list, in the files' order (a summary above what it sums up)
            if first { head_as_summary(&col, &made, summary)?; }
            Ok((listed(&col, &made)?, failed)) }); (path, r)
    } else if let Some(i) = at("--job-list") {
        let Some(path) = rest(i).into_iter().next() else { eprintln!("--job-list <collection.mnd>"); return Some(2) };
        if !path.is_file() { eprintln!("{}: there is no such collection", path.display()); return Some(1) }
        let r = Collection::open(&path).map_err(|e| e.to_string()).and_then(|col| { let mut all = vec![]; every_note(&col, None, &mut all)?; Ok((listed(&col, &all)?, vec![])) }); (path, r)
    } else { return None };
    match result {
        Err(e) => { eprintln!("{}: {e}", path.display()); Some(1) }
        Ok((notes, failed)) => {
            let full = std::fs::canonicalize(&path).unwrap_or(path);
            let text = serde_json::to_string_pretty(&serde_json::json!({ "collection": full.to_string_lossy(), "notes": notes, "not_imported": failed })).unwrap_or_default();
            match out { Some(o) => if let Err(e) = std::fs::write(&o, text) { eprintln!("{}: {e}", o.display()); return Some(1) }, None => println!("{text}") }
            Some(0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_file_imported_first_heads_the_collection() {
        let d = std::env::temp_dir().join(format!("mn-job-first-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Brief.md"), "# Brief\n").unwrap(); std::fs::write(d.join("Tracker.md"), "# Tracker\n").unwrap(); std::fs::write(d.join("Summary.md"), "# Summary\n").unwrap();
        let (col, s) = (d.join("Job.mnd"), |n: &str| d.join(n).to_string_lossy().into_owned());
        assert_eq!(run(&["--job-import".into(), s("Job.mnd"), s("Brief.md"), s("Tracker.md"), "--job-out".into(), s("a.json")]), Some(0));
        assert_eq!(run(&["--job-import".into(), s("Job.mnd"), s("Summary.md"), "--job-first".into(), "--job-out".into(), s("b.json")]), Some(0));
        let titles: Vec<String> = Collection::open(&col).unwrap().list(None).unwrap().into_iter().map(|e| e.title).collect();
        assert_eq!(titles, ["Summary", "Brief", "Tracker"]);
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn files_become_notes_of_a_new_collection_and_are_listed_with_addresses_that_find_their_blocks() {
        let d = std::env::temp_dir().join(format!("mn-job-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("Brief.md"), "# Asks\n\nA lower third for every speaker.\n\n- one\n- two\n\n| Name | Length |\n|---|---|\n| Hero | :30 |\n").unwrap();
        std::fs::write(d.join("list.csv"), "Spot,Status\nTeaser,WIP\n").unwrap();
        let png = min_image::write::png_rgba8_bytes(&[200u8; 4 * 40 * 20], 40, 20).unwrap(); std::fs::write(d.join("still.png"), &png).unwrap();
        std::fs::write(d.join("Pictured.md"), "Before\n\n![a still](still.png)\n").unwrap();
        let col = d.join("job").join("Job.mnd");
        let (c, made, failed) = import(&col, &[d.join("Brief.md"), d.join("list.csv"), d.join("nothing.mov")]).unwrap();
        assert_eq!((made.len(), failed.len()), (2, 1), "{failed:?}"); assert!(col.is_file());
        let notes = listed(&c, &made).unwrap(); assert_eq!(notes[0]["title"], "Brief"); assert_eq!(notes[1]["title"], "list");
        let b = notes[0]["blocks"].as_array().unwrap(); let kinds: Vec<&str> = b.iter().map(|x| x["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["heading", "paragraph", "item", "item", "row", "row"], "{b:?}"); assert_eq!(b[5]["text"], "Hero | :30"); assert_eq!(b[5]["row"], 2);
        // an address of the list leads to its block in the note as it is stored
        let (note, block, words) = crate::place::parse(b[1]["link"].as_str().unwrap()).unwrap(); assert_eq!(note, made[0].0); assert_eq!(words, "A lower third for every speaker.");
        let doc = c.load_note(note).unwrap(); assert_eq!(crate::place::find(&doc, block, &words).map(|f| doc.get(f.0).unwrap().text.clone()).as_deref(), Some("A lower third for every speaker."));
        // a note written about them, with such an address in it, keeps the address as a link when it is imported
        std::fs::write(d.join("Summary.md"), format!("See [the ask]({}).\n", b[1]["link"].as_str().unwrap())).unwrap();
        let (c2, made2, _) = import(&col, &[d.join("Summary.md")]).unwrap(); let s = c2.load_note(made2[0].0).unwrap();
        assert!(s.walk().iter().any(|x| x.spans.as_slice().iter().any(|sp| matches!(&sp.mark, mn_doc::Mark::Link(u) if u == b[1]["link"].as_str().unwrap()))), "the link is kept");
        let mut all = vec![]; every_note(&c2, None, &mut all).unwrap(); assert_eq!(all.len(), 3);
        // a picture of an imported file is kept in the collection's media folder, where the window looks for it
        let (c3, made3, _) = import(&col, &[d.join("Pictured.md")]).unwrap(); let l = listed(&c3, &made3).unwrap();
        assert_eq!(l[0]["pictures_not_found"], 0); assert_eq!(l[0]["blocks"][1]["kind"], "picture");
        assert!(std::fs::read_dir(d.join("job").join(crate::media::SIDE)).unwrap().count() >= 1);
        let _ = std::fs::remove_dir_all(&d);
    }
}
