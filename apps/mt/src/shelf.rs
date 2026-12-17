//! The presets there are: those that come with the application, and the person's own, each in a file of its own beside the
//! settings. A batch carries copies, so nothing here changes what a batch makes.
use mt_task::{delivery::{self, Codec, Delivery, Import}, task::Task};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, path::{Path, PathBuf}};

pub const ENDING: &str = "mtpreset";
#[derive(Default, Serialize, Deserialize)]
struct Marks { /// not listed
    #[serde(default)] hidden: BTreeSet<String>, /// FFmpeg settings somebody else wrote, which nobody has allowed yet
    #[serde(default)] held: BTreeSet<String> }
pub struct Shelf { pub list: Vec<Delivery>, dir: Option<PathBuf>, marks: Marks, /// only in a batch, not a preset (any more)
    loose: BTreeSet<String> }
pub enum Imported { Took(String), /// the same identity with other settings: replace it, or keep both?
    Ask(Box<Delivery>) }

fn built_in(id: &str) -> bool { id.starts_with("builtin-") }
/// An identity names a file, so a stranger's is looked at first.
fn plain(id: &str) -> bool { !id.is_empty() && id.len() <= 80 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') }
fn write(p: &Path, text: &str) -> Result<(), String> { let part = p.with_extension("part"); std::fs::write(&part, text).and_then(|_| std::fs::rename(&part, p)).map_err(|e| format!("The preset could not be saved: {e}.")) }

impl Shelf {
    pub fn open(dir: Option<PathBuf>) -> Shelf {
        let mut own: Vec<Delivery> = vec![]; let mut marks = Marks::default();
        if let Some(d) = &dir {
            for f in std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == ENDING)) { match std::fs::read_to_string(&f).map_err(|e| e.to_string()).and_then(|t| Delivery::from_json(&t)) { Ok(x) if plain(&x.id) && !built_in(&x.id) && !own.iter().any(|o| o.id == x.id) => own.push(x), Ok(_) => {} Err(e) => log::warn!("{}: {e}", f.display()) } }
            marks = std::fs::read_to_string(d.join("marks.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        }
        own.sort_by_key(|d| d.name.to_lowercase()); let mut list = Delivery::built_in(); list.extend(own); Shelf { list, dir, marks, loose: BTreeSet::new() }
    }
    fn keep_marks(&self) -> Result<(), String> { let Some(d) = &self.dir else { return Ok(()) }; std::fs::create_dir_all(d).map_err(|e| format!("The preset could not be saved: {e}."))?; write(&d.join("marks.json"), &serde_json::to_string_pretty(&self.marks).expect("plain data")) }
    pub fn place(&self, id: &str) -> Option<usize> { self.list.iter().position(|d| d.id == id) }
    /// Its person may change it and delete it.
    pub fn is_own(&self, id: &str) -> bool { !built_in(id) && !self.loose.contains(id) }
    pub fn is_listed(&self, id: &str) -> bool { !self.marks.hidden.contains(id) && !self.loose.contains(id) }
    pub fn any_hidden(&self) -> bool { self.list.iter().any(|d| self.marks.hidden.contains(&d.id)) }
    pub fn is_held(&self, d: &Delivery) -> bool { d.is_command() && self.marks.held.contains(&d.id) }
    pub fn allow(&mut self, id: &str) -> Result<(), String> { self.marks.held.remove(id); self.keep_marks() }
    pub fn hide(&mut self, id: &str) -> Result<(), String> { self.marks.hidden.insert(id.into()); self.keep_marks() }
    pub fn show_all(&mut self) -> Result<(), String> { self.marks.hidden.clear(); self.keep_marks() }
    /// What batches have and the shelf has not is listed while a batch has it.
    pub fn settle(&mut self, tasks: &[Task]) {
        let used: BTreeSet<&str> = tasks.iter().flat_map(|t| t.deliveries.iter().map(|d| d.id.as_str())).collect(); let gone: Vec<String> = self.loose.iter().filter(|l| !used.contains(l.as_str())).cloned().collect(); for g in gone { self.loose.remove(&g); self.list.retain(|d| d.id != g); }
        for d in tasks.iter().flat_map(|t| &t.deliveries) { if self.place(&d.id).is_none() { self.loose.insert(d.id.clone()); self.list.push(d.clone()); } }
    }
    /// Keep a preset: the person's own, new or changed.
    pub fn put(&mut self, d: &Delivery) -> Result<(), String> {
        d.check()?; if built_in(&d.id) || !plain(&d.id) { return Err("This preset comes with the application. Save it as a new one.".into()) }
        if let Some(dir) = &self.dir { std::fs::create_dir_all(dir).map_err(|e| format!("The preset could not be saved: {e}."))?; write(&dir.join(format!("{}.{ENDING}", d.id)), &d.to_json())?; }
        self.loose.remove(&d.id); match self.place(&d.id) { Some(k) => self.list[k] = d.clone(), None => self.list.push(d.clone()) } Ok(())
    }
    /// The same settings under another name and identity. What was not allowed stays so.
    pub fn another(&mut self, d: &Delivery, name: &str) -> Result<Delivery, String> { let n = Delivery { id: Delivery::new("x", d.encode.clone()).id, name: self.free_name(name), ..d.clone() }; if self.is_held(d) { self.marks.held.insert(n.id.clone()); self.keep_marks()?; } self.put(&n)?; Ok(n) }
    pub fn free_name(&self, name: &str) -> String { let taken = |n: &str| self.list.iter().any(|d| d.name == n); let mut s = name.to_string(); let mut n = 2; while taken(&s) { s = format!("{name} {n}"); n += 1; } s }
    pub fn delete(&mut self, id: &str) -> Result<(), String> { if !self.is_own(id) { return Ok(()) } if let Some(d) = &self.dir { std::fs::remove_file(d.join(format!("{id}.{ENDING}"))).map_err(|e| format!("The preset could not be deleted: {e}."))?; } self.list.retain(|d| d.id != id); Ok(()) }
    /// A preset somebody sent. One that FFmpeg runs is held until it was looked at and allowed.
    pub fn import(&mut self, text: &str, answer: Option<Import>) -> Result<Imported, String> {
        let mut new = Delivery::from_json(text)?; if !plain(&new.id) { new.id = Delivery::new("x", new.encode.clone()).id; }
        let known = self.list.contains(&new); let mut list = self.list.clone(); let Some(id) = delivery::import(&mut list, new.clone(), answer) else { return Ok(Imported::Ask(Box::new(new))) }; if known { return Ok(Imported::Took(id)) }
        let d = list.into_iter().find(|d| d.id == id).expect("just taken in"); if matches!(d.encode, Codec::Command { .. }) { self.marks.held.insert(id.clone()); self.keep_marks()?; } self.put(&d)?; Ok(Imported::Took(id))
    }
}

#[cfg(test)]
mod tests {
    use super::*; use mt_task::{delivery::Pad, task::Item};
    fn dir(n: &str) -> PathBuf { let d = std::env::temp_dir().join(format!("mt-shelf-{n}-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); d }
    fn cmd(id: &str, t: &str) -> Delivery { Delivery { id: id.into(), ..Delivery::new("Theirs", Codec::Command { lines: t.into(), extension: "mp4".into() }) } }
    #[test] fn own_presets_are_kept_and_those_of_the_application_are_not_touched() {
        let d = dir("own"); let mut s = Shelf::open(Some(d.clone())); let n = s.list.len(); let first = s.list[0].clone(); assert!(s.put(&first).is_err()); let mine = s.another(&first, &first.name).unwrap(); assert_eq!(mine.name, format!("{} 2", first.name)); s.hide(&first.id).unwrap();
        let mut s = Shelf::open(Some(d.clone())); assert_eq!((s.list.len(), &s.list[n]), (n + 1, &mine)); assert!(!s.is_listed(&first.id) && s.any_hidden() && s.is_own(&mine.id) && !s.is_own(&first.id)); s.show_all().unwrap(); assert!(s.is_listed(&first.id));
        let t = Task::new("", "", vec![Item::new("/a")], vec![mine.clone()], Pad::NONE); s.delete(&mine.id).unwrap(); s.settle(std::slice::from_ref(&t)); let k = s.place(&mine.id).unwrap(); assert!(!s.is_listed(&s.list[k].id)); s.settle(&[]); assert!(s.place(&mine.id).is_none()); assert_eq!(Shelf::open(Some(d.clone())).list.len(), n); let _ = std::fs::remove_dir_all(d);
    }
    #[test] fn what_somebody_else_wrote_waits_to_be_allowed() {
        let d = dir("held"); let mut s = Shelf::open(Some(d.clone())); let c = cmd("../../up", "-c:v libx264"); let Imported::Took(id) = s.import(&c.to_json(), None).unwrap() else { panic!() }; assert!(plain(&id)); let k = s.place(&id).unwrap(); assert!(s.is_held(&s.list[k].clone()));
        let copy = s.another(&s.list[k].clone(), "Mine").unwrap(); assert!(s.is_held(&copy), "a copy is no way around it"); let mut s = Shelf::open(Some(d.clone())); let x = s.list[s.place(&id).unwrap()].clone(); assert!(s.is_held(&x)); s.allow(&id).unwrap(); assert!(!s.is_held(&x));
        // the same identity with another command: asked about, and held again
        let y = cmd(&id, "-c:v libx265"); assert!(matches!(s.import(&y.to_json(), None).unwrap(), Imported::Ask(_))); s.import(&y.to_json(), Some(Import::Replace)).unwrap(); assert!(s.is_held(&y));
        let Imported::Took(h) = s.import(&Delivery::built_in()[2].to_json(), None).unwrap() else { panic!() }; assert_eq!(h, "builtin-h264"); assert!(s.import("{}", None).is_err()); let _ = std::fs::remove_dir_all(d);
    }
}
