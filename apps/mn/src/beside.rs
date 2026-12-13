//! A note shown BESIDE the one being worked in (canon row 649): a column between the sidebar and the page, for
//! reading - it scrolls and its links are pressed, it has no caret. A link to a place opens in the page; the column
//! stays where it is. It is drawn from the same layout and painter as the page, so it looks as the note does.

use kurbo::{Affine, Rect};
use min_ui::{action_button::{ActionButton, Response}, fonts::{Family, Fonts}, scrollbar::ScrollBar, Event};
use mn_doc::{BlockId, Doc};
use mn_layout::{NoteLayout, Style};
use std::time::Instant;

/// The column's width when first opened, its least, and the least left to the page (logical px).
pub const WIDTH: f64 = 380.0; const LEAST: f64 = 240.0; pub const PAGE_LEAST: f64 = 420.0;
const HEAD: f64 = 34.0; const PAD: f64 = 18.0; const GRIP: f64 = 4.0;

pub enum Out { None, Redraw, Close, Link(String), Width }

pub struct Beside { pub note: BlockId, pub w: f64, /// where it is this frame; zero wide while the window is too narrow for it
    pub rect: Rect, bar: ScrollBar, close: ActionButton, layout: Option<(NoteLayout, (u64, usize, i64, i64, bool))>, drag: Option<f64>, over_grip: bool, s: f64, /// set by the window: bring this block into view at the next paint
    pub goto: Option<BlockId>, /// put away: the note is remembered, the column takes no room
    pub off: bool }

impl Beside {
    pub fn new(note: BlockId, w: f64) -> Beside { let mut close = ActionButton::new("x", "Close").size_s(); close.icon_size = Some(min_theme::tokens::ICON_SIZE_SMALL); Beside { note, w: if w >= LEAST { w } else { WIDTH }, rect: Rect::ZERO, bar: ScrollBar::default(), close, layout: None, drag: None, over_grip: false, s: 1.0, goto: None, off: false } }
    pub fn shown(&self) -> bool { self.rect.width() > 0.0 }
    pub fn hit(&self, x: f64, y: f64) -> bool { self.shown() && (self.drag.is_some() || Rect::new(self.rect.x0, self.rect.y0, self.rect.x1 + GRIP * self.s, self.rect.y1).contains(kurbo::Point::new(x, y))) }
    pub fn dragging(&self) -> bool { self.drag.is_some() || self.bar.dragging() }
    pub fn on_grip(&self, x: f64, y: f64) -> bool { self.shown() && (self.drag.is_some() || ((x - self.rect.x1).abs() <= GRIP * self.s && y >= self.rect.y0 && y <= self.rect.y1)) }
    pub fn animating(&self, now: Instant) -> bool { self.close.animating(now) || self.bar.animating(now) }

    /// The column takes its place right of `x0`, from `y0` down; returns the width it takes off the page (physical px):
    /// nothing when that would leave the page less than its least.
    pub fn place(&mut self, x0: f64, y0: f64, win_w: f64, win_h: f64, s: f64) -> f64 {
        self.s = s; let room = win_w - x0 - PAGE_LEAST * s; let w = (self.w * s).min(room);
        if w < LEAST * s { self.rect = Rect::new(x0, y0, x0, win_h); return 0.0 }
        self.rect = Rect::new(x0, y0, x0 + w, win_h); let b = 24.0 * s;
        self.close.rect = Rect::new(self.rect.x1 - b - 6.0 * s, y0 + (HEAD * s - b) / 2.0, self.rect.x1 - 6.0 * s, y0 + (HEAD * s - b) / 2.0 + b); w
    }
    fn body(&self) -> Rect { Rect::new(self.rect.x0, self.rect.y0 + HEAD * self.s, self.rect.x1, self.rect.y1) }
    fn origin(&self) -> (f64, f64) { let b = self.body(); (b.x0 + PAD * self.s, b.y0 + PAD * self.s - self.bar.offset) }

    /// The link under a window point, when the point is over the note's text.
    pub fn link_at(&self, doc: &Doc, ed: &mn_edit::Editor, x: f64, y: f64) -> Option<String> {
        if !self.body().contains(kurbo::Point::new(x, y)) { return None } let (l, _) = self.layout.as_ref()?; let (ox, oy) = self.origin(); let (nx, ny) = (x - ox, y - oy);
        let (id, at) = l.hit(doc, nx, ny)?; let (a, b, u) = ed.link_span_at(id, at)?;
        l.range_rects(doc, id, a, b).iter().any(|r| r.inflate(1.0, 2.0).contains(kurbo::Point::new(nx, ny))).then_some(u)
    }

    pub fn wheel(&mut self, dy: f64, now: Instant) -> bool { self.bar.wheel(dy, now) }

    /// A pointer event over the column (or during its drags). `win_w`, `x0`: the window's width and the column's left
    /// edge, for the divider.
    pub fn event(&mut self, e: &Event, doc: &Doc, ed: &mn_edit::Editor, win_w: f64, now: Instant) -> Out {
        let s = self.s;
        if let Some(from) = self.drag {
            match e { Event::Move { x, .. } => { let most = ((win_w - self.rect.x0) / s - PAGE_LEAST).max(LEAST); self.w = ((x - from - self.rect.x0) / s).clamp(LEAST, most); return Out::Redraw }
                Event::Up { .. } => { self.drag = None; return Out::Width } _ => return Out::None }
        }
        if let Event::Move { x, y } = e { let g = (x - self.rect.x1).abs() <= GRIP * s && *y >= self.rect.y0 && *y <= self.rect.y1; if g != self.over_grip { self.over_grip = g; } }
        if let Event::Down { x, y, button: min_ui::Button::Primary } = e { if (x - self.rect.x1).abs() <= GRIP * s && *y >= self.rect.y0 { self.drag = Some(x - self.rect.x1); return Out::Redraw } }
        let (dirty, used) = self.bar.event(e, now); if used { return Out::Redraw }
        match self.close.event(e, now) { Response::Clicked => return Out::Close, Response::None => {} _ => return Out::Redraw }
        if let Event::Down { x, y, button: min_ui::Button::Primary } = e { if let Some(u) = self.link_at(doc, ed, *x, *y) { return Out::Link(u) } }
        if dirty { Out::Redraw } else { Out::None }
    }

    /// Paints the column. The caller has told the painter the note's paper. True: another frame is wanted.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&mut self, scene: &mut vello::Scene, doc: &Doc, stamp: (u64, usize), title: &str, style: &Style, light: bool, fonts: &mut Fonts, media: &mut crate::media::Media, now: Instant) -> bool {
        if !self.shown() { return false } let s = self.s; let body = self.body();
        let width = (body.width() - 2.0 * PAD * s).max(60.0); let key = (stamp.0, stamp.1, width as i64, (s * 1000.0) as i64, light);
        if self.layout.as_ref().is_none_or(|l| l.1 != key) { self.layout = Some((NoteLayout::build_media(doc, fonts, style, width as f32, s as f32, Default::default(), Default::default()), key)); }
        let l = &self.layout.as_ref().unwrap().0;
        self.bar.set(body, l.height as f64 + 2.0 * PAD * s, s);
        if let Some(r) = self.goto.take().and_then(|b| l.rect(doc, b)) { self.bar.offset = (r.y0 - body.height() / 4.0).clamp(0.0, self.bar.max()); }
        let fill = |scene: &mut vello::Scene, r: Rect, c| scene.fill(peniko::Fill::NonZero, Affine::IDENTITY, c, None, &r);
        fill(scene, body, crate::paint::page());
        scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &body);
        let (ox, oy) = self.origin(); let again = crate::paint::note(scene, doc, l, fonts, media, &mut vec![], &mut vec![], None, None, false, None, ox, oy, body);
        scene.pop_layer();
        self.bar.paint(scene, now);
        // the head: the interface's own, whatever the note's paper - the note's name and the button that closes the column
        let head = Rect::new(self.rect.x0, self.rect.y0, self.rect.x1, body.y0);
        fill(scene, head, min_ui::paint::color(min_theme::tokens::BACKGROUND_LAYER_1_COLOR));
        let t = fonts.layout_fit(title, Family::Sans, (12.0 * s) as f32, 500.0, min_ui::paint::color(min_theme::tokens::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT), (head.width() - 50.0 * s).max(8.0));
        min_ui::fonts::draw_layout(scene, &t, Affine::translate((head.x0 + PAD * s, head.y0 + (head.height() - t.height() as f64) / 2.0)));
        self.close.paint(scene, fonts, s, now);
        let line = min_ui::paint::color(if self.over_grip || self.drag.is_some() { min_theme::tokens::ACCENT_BACKGROUND_COLOR_DEFAULT } else { min_theme::tokens::DIVIDER_COLOR });
        fill(scene, Rect::new(self.rect.x1 - s, self.rect.y0, self.rect.x1, self.rect.y1), line); fill(scene, Rect::new(head.x0, head.y1 - s, head.x1, head.y1), min_ui::paint::color(min_theme::tokens::DIVIDER_COLOR));
        again || self.animating(now)
    }
}
