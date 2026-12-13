//! THE DECK VIEW (canon rows 652, 653): a deck written as HTML beside the collection (`tools/deck-html`), shown live -
//! its pictures moving, its text selectable - in the PAGE's place: a deck is an entry of the collection as a note is
//! (`DocKind::Page`), and the sidebar and the note beside the page stay where they are. With what a PDF's view has: a
//! strip of small slides at the left, zoom, the keys that go through the slides, find.
//!
//! The page is the SYSTEM's own web view (`min-webview`): a view of the system's above our surface, so nothing of
//! ours is drawn over it - the head and the strip are ours and lie beside it, and the view is hidden while a dialog
//! or a menu of ours is open. A script of ours in the page (`CONTROL`) sizes the slides, goes to one, and tells which
//! one is in view.
//!
//! Which files are a deck's is told by their place: a folder with `deck.json` and `index.html`, its slides in
//! `slides/NN.html`, their pictures in `stills/NN.jpg`. `deck.json` (the converter's report) gives the slides' size,
//! their pictures and their words - what the strip shows and what find reads.

use kurbo::{Affine, Rect};
use min_ui::{action_button::{ActionButton, Response}, fonts::{Family, Fonts}, paint::color, scrollbar::ScrollBar, Event};
use min_theme::tokens as t;
use std::path::{Path, PathBuf};
use std::time::Instant;

const HEAD: f64 = 36.0;
/// The strip of small slides: its width, the room beside a small slide, the room under one for its number.
const STRIP: f64 = 148.0; const SIDE: f64 = 14.0; const UNDER: f64 = 20.0;

pub enum Out { None, Redraw, Browser, Web(String) }

/// The slide a link to a deck's file names: 1 for the deck's own page, N for `slides/NN.html` (or `stills/NN.*`).
pub fn slide_of(address: &str) -> Option<usize> {
    let a = address.split(['?', '#']).next().unwrap_or(address); let mut parts = a.rsplit('/'); let (file, dir) = (parts.next()?, parts.next().unwrap_or(""));
    if file == "index.html" { return Some(1) }
    let (stem, ext) = file.rsplit_once('.')?;
    if !((dir == "slides" && ext == "html") || (dir == "stills" && matches!(ext, "jpg" | "jpeg" | "png"))) { return None }
    stem.parse::<usize>().ok().filter(|n| *n >= 1)
}
/// The deck a file belongs to, and the slide it is: the file is a deck's `index.html`, one of its `slides/NN.html`,
/// or one of its `stills/NN.*` - and the folder is a deck's (it has the report and the page).
pub fn of(file: &Path) -> Option<(PathBuf, usize)> {
    let n = slide_of(&file.to_string_lossy().replace('\\', "/"))?;
    let deck = if file.file_name().is_some_and(|f| f == "index.html") { file.parent()? } else { file.parent()?.parent()? };
    (deck.join("deck.json").is_file() && deck.join("index.html").is_file()).then(|| (deck.join("index.html"), n))
}

/// Our script in the deck's page, run once it is loaded: the slides' width (to the view's width, a whole slide in the
/// view, or a width of its own), the way to a slide, and the slide in view told as it changes.
/// Our script in every frame of the page: a slide (a frame of the deck's page) takes its size from the page as a SCALE
/// of its own document (not a zoom: under one WebKit holds small text to a least size). A slide drawn large and scaled down by its frame, as the page is written for a browser, has
/// its moving pictures stopped by WebKit in a narrow view: it reckons what is in view by the frame's place before the
/// scaling, and holds a picture it takes to be out of sight (found 2026-12-13).
const FRAME: &str = r#"if (window.top !== window) { window.addEventListener('message', function(e){ if (e.data && typeof e.data.__deckZoom === 'number') { var r = document.documentElement; r.style.transformOrigin = '0 0'; r.style.transform = 'scale(' + e.data.__deckZoom + ')'; r.style.overflow = 'hidden'; } }); }"#;
const CONTROL: &str = r#"(function(){ if (window.__deck) return; var SW=__W__, SH=__H__, m=document.querySelector('main'); if (!m) return;
 var fr=[].slice.call(document.querySelectorAll('.s iframe')), d={mode:'width',px:0,cur:0}, tell=function(s){ if (window.__minTell) window.__minTell(s); };
 d.apply=function(){ var vw=document.documentElement.clientWidth, vh=window.innerHeight;
  var px = d.mode==='width' ? vw : d.mode==='whole' ? Math.max(120, Math.min(vw, Math.floor((vh-2)*SW/SH))) : d.px; d.px=px;
  m.style.width=px+'px'; fr.forEach(function(f){ f.style.scale='none'; f.style.width=px+'px'; f.style.height=Math.round(px*SH/SW)+'px'; d.size(f); });
  var o = px>vw+1 ? 'auto' : 'hidden'; document.documentElement.style.overflowX=o; document.body.style.overflowX=o; tell('zoom:'+Math.round(px/SW*100)); };
 d.size=function(f){ try { f.contentWindow.postMessage({__deckZoom: d.px/SW}, '*'); } catch (x) {} }; fr.forEach(function(f){ f.addEventListener('load', function(){ d.size(f); }); });
 d.go=function(n){ var e=document.getElementById('s'+n); if (e) e.scrollIntoView(); };
 d.set=function(mode,f){ var keep=d.cur||1; if (mode==='by') { d.mode='px'; d.px=Math.max(160, Math.min(SW*4, d.px*f)); } else d.mode=mode; d.apply(); d.go(keep); };
 d.see=function(){ var edge=window.innerHeight*0.3, all=document.querySelectorAll('.s'), best=all.length||1; for (var i=0;i<all.length;i++) { if (all[i].getBoundingClientRect().bottom>edge) { best=i+1; break; } } if (best!==d.cur) { d.cur=best; tell('slide:'+best); } };
 window.addEventListener('scroll', d.see, {passive:true}); window.addEventListener('resize', function(){ if (d.mode!=='px') d.apply(); d.see(); });
 document.querySelectorAll('.s').forEach(function(e){ e.style.marginBottom='2px'; }); window.__deck=d; d.apply(); setTimeout(d.see, 300); })();"#;

struct Slide { still: PathBuf, words: String, /// its picture as the note's pictures are asked for, made at the first look
    record: Option<String> }
struct Find { field: min_ui::TextField, query: String, hits: Vec<usize>, at: usize }
#[derive(Clone, Copy, PartialEq)] pub enum Zoom { Width, Whole, By(f64) }

pub struct Deck { pub page: PathBuf, pub name: String, slides: Vec<Slide>, size: (f64, f64), /// the slide in view (from 1)
    pub at: usize, web: Option<min_webview::Web>, /// why there is no page (the files are gone, no web view on this system)
    pub why: Option<String>, browser: ActionButton, pub area: Rect, s: f64, shown: bool, ready: bool, percent: u32, bar: ScrollBar, find: Option<Find>, follow: bool }

impl Deck {
    pub fn open(window: &min_webview::Win, area: Rect, s: f64, page: PathBuf, slide: usize, data: PathBuf, wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Deck {
        let folder = page.parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let report: serde_json::Value = std::fs::read(folder.join("deck.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let slides: Vec<Slide> = report.get("slides").and_then(|v| v.as_array()).map(|a| a.iter().map(|sl| Slide {
            still: folder.join(sl.get("still").and_then(|v| v.as_str()).unwrap_or("")),
            words: sl.get("text").and_then(|v| v.as_array()).map(|ts| ts.iter().filter_map(|x| x.get("text").and_then(|v| v.as_str())).collect::<Vec<_>>().join("\n")).unwrap_or_default().to_lowercase(), record: None }).collect()).unwrap_or_default();
        let dim = |k: &str, d: f64| report.get("size").and_then(|v| v.get(k)).and_then(|v| v.as_f64()).filter(|x| *x > 0.0).unwrap_or(d);
        let mut browser = ActionButton::new("arrow-square-out", "Open in Browser").size_s(); browser.icon_size = Some(t::ICON_SIZE_SMALL);
        let mut d = Deck { page, name, slides, size: (dim("width", 1920.0), dim("height", 1080.0)), at: slide.max(1), web: None, why: None, browser, area, s, shown: true, ready: false, percent: 0, bar: ScrollBar::default(), find: None, follow: true };
        d.place(area, s, false);
        if !d.page.is_file() { d.why = Some("its files were not found beside this collection".into()); return d }
        let o = min_webview::Options { name: "minnotes", host: "minnotes.deck", web: false, data, script: FRAME };
        match min_webview::create(window, d.body(), s, &d.page, &o, wake) { Ok(w) => d.web = Some(w), Err(e) => d.why = Some(e) }
        d
    }
    fn head(&self) -> Rect { Rect::new(self.area.x0, self.area.y0, self.area.x1, self.area.y0 + HEAD * self.s) }
    fn strip(&self) -> Rect { let w = if self.slides.len() > 1 && self.area.width() > 3.0 * STRIP * self.s { STRIP * self.s } else { 0.0 }; Rect::new(self.area.x0, self.area.y0 + HEAD * self.s, self.area.x0 + w, self.area.y1) }
    fn body(&self) -> Rect { Rect::new(self.strip().x1, self.area.y0 + HEAD * self.s, self.area.x1, self.area.y1) }
    pub fn hit(&self, x: f64, y: f64) -> bool { self.area.contains(kurbo::Point::new(x, y)) }
    pub fn animating(&self, now: Instant) -> bool { self.browser.animating(now) || self.bar.animating(now) }
    pub fn finding(&self) -> bool { self.find.as_ref().is_some_and(|f| f.field.focused) }

    /// The view takes its place; `covered`: something of ours is open over it, and the page is hidden meanwhile.
    pub fn place(&mut self, area: Rect, s: f64, covered: bool) {
        self.area = area; self.s = s; let b = 24.0 * s; let y = area.y0 + (HEAD * s - b) / 2.0;
        self.browser.rect = Rect::new(area.x1 - b - 8.0 * s, y, area.x1 - 8.0 * s, y + b);
        if let Some(f) = self.find.as_mut() { let w = (220.0 * s).min((area.width() - 200.0 * s).max(60.0 * s)); f.field.rect = Rect::new(self.browser.rect.x0 - 8.0 * s - w, y, self.browser.rect.x0 - 8.0 * s, y + b); }
        let body = self.body();
        if let Some(w) = self.web.as_ref() { w.set_rect(body, s); if self.shown == covered { self.shown = !covered; w.set_visible(!covered); } }
    }
    fn run(&self, js: &str) { if let (Some(w), true) = (self.web.as_ref(), self.ready) { w.eval(js); } }
    /// The slide is brought to the top of the view.
    pub fn show(&mut self, slide: usize) { self.at = slide.clamp(1, self.slides.len().max(1)); self.follow = true; self.run(&format!("(function(n){{var e=document.getElementById('s'+n);if(e)e.scrollIntoView();}})({})", self.at)); }
    pub fn zoom(&mut self, z: Zoom) { match z { Zoom::Width => self.run("window.__deck&&window.__deck.set('width')"), Zoom::Whole => self.run("window.__deck&&window.__deck.set('whole')"), Zoom::By(f) => self.run(&format!("window.__deck&&window.__deck.set('by',{f})")) } }
    /// A key that goes through the slides (pressed while the keys are our window's; in the page they are the page's).
    pub fn key(&mut self, k: &str) -> bool {
        let n = self.slides.len().max(1);
        let to = match k { "Down" | "Right" | "PageDown" | "Space" => (self.at + 1).min(n), "Up" | "Left" | "PageUp" => self.at.saturating_sub(1).max(1), "Home" => 1, "End" => n, _ => return false };
        self.show(to); true
    }

    /// What the page told since the last look.
    pub fn told(&mut self) -> Vec<Out> {
        let Some(w) = self.web.as_ref() else { return vec![] }; let msgs: Vec<String> = w.msgs.borrow_mut().drain(..).collect(); let mut out = vec![];
        for m in msgs {
            if m == "key:Escape" { if self.find.take().is_some() { out.push(Out::Redraw) } }
            else if m == "load:finished" { self.ready = true; self.run(&CONTROL.replace("__W__", &self.size.0.to_string()).replace("__H__", &self.size.1.to_string())); let at = self.at; self.show(at); out.push(Out::Redraw) }
            else if let Some(n) = m.strip_prefix("slide:").and_then(|n| n.parse::<usize>().ok()) { if n != self.at { self.at = n; self.follow = true; out.push(Out::Redraw) } }
            else if let Some(p) = m.strip_prefix("zoom:").and_then(|p| p.parse::<u32>().ok()) { self.percent = p; out.push(Out::Redraw) }
            else if let Some(u) = m.strip_prefix("open:") { if min_webview::outward(u) { out.push(Out::Web(u.to_string())) } }
        }
        out
    }
    /// The keys go back to our window (the pointer is on our controls, or the view is being left).
    pub fn keys_back(&self) { if let Some(w) = self.web.as_ref() { w.focus_parent(); } }

    // ── find: through the slides' words as the converter read them; the slide is shown, its small picture marked ──
    pub fn find_open(&mut self, fonts: &mut Fonts) {
        self.keys_back();
        match self.find.as_mut() { Some(f) => { f.field.focused = true; f.field.select_all(fonts); }
            None => { let mut field = min_ui::TextField::new(Family::Sans, 12.0); field.placeholder = "Find in this deck\u{2026}".into(); field.set_text_end("", fonts); field.focused = true; self.find = Some(Find { field, query: String::new(), hits: vec![], at: 0 }); } }
        let (a, s) = (self.area, self.s); self.place(a, s, !self.shown);
    }
    pub fn find_close(&mut self) -> bool { self.find.take().is_some() }
    pub fn find_step(&mut self, forward: bool) { let Some(f) = self.find.as_mut() else { return }; if f.hits.is_empty() { return } let n = f.hits.len(); f.at = if forward { (f.at + 1) % n } else { (f.at + n - 1) % n }; let to = f.hits[f.at]; self.show(to); }
    pub fn find_key(&mut self, k: &min_ui::KeyEvent, fonts: &mut Fonts) {
        let Some(f) = self.find.as_mut() else { return };
        if matches!(k.key, min_ui::Key::Named(min_ui::Named::Enter)) { self.find_step(!k.shift); return }
        f.field.key(k, fonts); let q = f.field.text().trim().to_lowercase(); if q == f.query { return }
        f.query = q.clone(); f.hits = if q.is_empty() { vec![] } else { self.slides.iter().enumerate().filter(|(_, sl)| sl.words.contains(&q)).map(|(i, _)| i + 1).collect() };
        // the first slide with the words from the one in view on
        f.at = f.hits.iter().position(|n| *n >= self.at).unwrap_or(0);
        if let Some(to) = f.hits.get(f.at).copied() { self.show(to); }
    }

    /// A small slide's place in the strip (window px), by its number from 1.
    fn small(&self, n: usize) -> Rect {
        let (st, s) = (self.strip(), self.s); let w = st.width() - 2.0 * SIDE * s; let h = w * self.size.1 / self.size.0; let y = st.y0 + SIDE * s - self.bar.offset + (n - 1) as f64 * (h + UNDER * s);
        Rect::new(st.x0 + SIDE * s, y, st.x0 + SIDE * s + w, y + h)
    }
    pub fn wheel(&mut self, x: f64, y: f64, dy: f64, now: Instant) -> bool { if self.strip().contains(kurbo::Point::new(x, y)) { self.follow = false; self.bar.wheel(dy, now) } else { false } }

    /// A pointer event over the head or the strip (the page has its own: it is the system's view).
    pub fn event(&mut self, e: &Event, fonts: &mut Fonts, now: Instant) -> Out {
        if let Event::Down { .. } = e { self.keys_back(); }
        let (dirty, used) = self.bar.event(e, now); if used { self.follow = false; return Out::Redraw }
        match self.browser.event(e, now) { Response::Clicked => return Out::Browser, Response::None => {} _ => return Out::Redraw }
        if let Some(f) = self.find.as_mut() { if let Event::Down { x, y, .. } = e { f.field.focused = f.field.hit(*x, *y); } if f.field.focused && f.field.pointer(e, fonts) { return Out::Redraw } }
        if let Event::Down { x, y, button: min_ui::Button::Primary } = e { if self.strip().contains(kurbo::Point::new(*x, *y)) {
            if let Some(n) = (1..=self.slides.len()).find(|n| self.small(*n).inflate(0.0, UNDER * self.s / 2.0).contains(kurbo::Point::new(*x, *y))) { self.show(n); return Out::Redraw } } }
        if dirty { Out::Redraw } else { Out::None }
    }

    pub fn paint(&mut self, scene: &mut vello::Scene, fonts: &mut Fonts, media: &mut crate::media::Media, now: Instant) -> bool {
        let s = self.s; let fill = |scene: &mut vello::Scene, r: Rect, c| scene.fill(peniko::Fill::NonZero, Affine::IDENTITY, c, None, &r);
        let (head, strip, body) = (self.head(), self.strip(), self.body()); let mut again = false;
        fill(scene, body, color(t::BACKGROUND_BASE_COLOR));
        if let Some(why) = self.why.as_ref() {
            let l = fonts.layout_fit(&format!("The deck cannot be shown here: {why}"), Family::Sans, (13.0 * s) as f32, 400.0, color(t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT), (body.width() - 80.0 * s).max(8.0));
            min_ui::fonts::draw_layout(scene, &l, Affine::translate((body.x0 + 40.0 * s, body.y0 + 40.0 * s)));
        }
        // the strip: the slides small, the one in view framed, the ones find has marked
        if strip.width() > 0.0 {
            fill(scene, strip, color(t::BACKGROUND_LAYER_1_COLOR));
            let n = self.slides.len(); let one = self.small(1); let step = one.height() + UNDER * s;
            self.bar.set(strip, 2.0 * SIDE * s + n as f64 * step - UNDER * s, s);
            if self.follow { let r = self.small(self.at); if r.y0 < strip.y0 + SIDE * s { self.bar.offset = (self.bar.offset - (strip.y0 + SIDE * s - r.y0)).max(0.0); } else if r.y1 + UNDER * s > strip.y1 { self.bar.offset = (self.bar.offset + (r.y1 + UNDER * s - strip.y1)).min(self.bar.max()); } self.follow = false; }
            scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &strip);
            let hits: Vec<usize> = self.find.as_ref().map(|f| f.hits.clone()).unwrap_or_default();
            for i in 1..=n { let r = self.small(i); if r.y1 + UNDER * s < strip.y0 || r.y0 > strip.y1 { continue }
                fill(scene, r, color(t::BACKGROUND_LAYER_2_COLOR));
                let sl = &mut self.slides[i - 1]; if sl.record.is_none() { sl.record = Some(media.moved_record("{}", &sl.still).unwrap_or_default()); }
                match media.view(sl.record.as_deref().unwrap_or(""), r.width(), r.height()) { crate::media::View::Ready { brush, .. } => min_ui::paint::image(scene, brush, r), crate::media::View::Loading => again = true, _ => {} }
                if i == self.at { scene.stroke(&kurbo::Stroke::new(2.0 * s), Affine::IDENTITY, color(t::ACCENT_BACKGROUND_COLOR_DEFAULT), None, &r.inflate(s, s)); }
                let l = fonts.layout(&i.to_string(), Family::Sans, (10.0 * s) as f32, if i == self.at { 600.0 } else { 400.0 }, color(if i == self.at { t::NEUTRAL_CONTENT_COLOR_DEFAULT } else { t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT }));
                min_ui::fonts::draw_layout(scene, &l, Affine::translate((r.x0, r.y1 + 3.0 * s)));
                if hits.contains(&i) { let d = 3.0 * s; scene.fill(peniko::Fill::NonZero, Affine::IDENTITY, color(t::ACCENT_BACKGROUND_COLOR_DEFAULT), None, &kurbo::Circle::new((r.x1 - d, r.y1 + 3.0 * s + d + s), d)); } }
            scene.pop_layer();
            self.bar.paint(scene, now);
            fill(scene, Rect::new(strip.x1 - s, strip.y0, strip.x1, strip.y1), color(t::DIVIDER_COLOR));
        }
        // the head: the deck's name, where one is in it, find, the way to the browser
        fill(scene, head, color(t::BACKGROUND_LAYER_1_COLOR));
        let right = self.find.as_ref().map(|f| f.field.rect.x0).unwrap_or(self.browser.rect.x0);
        let l = fonts.layout_fit(&self.name, Family::Sans, (12.0 * s) as f32, 500.0, color(t::NEUTRAL_CONTENT_COLOR_DEFAULT), (right - head.x0 - 190.0 * s).max(8.0));
        min_ui::fonts::draw_layout(scene, &l, Affine::translate((head.x0 + 16.0 * s, head.y0 + (head.height() - l.height() as f64) / 2.0)));
        let mut note = if self.slides.is_empty() { String::new() } else { format!("{} of {}", self.at, self.slides.len()) };
        if self.percent > 0 { note.push_str(&format!("   {}%", self.percent)); }
        if let Some(f) = self.find.as_ref().filter(|f| !f.query.is_empty()) { note = if f.hits.is_empty() { "Not found".into() } else { format!("{} of {} slides", f.at + 1, f.hits.len()) }; }
        let ln = fonts.layout(&note, Family::Sans, (11.0 * s) as f32, 400.0, color(t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT));
        min_ui::fonts::draw_layout(scene, &ln, Affine::translate((right - 12.0 * s - ln.width() as f64, head.y0 + (head.height() - ln.height() as f64) / 2.0)));
        if let Some(f) = self.find.as_mut() { let r = f.field.rect; f.field.layout(fonts, r, s); f.field.paint(scene, fonts, s); }
        self.browser.paint(scene, fonts, s, now);
        fill(scene, Rect::new(head.x0, head.y1 - s, head.x1, head.y1), color(t::DIVIDER_COLOR));
        again || self.animating(now)
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_decks_files_are_known_by_their_place() {
        let d = std::env::temp_dir().join(format!("mn-deck-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d);
        for sub in ["slides", "stills", "media"] { std::fs::create_dir_all(d.join(sub)).unwrap(); }
        for f in ["deck.json", "index.html", "slides/03.html", "stills/03.jpg", "media/03.jpg", "slides/x.html"] { std::fs::write(d.join(f), b"").unwrap(); }
        assert_eq!(super::of(&d.join("index.html")), Some((d.join("index.html"), 1)));
        assert_eq!(super::of(&d.join("slides/03.html")), Some((d.join("index.html"), 3)));
        assert_eq!(super::of(&d.join("stills/03.jpg")), Some((d.join("index.html"), 3)));
        assert_eq!(super::of(&d.join("media/03.jpg")), None);          // a picture of the deck's, not a slide
        assert_eq!(super::of(&d.join("slides/x.html")), None);
        std::fs::remove_file(d.join("deck.json")).unwrap();
        assert_eq!(super::of(&d.join("stills/03.jpg")), None);         // a picture in a folder named so, no deck
        let _ = std::fs::remove_dir_all(&d);
        assert_eq!(super::slide_of("minnotes:file/Decks/A%20deck/slides/12.html"), Some(12));
        assert_eq!(super::slide_of("minnotes:file/Decks/A%20deck/index.html"), Some(1));
        assert_eq!(super::slide_of("minnotes:file/Decks/A%20deck/media/12.png"), None);
    }
}
