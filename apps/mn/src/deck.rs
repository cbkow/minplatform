//! THE DECK VIEW (canon row 652): a deck written as HTML beside the collection (`tools/deck-html`), shown live - its
//! pictures moving, its text selectable - over the window's page and sidebar, as a PDF is in its studio. The page is
//! the SYSTEM's own web view (`min-webview`): a view of the system's above our surface, so nothing of ours is drawn
//! over it - the head with the deck's name and the two buttons is ours and lies above it, and the view is hidden
//! while a dialog or a menu of ours is open. Nothing is stored: the note under it is not touched.
//!
//! Which files are a deck's is told by their place: a folder with `deck.json` and `index.html`, its slides in
//! `slides/NN.html`, their pictures in `stills/NN.jpg`.

use kurbo::{Affine, Rect};
use min_ui::{action_button::{ActionButton, Response}, fonts::{Family, Fonts}, Event};
use std::path::{Path, PathBuf};
use std::time::Instant;

const HEAD: f64 = 36.0;

pub enum Out { None, Redraw, Close, Browser, Web(String) }

/// The deck a file belongs to, and the slide it is (1 for the deck's own page): the file is a deck's `index.html`,
/// one of its `slides/NN.html`, or one of its `stills/NN.*`.
pub fn of(file: &Path) -> Option<(PathBuf, usize)> {
    let is = |dir: &Path| dir.join("deck.json").is_file() && dir.join("index.html").is_file();
    let dir = file.parent()?; let ext = file.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    if ext == "html" && file.file_name().is_some_and(|n| n == "index.html") && is(dir) { return Some((file.to_path_buf(), 1)) }
    let kind = dir.file_name()?.to_string_lossy().into_owned(); let deck = dir.parent()?;
    if !((kind == "slides" && ext == "html") || (kind == "stills" && matches!(ext.as_str(), "jpg" | "jpeg" | "png"))) || !is(deck) { return None }
    let n: usize = file.file_stem()?.to_string_lossy().parse().ok()?;
    (n >= 1).then(|| (deck.join("index.html"), n))
}

pub struct Deck { pub page: PathBuf, pub name: String, slide: usize, web: Option<min_webview::Web>, /// why there is no page (no web view on this system, the page not loaded)
    pub why: Option<String>, close: ActionButton, browser: ActionButton, pub area: Rect, s: f64, shown: bool }

impl Deck {
    pub fn open(window: &min_webview::Win, area: Rect, s: f64, page: PathBuf, slide: usize, data: PathBuf, wake: std::sync::Arc<dyn Fn() + Send + Sync>) -> Deck {
        let name = page.parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut close = ActionButton::new("x", "Close").size_s(); close.icon_size = Some(min_theme::tokens::ICON_SIZE_SMALL);
        let mut browser = ActionButton::new("arrow-square-out", "Open in Browser").size_s(); browser.icon_size = Some(min_theme::tokens::ICON_SIZE_SMALL);
        let mut d = Deck { page, name, slide, web: None, why: None, close, browser, area, s, shown: true };
        d.place(area, s, false);
        let o = min_webview::Options { name: "minnotes", host: "minnotes.deck", web: false, data };
        match min_webview::create(window, d.body(), s, &d.page, &o, wake) { Ok(w) => d.web = Some(w), Err(e) => d.why = Some(e) }
        d
    }
    fn body(&self) -> Rect { Rect::new(self.area.x0, self.area.y0 + HEAD * self.s, self.area.x1, self.area.y1) }
    pub fn hit(&self, x: f64, y: f64) -> bool { self.area.contains(kurbo::Point::new(x, y)) }
    pub fn animating(&self, now: Instant) -> bool { self.close.animating(now) || self.browser.animating(now) }

    /// The view takes its place; `covered`: something of ours is open over it, and the page is hidden meanwhile.
    pub fn place(&mut self, area: Rect, s: f64, covered: bool) {
        self.area = area; self.s = s; let b = 24.0 * s; let y = area.y0 + (HEAD * s - b) / 2.0;
        self.close.rect = Rect::new(area.x1 - b - 8.0 * s, y, area.x1 - 8.0 * s, y + b);
        self.browser.rect = Rect::new(self.close.rect.x0 - b - 4.0 * s, y, self.close.rect.x0 - 4.0 * s, y + b);
        let body = self.body();
        if let Some(w) = self.web.as_ref() { w.set_rect(body, s); if self.shown == covered { self.shown = !covered; w.set_visible(!covered); } }
    }
    /// The slide is brought to the top of the view (the page is the deck's own: a column of its slides, each `#sN`).
    pub fn show(&mut self, slide: usize) { self.slide = slide; self.scroll(); }
    fn scroll(&self) { if let Some(w) = self.web.as_ref() { w.eval(&format!("(function(){{var f=function(){{var e=document.getElementById('s{}');if(e)e.scrollIntoView();}};f();setTimeout(f,120);setTimeout(f,400);}})()", self.slide)); } }

    /// What the page told since the last look.
    pub fn told(&mut self) -> Vec<Out> {
        let Some(w) = self.web.as_ref() else { return vec![] }; let msgs: Vec<String> = w.msgs.borrow_mut().drain(..).collect(); let mut out = vec![];
        for m in msgs {
            if m == "key:Escape" { out.push(Out::Close) }
            else if m == "load:finished" { self.scroll(); }
            else if let Some(u) = m.strip_prefix("open:") { if min_webview::outward(u) { out.push(Out::Web(u.to_string())) } }
        }
        out
    }
    /// The keys go back to our window (the pointer is on our controls, or the view is being left).
    pub fn keys_back(&self) { if let Some(w) = self.web.as_ref() { w.focus_parent(); } }

    /// A pointer event over the head (the page has its own: it is the system's view).
    pub fn event(&mut self, e: &Event, now: Instant) -> Out {
        if let Event::Down { .. } = e { self.keys_back(); }
        match self.close.event(e, now) { Response::Clicked => return Out::Close, Response::None => {} _ => return Out::Redraw }
        match self.browser.event(e, now) { Response::Clicked => Out::Browser, Response::None => Out::None, _ => Out::Redraw }
    }

    pub fn paint(&mut self, scene: &mut vello::Scene, fonts: &mut Fonts, now: Instant) -> bool {
        let s = self.s; let fill = |scene: &mut vello::Scene, r: Rect, c| scene.fill(peniko::Fill::NonZero, Affine::IDENTITY, c, None, &r);
        let (head, body) = (Rect::new(self.area.x0, self.area.y0, self.area.x1, self.area.y0 + HEAD * s), self.body());
        fill(scene, body, min_ui::paint::color(min_theme::tokens::BACKGROUND_BASE_COLOR));
        if let Some(why) = self.why.as_ref() {
            let t = fonts.layout_fit(&format!("The deck cannot be shown here: {why}"), Family::Sans, (13.0 * s) as f32, 400.0, min_ui::paint::color(min_theme::tokens::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT), (body.width() - 80.0 * s).max(8.0));
            min_ui::fonts::draw_layout(scene, &t, Affine::translate((body.x0 + 40.0 * s, body.y0 + 40.0 * s)));
        }
        fill(scene, head, min_ui::paint::color(min_theme::tokens::BACKGROUND_LAYER_1_COLOR));
        let t = fonts.layout_fit(&self.name, Family::Sans, (12.0 * s) as f32, 500.0, min_ui::paint::color(min_theme::tokens::NEUTRAL_CONTENT_COLOR_DEFAULT), (head.width() - 120.0 * s).max(8.0));
        min_ui::fonts::draw_layout(scene, &t, Affine::translate((head.x0 + 16.0 * s, head.y0 + (head.height() - t.height() as f64) / 2.0)));
        self.browser.paint(scene, fonts, s, now); self.close.paint(scene, fonts, s, now);
        fill(scene, Rect::new(head.x0, head.y1 - s, head.x1, head.y1), min_ui::paint::color(min_theme::tokens::DIVIDER_COLOR));
        self.animating(now)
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
    }
}
