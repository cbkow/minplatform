//! Drawing a note from its layout into the UI layer's scene. Everything here is paint: positions come from
//! `mn_layout`. Colours are placeholders until the theme's tokens for the page are settled (how it looks is ruled when
//! it is seen).
use kurbo::{Affine, Line, Rect, RoundedRect, Stroke};
use min_ui::fonts::{draw_layout, Family, Fonts};
use mn_doc::{BlockId, Doc, Kind, Mark, MarkKind};
use mn_layout::{hex, NoteLayout, Part};
use peniko::{Color, Fill};
use vello::Scene;
use crate::media::{Media, View};

// The page's colours are the theme's (min-theme, as QCView's panels): the page is the base background, raised parts
// (a code block, a media box, a table's header) are its layers, lines are dividers, the caret and the selection are the
// text fields' own.
fn c(k: min_theme::Color) -> Color { min_ui::paint::color(k) }
use min_theme::tokens as t;
// A note's page can be LIGHT (row 643; the interface stays dark): the window says which before it paints a frame, and
// each of the page's colours has its light value here - the export's light set (white, #f4f4f4, #dadada, #6d6d6d, #222).
thread_local! { static LIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }
pub fn set_light(on: bool) { LIGHT.with(|l| l.set(on)) }
pub fn light() -> bool { LIGHT.with(|l| l.get()) }
fn on(dark: min_theme::Color, light_rgb: u32) -> Color { if light() { Color::from_rgb8((light_rgb >> 16) as u8, (light_rgb >> 8) as u8, light_rgb as u8) } else { c(dark) } }
pub fn page() -> Color { on(t::BACKGROUND_BASE_COLOR, 0xffffff) }
pub fn selection() -> Color { on(t::FIELD_SELECTION_COLOR, 0xc9d8ff) }
pub fn caret() -> Color { on(t::FIELD_CARET_COLOR, 0x1b1b1b) }
pub fn text() -> Color { on(t::NEUTRAL_CONTENT_COLOR_DEFAULT, 0x222222) }
pub fn link() -> Color { on(t::ACCENT_CONTENT_COLOR_DEFAULT, 0x2b59e0) }
pub fn subdued() -> Color { dim() }
/// The interface's own ground and text, whatever the page is: for what lies over the page and is not of it.
pub fn ui_page() -> Color { c(t::BACKGROUND_BASE_COLOR) }
pub fn ui_text() -> Color { c(t::NEUTRAL_CONTENT_COLOR_DEFAULT) }
fn dim() -> Color { on(t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT, 0x6d6d6d) }
fn line() -> Color { on(t::DIVIDER_COLOR, 0xdadada) }
/// A video strip's line to scrub on: the players' light line (QCView's glass bars, canon row 618) - the divider's grey was faint.
fn strip_line() -> Color { if light() { Color::BLACK.multiply_alpha(0.22) } else { Color::WHITE.multiply_alpha(0.34) } }
/// A raised part of the page (a table's handles, its bars for one more row or column).
pub fn raised() -> Color { panel() }
fn panel() -> Color { on(t::BACKGROUND_LAYER_2_COLOR, 0xf4f4f4) }
fn header() -> Color { on(t::BACKGROUND_LAYER_1_COLOR, 0xf8f8f8) }
pub fn accent() -> Color { c(t::ACCENT_BACKGROUND_COLOR_DEFAULT) }
fn conflict() -> Color { c(t::NOTICE_VISUAL_COLOR) }

fn fill(scene: &mut Scene, r: Rect, c: Color) { scene.fill(Fill::NonZero, Affine::IDENTITY, c, None, &r); }

/// A code block's corner (row 338): what its language's label reads, and where the label and the copy button sit in the
/// block (`r`, window px) - its top right, over its padding. They are always there, quietly: nothing appears with the pointer.
pub fn code_label(lang: &str) -> String { let l = lang.trim(); if l.is_empty() { "Plain text".into() } else { mn_layout::syntax::title(l).map(str::to_string).unwrap_or(l.to_string()) } }
pub fn code_tools(fonts: &mut Fonts, r: Rect, lang: &str, s: f64) -> (Rect, Rect) {
    let w = fonts.layout(&code_label(lang), Family::Sans, (11.0 * s) as f32, 400.0, dim()).width() as f64; let b = 22.0 * s;
    let copy = Rect::new(r.x1 - 5.0 * s - b, r.y0 + 4.0 * s, r.x1 - 5.0 * s, r.y0 + 4.0 * s + b);
    (Rect::new(copy.x0 - w - 14.0 * s, copy.y0, copy.x0, copy.y1), copy)
}
fn code_tools_paint(scene: &mut Scene, fonts: &mut Fonts, r: Rect, lang: &str, copied: bool, s: f64) {
    let (label, copy) = code_tools(fonts, r, lang, s); if label.x0 < r.x0 + 4.0 * s { return }
    // a long first line runs under them: they keep the block's ground behind them
    scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(Rect::new(label.x0, label.y0, copy.x1, copy.y1), 4.0 * s));
    let g = fonts.layout(&code_label(lang), Family::Sans, (11.0 * s) as f32, 400.0, dim()); draw_layout(scene, &g, Affine::translate((label.x0 + 7.0 * s, label.center().y - g.height() as f64 / 2.0)));
    let size = 14.0 * s; if let Some(i) = fonts.icon(if copied { "check" } else { "copy" }, size as f32, if copied { text() } else { dim() }) { draw_layout(scene, &i, Affine::translate((copy.center().x - size / 2.0, copy.center().y - size / 2.0))); }
}

/// The video that plays, as the page's painter needs it: its block, the frame it is on, whether it plays, whether the
/// presenter shows it yet (until then its poster is painted), its speed, and whether it is muted / does not loop.
#[derive(Clone, Copy)]
pub struct Live { pub id: BlockId, pub frame: i32, pub playing: bool, pub shown: bool, pub speed: f64, pub muted: bool, pub looping: bool }
/// A note's colour on a video's line and its small picture (one colour for "a note" in the family; grey once addressed).
fn note_mark(addressed: bool) -> Color { if addressed { dim() } else { Color::from_rgba8(0xb4, 0x8e, 0xf0, 0xff) } }
/// The eye on a video's strip that hides the notes' drawings and captions (shown for clips with notes).
pub fn video_eye(strip: Rect, s: f64, reserve: f64) -> Rect { let x = strip.x1 - reserve + 6.0 * s; Rect::new(x, strip.y0, x + 22.0 * s, strip.y1) }
/// What a video's strip keeps free at its right end (px): the padding, the eye of a clip with notes, and room for the
/// readouts of what is not as usual in the block that plays (not looping, muted, a speed other than 1) - no more, so the
/// line runs to the strip's end when there is nothing to say (it stopped 108 px short always: the owner, 2026-11-26).
/// A canvas card's strip has the mute alone.
pub fn video_reserve(notes: bool, live: Option<&Live>, canvas: bool, s: f64) -> f64 {
    let mut w = 12.0;
    if canvas { if live.is_some_and(|m| m.muted) { w += 23.0; } return w * s }
    if notes { w += 28.0; }
    if let Some(m) = live { let r = if m.looping { 0.0 } else { 19.0 } + if m.muted { 19.0 } else { 0.0 } + if (m.speed - 1.0).abs() > 0.01 { 36.0 } else { 0.0 }; if r > 0.0 { w += r + 4.0; } }
    w * s
}
/// The small pictures of a clip's notes in the row under its strip: each one's box. They run from the left; when they do
/// not fit, the row is moved so that the note the video stands on (`current`) is in view.
pub fn note_thumbs(row: Rect, n: usize, aspect: f64, current: Option<usize>, s: f64) -> Vec<Rect> {
    let (h, gap) = (row.height() - 14.0 * s, 6.0 * s); let w = (h * aspect.clamp(0.5, 2.6)).round();
    let total = n as f64 * (w + gap) - gap; let room = row.width();
    let shift = if total <= room { 0.0 } else { let c = current.unwrap_or(0) as f64 * (w + gap) + w / 2.0; (c - room / 2.0).clamp(0.0, total - room) };
    (0..n).map(|i| { let x = row.x0 + i as f64 * (w + gap) - shift; Rect::new(x, row.y0 + 6.0 * s, x + w, row.y0 + 6.0 * s + h) }).collect()
}
/// The row of a clip's notes as small pictures (a video block's, under its strip; a canvas card's, under its strip while
/// it is the selected one): each with its timecode, a tick when addressed, the one the video stands on outlined.
#[allow(clippy::too_many_arguments)]
pub fn notes_row(scene: &mut Scene, fonts: &mut Fonts, media: &mut Media, descriptor: &str, rec: &serde_json::Value, notes: &[qcv_notes::Note], cur: Option<usize>, row: Rect, s: f64) {
    let aspect = rec.get("w").and_then(|w| w.as_f64()).unwrap_or(16.0) / rec.get("h").and_then(|h| h.as_f64()).unwrap_or(9.0).max(1.0);
    let dir = media.locate(descriptor).map(|p| qcv_notes::io::images_dir(&qcv_notes::io::notes_dir(&p)));
    scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &row);
    for (i, q) in note_thumbs(row, notes.len(), aspect, cur, s).into_iter().enumerate() { if q.x1 < row.x0 || q.x0 > row.x1 { continue } let n = &notes[i];
        let drawn = n.annotation.as_ref().is_some_and(|a| !a.is_null() && a.to_string().len() > 4);
        let file = dir.as_ref().map(|d| d.join(if drawn { qcv_notes::io::annotated_filename(&n.timecode) } else { qcv_notes::io::image_filename(&n.timecode) }));
        let stamp = n.annotation.as_ref().map(|a| a.to_string().len() as u64).unwrap_or(0);
        match file.as_ref().and_then(|f| media.file_picture(f, stamp, q.width(), q.height())) { Some(img) => { let img = img.clone(); min_ui::paint::image(scene, &img, q) } None => fill(scene, q, panel()) }
        let t = fonts.layout(&n.timecode, Family::Sans, (9.0 * s) as f32, 500.0, Color::WHITE);
        fill(scene, Rect::new(q.x0, q.y1 - t.height() as f64 - 2.0 * s, q.x1, q.y1), Color::BLACK.multiply_alpha(0.6)); draw_layout(scene, &t, Affine::translate((q.x0 + 3.0 * s, q.y1 - t.height() as f64 - s)));
        if n.addressed { if let Some(c) = fonts.icon("check", (10.0 * s) as f32, Color::WHITE) { draw_layout(scene, &c, Affine::translate((q.x1 - c.width() as f64 - 3.0 * s, q.y1 - c.height() as f64 - 2.0 * s))); } }
        scene.stroke(&Stroke::new(if cur == Some(i) { 2.0 * s } else { s }), Affine::IDENTITY, if cur == Some(i) { accent() } else { note_mark(n.addressed).multiply_alpha(0.7) }, None, &q);
    }
    scene.pop_layer();
}
/// Where a canvas card's notes row is: under its strip (row 336).
pub fn card_row(strip: Rect, s: f64) -> Rect { let top = card_caption(strip, s).y1 + 4.0 * s; Rect::new(strip.x0, top, strip.x1, top + (mn_layout::VIDEO_NOTES - mn_layout::VIDEO_CAPTION) as f64 * s) }
/// The bar a note's words stand in under the SELECTED card's strip on a canvas (row 577, the user: "did this caption bar
/// make it into the canvas too?"), over the row of the notes' small pictures.
pub fn card_caption(strip: Rect, s: f64) -> Rect { Rect::new(strip.x0, strip.y1 + 4.0 * s, strip.x1, strip.y1 + (4.0 + mn_layout::VIDEO_CAPTION as f64) * s) }
/// The bar a note's words stand in, under a video's strip (blocks whose clip has notes).
pub fn caption_bar(strip: Rect, s: f64) -> Rect { Rect::new(strip.x0, strip.y1, strip.x1, strip.y1 + mn_layout::VIDEO_CAPTION as f64 * s) }
/// Words on at most two lines of `w`, cut with an ellipsis; true when they were cut.
pub fn two_lines(fonts: &mut Fonts, text: &str, size: f32, color: Color, w: f64) -> (parley::Layout<peniko::Brush>, bool) {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let one = fonts.layout("Ag", Family::Sans, size, 400.0, color).height() as f64;
    let full = fonts.layout_width(&flat, Family::Sans, size, 400.0, color, Some(w.max(1.0) as f32));
    if full.height() as f64 <= one * 2.0 + 1.0 { return (full, false) }
    let chars: Vec<char> = flat.chars().collect(); let (mut lo, mut hi) = (0usize, chars.len());
    while lo < hi { let mid = (lo + hi).div_ceil(2); let t: String = chars[..mid].iter().collect::<String>().trim_end().to_string() + "\u{2026}"; if fonts.layout_width(&t, Family::Sans, size, 400.0, color, Some(w.max(1.0) as f32)).height() as f64 <= one * 2.0 + 1.0 { lo = mid; } else { hi = mid - 1; } }
    let t: String = chars[..lo].iter().collect::<String>().trim_end().to_string() + "\u{2026}";
    (fonts.layout_width(&t, Family::Sans, size, 400.0, color, Some(w.max(1.0) as f32)), true)
}
/// The note a video's caption and drawings are of when it stands on `at`: the note of exactly that frame; while it
/// plays, also the last one passed within two and a half seconds (one frame's flash cannot be read).
pub fn note_at(notes: &[qcv_notes::Note], at: i64, fps: f64, playing: bool) -> Option<usize> {
    if let Some(i) = notes.iter().position(|n| n.frame == at) { return Some(i) }
    if !playing { return None }
    let back = (2.5 * fps.max(1.0)) as i64;
    notes.iter().enumerate().filter(|(_, n)| n.frame < at && at - n.frame <= back).max_by_key(|(_, n)| n.frame).map(|(i, _)| i)
}
/// What goes with a video's card on a canvas (row 326): over its picture `r` the drawings and the words of the note its
/// frame has (QCView's sidecar - the playing clip's come from the annotations themselves, the stroke being drawn with
/// them); and, when the card is the one selected, its strip - play or pause, the frame as a timecode, the line with a tick
/// for every note.
#[allow(clippy::too_many_arguments)]
pub fn video_card(scene: &mut Scene, fonts: &mut Fonts, media: &mut Media, descriptor: &str, r: Rect, strip: Option<Rect>, me: Option<Live>, ink: Option<&qcv_annotate::Annotations>, hide_notes: bool, s: f64) {
    let rec: serde_json::Value = serde_json::from_str(descriptor).unwrap_or_default(); let notes = media.notes(descriptor);
    let (frames, fps) = (rec.get("frames").and_then(|f| f.as_i64()).unwrap_or(1).max(1), rec.get("fps").and_then(|f| f.as_f64()).unwrap_or(24.0));
    let (at, playing) = match me { Some(m) => (m.frame as i64, m.playing), None => (rec.get("frame").and_then(|f| f.as_i64()).unwrap_or(0), false) };
    if !hide_notes {
        let geo = qcv_annotate::Geo { rect: [r.x0, r.y0, r.width(), r.height()], px_per_src: r.width() / rec.get("w").and_then(|w| w.as_f64()).unwrap_or(1920.0).max(1.0) };
        let cur = note_at(&notes, at, fps, playing);
        match (me.filter(|m| m.shown), ink) { (Some(m), Some(a)) => a.paint(scene, &qcv_annotate::Cur::file(m.frame, fps), &geo), _ => if let Some(n) = cur.map(|i| &notes[i]).filter(|n| n.frame == at) { for st in qcv_notes::strokes::parse(n.annotation.as_ref()) { qcv_annotate::draw(scene, &st, &geo); } } }
        if let Some(n) = cur.map(|i| &notes[i]) { let band = Rect::new(r.x0, r.y1 - 26.0 * s, r.x1, r.y1); let words = n.text.replace(['\n', '\r'], " ");
            // (the selected card has its words in the bar under its strip; any other card, one line over its foot)
            if strip.is_none() && band.y0 > r.y0 + 30.0 * s && r.width() > 160.0 * s && !words.is_empty() { fill(scene, band, Color::BLACK.multiply_alpha(0.62)); let mut x = band.x0 + 10.0 * s;
                let k = fonts.layout(&n.timecode, Family::Sans, (11.0 * s) as f32, 500.0, Color::WHITE.multiply_alpha(0.75)); draw_layout(scene, &k, Affine::translate((x, band.center().y - k.height() as f64 / 2.0))); x += k.width() as f64 + 10.0 * s;
                if band.x1 - x > 40.0 * s { let t = fonts.layout_fit(&words, Family::Sans, (12.0 * s) as f32, 400.0, Color::WHITE, band.x1 - x - 10.0 * s); draw_layout(scene, &t, Affine::translate((x, band.center().y - t.height() as f64 / 2.0))); } } }
    }
    let Some(strip) = strip else { return }; let (play, track) = video_strip(strip, s, video_reserve(false, me.as_ref(), true, s));
    scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(strip, 6.0 * s));
    strip_buttons(scene, fonts, strip, play, playing, s);
    let t = fonts.layout(&crate::video::timecode(at, fps), Family::Mono, (12.0 * s) as f32, 400.0, text()); draw_layout(scene, &t, Affine::translate((strip.x0 + 86.0 * s, strip.center().y - t.height() as f64 / 2.0)));
    if track.width() > 8.0 * s { let x = track.x0 + track.width() * (at.clamp(0, frames - 1) as f64 / (frames - 1).max(1) as f64);
        fill(scene, track, strip_line()); fill(scene, Rect::new(track.x0, track.y0, x, track.y1), accent());
        for n in notes.iter() { let nx = track.x0 + track.width() * (n.frame.clamp(0, frames - 1) as f64 / (frames - 1).max(1) as f64); fill(scene, Rect::new(nx - s, strip.center().y - 5.0 * s, nx + s, strip.center().y + 5.0 * s), note_mark(n.addressed)); }
        scene.fill(Fill::NonZero, Affine::IDENTITY, text(), None, &RoundedRect::from_rect(Rect::new(x - 1.5 * s, strip.center().y - 7.0 * s, x + 1.5 * s, strip.center().y + 7.0 * s), 1.5 * s)); }
    // the selected card's notes: their small pictures in a row under the strip (a click goes to a note's frame)
    if !notes.is_empty() {
        let bar = card_caption(strip, s); scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(bar, 6.0 * s));
        if let Some(n) = note_at(&notes, at, fps, playing).map(|i| &notes[i]) { let mut x = bar.x0 + 10.0 * s; let y = bar.y0 + 13.0 * s;
            if n.addressed { if let Some(ic) = fonts.icon("check", (12.0 * s) as f32, text()) { draw_layout(scene, &ic, Affine::translate((x, y - ic.height() as f64 / 2.0))); x += ic.width() as f64 + 6.0 * s; } }
            let k = fonts.layout(&n.timecode, Family::Sans, (11.0 * s) as f32, 500.0, dim()); draw_layout(scene, &k, Affine::translate((x, y - k.height() as f64 / 2.0))); x += k.width() as f64 + 10.0 * s;
            if bar.x1 - x > 40.0 * s && !n.text.trim().is_empty() { let (tl, _) = two_lines(fonts, &n.text, (12.0 * s) as f32, text(), bar.x1 - x - 10.0 * s); draw_layout(scene, &tl, Affine::translate((x, bar.y0 + 5.0 * s))); } }
    }
    if !notes.is_empty() { let row = card_row(strip, s); scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(row, 6.0 * s)); notes_row(scene, fonts, media, descriptor, &rec, &notes, note_at(&notes, at, fps, playing), row.inset(-4.0 * s).with_origin((row.x0 + 6.0 * s, row.y0)).with_size((row.width() - 12.0 * s, row.height())), s); }
    if let Some(m) = me.filter(|m| m.muted) { let _ = m; if let Some(i) = fonts.icon("speaker-slash", (13.0 * s) as f32, dim()) { draw_layout(scene, &i, Affine::translate((strip.x1 - 10.0 * s - i.width() as f64, strip.center().y - i.height() as f64 / 2.0))); } }
}
/// The parts of a video block's strip: the play button's box and the line to scrub on (the counter sits between).
pub fn video_strip(strip: Rect, s: f64, reserve: f64) -> (Rect, Rect) {
    // rewind, play, fast-forward (28 px each; `video_shuttle` has the outer two), the counter, then the line
    let play = Rect::new(strip.x0 + 28.0 * s, strip.y0, strip.x0 + 56.0 * s, strip.y1); let x0 = strip.x0 + 84.0 * s + 94.0 * s;
    // the right end is kept for the eye and the speed, mute and loop readouts, when there are any (`video_reserve`)
    let x1 = strip.x1 - reserve;
    (play, Rect::new(x0.min(x1), strip.center().y - s, x1.max(x0.min(x1)), strip.center().y + s))
}
/// The strip's rewind and fast-forward boxes, either side of play: held, they run the clip back and on (QCView's hold
/// buttons, J and L; canon row 618).
pub fn video_shuttle(strip: Rect, s: f64) -> (Rect, Rect) { (Rect::new(strip.x0, strip.y0, strip.x0 + 28.0 * s, strip.y1), Rect::new(strip.x0 + 56.0 * s, strip.y0, strip.x0 + 84.0 * s, strip.y1)) }
/// The three buttons drawn: rewind, play or pause, fast-forward.
fn strip_buttons(scene: &mut Scene, fonts: &mut Fonts, strip: Rect, play: Rect, playing: bool, s: f64) {
    let (rw, ff) = video_shuttle(strip, s);
    for (r, icon, px) in [(rw, "rewind", 14.0), (play, if playing { "pause" } else { "play" }, 15.0), (ff, "fast-forward", 14.0)] { if let Some(i) = fonts.icon(icon, (px * s) as f32, text()) { draw_layout(scene, &i, Affine::translate((r.center().x - i.width() as f64 / 2.0, r.center().y - i.height() as f64 / 2.0))); } }
}

/// A long path keeps its two ends (the file's name is at the far one).
fn middle(t: &str, max: usize) -> String {
    let n = t.chars().count(); if n <= max || max < 8 { return t.to_string() }
    let keep = max - 1; let (a, z) = (keep / 3, keep - keep / 3);
    format!("{}\u{2026}{}", t.chars().take(a).collect::<String>(), t.chars().skip(n - z).collect::<String>())
}

/// The number a numbered item shows: it counts the numbered items above it at its depth, through deeper items, until
/// anything else (or a shallower item) breaks the list.
/// A file's size in words.
fn bytes(n: u64) -> String { let n = n as f64; if n < 1024.0 { format!("{n} bytes") } else if n < 1048576.0 { format!("{:.0} KB", n / 1024.0) } else if n < 1073741824.0 { format!("{:.1} MB", n / 1048576.0) } else { format!("{:.2} GB", n / 1073741824.0) } }
/// A check cell's box, from its paragraph's text origin (window px).
pub fn check_box(tx: f64, ty: f64, s: f64) -> Rect { Rect::new(tx, ty + 3.0 * s, tx + 14.0 * s, ty + 17.0 * s) }
/// The three states of a check: to do (an outline), doing (a bar), done (filled and ticked) - a task item's box.
fn check_mark(scene: &mut Scene, bx: Rect, state: u8, s: f64) {
    let rr = RoundedRect::from_rect(bx, 3.0 * s);
    match state { 0 => scene.stroke(&Stroke::new(1.5 * s), Affine::IDENTITY, dim(), None, &rr),
        1 => { scene.stroke(&Stroke::new(1.5 * s), Affine::IDENTITY, accent(), None, &rr); fill(scene, Rect::new(bx.x0 + 3.0 * s, bx.center().y - s, bx.x1 - 3.0 * s, bx.center().y + s), accent()); }
        _ => { scene.fill(Fill::NonZero, Affine::IDENTITY, accent(), None, &rr); let k = kurbo::BezPath::from_vec(vec![kurbo::PathEl::MoveTo((bx.x0 + 3.0 * s, bx.center().y).into()), kurbo::PathEl::LineTo((bx.x0 + 6.0 * s, bx.y1 - 3.5 * s).into()), kurbo::PathEl::LineTo((bx.x1 - 3.0 * s, bx.y0 + 3.5 * s).into())]); scene.stroke(&Stroke::new(1.8 * s), Affine::IDENTITY, Color::WHITE, None, &k); } }
}
fn number(doc: &Doc, id: BlockId, depth: u8) -> usize {
    let Some(b) = doc.get(id) else { return 1 };
    let sibs = doc.children(b.parent); let at = sibs.iter().position(|x| *x == id).unwrap_or(0); let mut n = 1;
    for s in sibs[..at].iter().rev() {
        match doc.get(*s).map(|x| &x.kind) {
            Some(Kind::Numbered { depth: d }) if *d == depth => n += 1,
            Some(Kind::Numbered { depth: d } | Kind::Bullet { depth: d } | Kind::Task { depth: d, .. }) if *d > depth => {}
            _ => break,
        }
    }
    n
}

/// Paints the note with its top-left at (`ox`, `oy`) physical px; blocks wholly outside `view` are skipped. True: a
/// picture is still fading in - another frame is wanted.
pub fn note(scene: &mut Scene, doc: &Doc, layout: &NoteLayout, fonts: &mut Fonts, media: &mut Media, turned: &mut Vec<BlockId>, noted: &mut Vec<(BlockId, bool)>, live: Option<Live>, ink: Option<&qcv_annotate::Annotations>, hide_notes: bool, tools: Option<Option<BlockId>>, ox: f64, oy: f64, view: Rect) -> bool {
    let s = layout.scale as f64; let st = layout.style.clone(); let mut animating = false;
    // a table wider than its place is seen through its place: what is inside it is clipped to it while it is painted
    let mut clipped: Vec<BlockId> = vec![];
    for b in doc.walk() {
        while let Some(t) = clipped.last() { let mut up = b.parent; let mut inside = false; while let Some(p) = up { if p == *t { inside = true; break } up = doc.get(p).and_then(|x| x.parent); } if inside { break } scene.pop_layer(); clipped.pop(); }
        let Some(r) = layout.rect(doc, b.id) else { continue };
        let r = r + kurbo::Vec2::new(ox, oy);
        if let (Kind::Table { .. }, Some((full, vis, at))) = (&b.kind, layout.table_scroll(b.id)) {
            let bar = mn_layout::TABLE_BAR as f64 * s; let _ = (full, vis, at);   // the bar itself is min-ui's (the window paints it)
            scene.push_clip_layer(Fill::NonZero, Affine::IDENTITY, &Rect::new(r.x0 - s, r.y0 - s, r.x1 + s, r.y1 - bar + s)); clipped.push(b.id);
        }
        if r.y1 < view.y0 || r.y0 > view.y1 { continue }
        if b.conflict.is_some() { fill(scene, Rect::new(r.x0 - 10.0 * s, r.y0, r.x0 - 7.0 * s, r.y1), conflict()); }
        match (&b.kind, layout.get(b.id).map(|x| &x.part)) {
            (Kind::Divider, _) => { let y = ((r.y0 + r.y1) / 2.0).round(); fill(scene, Rect::new(r.x0, y, r.x1, y + s.max(1.0)), line()); }
            (Kind::Media { descriptor }, _) => {
                // a PDF: its page, and under it a strip with the page's number among the pages, previous and next
                let rec: serde_json::Value = serde_json::from_str(descriptor).unwrap_or_default();
                let pdf = rec.get("kind").and_then(|k| k.as_str()) == Some("pdf");
                let video = rec.get("kind").and_then(|k| k.as_str()) == Some("video");
                // a video's notes (QCView's sidecar): the row of their small pictures is part of the block once the clip has any
                let notes = if video { media.notes(descriptor) } else { Default::default() };
                let has_row = video && layout.is_noted(b.id); if video && has_row == notes.is_empty() { noted.push((b.id, !notes.is_empty())); }
                let whole = r; let r = if pdf { Rect::new(r.x0, r.y0, r.x1, r.y1 - mn_layout::PDF_STRIP as f64 * s) } else if video { Rect::new(r.x0, r.y0, r.x1, r.y1 - (mn_layout::VIDEO_STRIP + if has_row { mn_layout::VIDEO_NOTES } else { 0.0 }) as f64 * s) } else { r };
                let mut over: Option<(Vec<qcv_notes::strokes::Stroke>, Option<(bool, String, String)>, f64)> = None;
                // a video: under its picture a strip - play or pause, the frame it stands on as a timecode, the line to scrub
                // on. The video that is PLAYING is not painted here: the presenter shows it under this layer, through the
                // place left open (row 287); its strip follows the player
                let me = live.filter(|x| x.id == b.id);
                if video {
                    let (frames, fps) = (rec.get("frames").and_then(|f| f.as_i64()).unwrap_or(1).max(1), rec.get("fps").and_then(|f| f.as_f64()).unwrap_or(24.0));
                    let (at, playing) = match me { Some(m) => (m.frame as i64, m.playing), None => (rec.get("frame").and_then(|f| f.as_i64()).unwrap_or(0), false) };
                    let strip = Rect::new(whole.x0, r.y1, whole.x1, r.y1 + mn_layout::VIDEO_STRIP as f64 * s); let reserve = video_reserve(!notes.is_empty(), me.as_ref(), false, s); let (play, track) = video_strip(strip, s, reserve);
                    // its ground: the plate a canvas card's strip has (the owner 2026-11-26: on the bare page the controls had nothing behind them)
                    scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(Rect::new(strip.x0, strip.y0 + 2.0 * s, strip.x1, strip.y1 - 2.0 * s), 6.0 * s));
                    strip_buttons(scene, fonts, strip, play, playing, s);
                    let t = fonts.layout(&crate::video::timecode(at, fps), Family::Mono, (12.0 * s) as f32, 400.0, text()); draw_layout(scene, &t, Affine::translate((strip.x0 + 86.0 * s, strip.center().y - t.height() as f64 / 2.0)));
                    if track.width() > 8.0 * s { let x = track.x0 + track.width() * (at.clamp(0, frames - 1) as f64 / (frames - 1).max(1) as f64);
                        fill(scene, track, strip_line()); fill(scene, Rect::new(track.x0, track.y0, x, track.y1), accent());
                        // a tick for every note of the clip
                        for n in notes.iter() { let nx = track.x0 + track.width() * (n.frame.clamp(0, frames - 1) as f64 / (frames - 1).max(1) as f64); fill(scene, Rect::new(nx - s, strip.center().y - 5.0 * s, nx + s, strip.center().y + 5.0 * s), note_mark(n.addressed)); }
                        scene.fill(Fill::NonZero, Affine::IDENTITY, text(), None, &RoundedRect::from_rect(Rect::new(x - 1.5 * s, strip.center().y - 7.0 * s, x + 1.5 * s, strip.center().y + 7.0 * s), 1.5 * s)); }
                    if !notes.is_empty() {
                        // the eye: the notes' drawings and captions on the pictures, shown or hidden (every video's)
                        let e = video_eye(strip, s, reserve); if let Some(i) = fonts.icon(if hide_notes { "eye-slash" } else { "eye" }, (14.0 * s) as f32, dim()) { draw_layout(scene, &i, Affine::translate((e.center().x - i.width() as f64 / 2.0, e.center().y - i.height() as f64 / 2.0))); }
                        let cur = note_at(&notes, at, fps, playing);
                        // over the picture, on the note's frame: its drawings, and its words along the picture's lower edge
                        if let (Some(i), false) = (cur, hide_notes) { let n = &notes[i]; let exact = n.frame == at;
                            over = Some((if exact { qcv_notes::strokes::parse(n.annotation.as_ref()) } else { vec![] }, Some((n.addressed, n.timecode.clone(), n.text.replace(['\n', '\r'], " "))), r.width() / rec.get("w").and_then(|w| w.as_f64()).unwrap_or(1920.0).max(1.0))); }
                        // the row of the notes' small pictures: the one the video stands on is outlined; a click goes to its frame
                        if has_row { notes_row(scene, fonts, media, descriptor, &rec, &notes, cur, Rect::new(whole.x0, strip.y1 + mn_layout::VIDEO_CAPTION as f64 * s, whole.x1, whole.y1), s); }   // (under the words' bar, row 577)
                    }
                    // what is not as usual, said small at the strip's right end: a speed other than 1, muted, not looping
                    if let Some(m) = me { let mut x = strip.x1 - 10.0 * s;
                        for (icon, on) in [("repeat", !m.looping), ("speaker-slash", m.muted)] { if on { if let Some(i) = fonts.icon(icon, (13.0 * s) as f32, dim()) { x -= i.width() as f64; draw_layout(scene, &i, Affine::translate((x, strip.center().y - i.height() as f64 / 2.0))); x -= 6.0 * s;
                            if icon == "repeat" { scene.stroke(&Stroke::new(1.2 * s), Affine::IDENTITY, dim(), None, &Line::new((x + 5.0 * s, strip.center().y + 6.0 * s), (x + 6.0 * s + i.width() as f64 + 1.0 * s, strip.center().y - 6.0 * s))); } } } }
                        if (m.speed - 1.0).abs() > 0.01 { let t = fonts.layout(&format!("{}\u{d7}", if (m.speed * 10.0).fract().abs() < 0.01 { format!("{:.1}", m.speed) } else { format!("{:.2}", m.speed) }), Family::Sans, (11.0 * s) as f32, 600.0, dim()); x -= t.width() as f64; draw_layout(scene, &t, Affine::translate((x, strip.center().y - t.height() as f64 / 2.0))); } }
                }
                if over.is_none() && me.is_some() && ink.is_some() && video { over = Some((vec![], None, r.width() / rec.get("w").and_then(|w| w.as_f64()).unwrap_or(1920.0).max(1.0))); }
                // a note's drawings and words over a picture (the playing video's picture is under this layer: they go on top of it)
                let annotate = |scene: &mut Scene, fonts: &mut Fonts, over: &Option<(Vec<qcv_notes::strokes::Stroke>, Option<(bool, String, String)>, f64)>| { let Some((strokes, caption, per)) = over else { return };
                    let geo = qcv_annotate::Geo { rect: [r.x0, r.y0, r.width(), r.height()], px_per_src: *per };
                    // the playing block's drawings come from the annotations themselves: the stroke being drawn and the selection with them
                    match (me, ink) { (Some(m), Some(a)) => a.paint(scene, &qcv_annotate::Cur::file(m.frame, rec.get("fps").and_then(|f| f.as_f64()).unwrap_or(24.0)), &geo), _ => for st in strokes { qcv_annotate::draw(scene, st, &geo); } }
                    if let Some((done, key, words)) = caption {
                        // a block whose clip has notes: the words stand in a bar under the strip, on two lines (row 577; the whole of
                        // them when the pointer is over it - the window draws that). A card on a canvas has no such bar: there they
                        // stay one line over the picture's foot.
                        let under = has_row;
                        let band = if under { Rect::new(r.x0, r.y1 + mn_layout::VIDEO_STRIP as f64 * s, r.x1, r.y1 + (mn_layout::VIDEO_STRIP + mn_layout::VIDEO_CAPTION) as f64 * s) } else { Rect::new(r.x0, r.y1 - 26.0 * s, r.x1, r.y1) };
                        if under || band.y0 > r.y0 {
                            let (ink_c, dim_c) = if under { (text(), text().multiply_alpha(0.6)) } else { (Color::WHITE, Color::WHITE.multiply_alpha(0.75)) };
                            // (under the strip: the strip's own plate, rounded as it is - the owner 2026-11-26; over a picture's foot: a dark band)
                            if under { fill(scene, band, header()); scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(Rect::new(band.x0, band.y0 + 2.0 * s, band.x1, band.y1 - 2.0 * s), 6.0 * s)); } else { fill(scene, band, Color::BLACK.multiply_alpha(0.62)); }
                            let line_y = if under { band.y0 + 13.0 * s } else { band.center().y };
                            let mut x = band.x0 + 10.0 * s;
                            if *done { if let Some(ic) = fonts.icon("check", (12.0 * s) as f32, ink_c) { draw_layout(scene, &ic, Affine::translate((x, line_y - ic.height() as f64 / 2.0))); x += ic.width() as f64 + 6.0 * s; } }
                            let k = fonts.layout(key, Family::Sans, (11.0 * s) as f32, 500.0, dim_c); draw_layout(scene, &k, Affine::translate((x, line_y - k.height() as f64 / 2.0))); x += k.width() as f64 + 10.0 * s;
                            // a note without words yet says where they go (not while it plays: the band is only passing by)
                            let (shown, colour) = if words.is_empty() { ("Add a note\u{2026}", ink_c.multiply_alpha(0.5)) } else { (words.as_str(), ink_c) };
                            if (!words.is_empty() || !me.is_some_and(|m| m.playing)) && band.x1 - x > 40.0 * s {
                                if under { let (tl, _) = two_lines(fonts, shown, (12.0 * s) as f32, colour, band.x1 - x - 10.0 * s); draw_layout(scene, &tl, Affine::translate((x, band.y0 + 5.0 * s))); }
                                else { let tl = fonts.layout_fit(shown, Family::Sans, (12.0 * s) as f32, 400.0, colour, band.x1 - x - 10.0 * s); draw_layout(scene, &tl, Affine::translate((x, band.center().y - tl.height() as f64 / 2.0))); }
                            }
                        }
                    } };
                if me.is_some_and(|x| x.shown) { annotate(scene, fonts, &over); continue }
                if pdf {
                    let (page, pages) = (rec.get("page").and_then(|p| p.as_u64()).unwrap_or(0) + 1, rec.get("pages").and_then(|p| p.as_u64()).unwrap_or(1).max(1));
                    let t = fonts.layout(&format!("{} / {pages}", page.min(pages)), Family::Sans, (12.0 * s) as f32, 400.0, dim()); let (cx, cy) = (whole.center().x, (r.y1 + whole.y1) / 2.0);
                    draw_layout(scene, &t, Affine::translate((cx - t.width() as f64 / 2.0, cy - t.height() as f64 / 2.0)));
                    for (name, dx, on) in [("caret-left", -1.0, page > 1), ("caret-right", 1.0, page < pages)] { if let Some(i) = fonts.icon(name, (16.0 * s) as f32, if on { text() } else { line() }) { draw_layout(scene, &i, Affine::translate((cx + dx * (t.width() as f64 / 2.0 + 22.0 * s) - i.width() as f64 / 2.0, cy - i.height() as f64 / 2.0))); } }
                    scene.fill(Fill::NonZero, Affine::IDENTITY, Color::WHITE, None, &r);
                }
                let box_ = RoundedRect::from_rect(r, if pdf { 0.0 } else { 6.0 * s });
                // a state in words: the file's name, and under it where it was looked for or why it was not read
                let words = |scene: &mut Scene, fonts: &mut Fonts, head: &str, name: &str, more: &str| {
                    scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &box_);
                    let a = fonts.layout_fit(&if name.is_empty() { head.to_string() } else { format!("{head} \u{2014} {name}") }, Family::Sans, (13.0 * s) as f32, 400.0, text(), r.width() - 24.0 * s);
                    draw_layout(scene, &a, Affine::translate((r.x0 + 12.0 * s, r.y0 + 10.0 * s)));
                    if !more.is_empty() && r.height() > 52.0 * s { let more = &middle(more, ((r.width() - 24.0 * s) / (6.6 * s)) as usize); let l = fonts.layout_fit(more, Family::Sans, (12.0 * s) as f32, 400.0, dim(), r.width() - 24.0 * s); draw_layout(scene, &l, Affine::translate((r.x0 + 12.0 * s, r.y0 + 14.0 * s + a.height() as f64))); }
                };
                match media.view(descriptor, r.width(), r.height()) {
                    View::Ready { brush, w, h, fade, pill } => {
                        // the whole picture inside its box, centred (the box has its shape, but for a picture the
                        // file stores lying on its side), on whole pixels
                        // lying on its side in a box of the stored shape (a record the Qt app wrote): the caller lays the box out upright
                        { let (ba, pa) = (r.width() / r.height(), w as f64 / h as f64); if (ba * pa - 1.0).abs() < 0.04 && (ba / pa - 1.0).abs() > 0.04 { turned.push(b.id); } }
                        let k = (r.width() / w as f64).min(r.height() / h as f64); let (dw, dh) = ((w as f64 * k).round(), (h as f64 * k).round());
                        let (x, y) = ((r.x0 + (r.width() - dw) / 2.0).round(), (r.y0 + (r.height() - dh) / 2.0).round());
                        if fade < 1.0 { if !pdf { scene.fill(Fill::NonZero, Affine::IDENTITY, panel().multiply_alpha(1.0 - fade), None, &box_); } animating = true; }
                        min_ui::paint::image(scene, &brush.clone().with_alpha(fade), Rect::new(x, y, x + dw, y + dh));
                        // a video at rest: its length, small, in the picture's lower right corner
                        if let Some(ms) = rec.get("kind").and_then(|k| k.as_str()).filter(|k| *k == "video").and_then(|_| rec.get("durMs")).and_then(|d| d.as_f64()) {
                            let t = fonts.layout(&crate::video::length(ms), Family::Sans, (11.0 * s) as f32, 600.0, Color::WHITE); let icon = fonts.icon("play", (11.0 * s) as f32, Color::WHITE); let iw = icon.as_ref().map(|i| i.width() as f64 + 5.0 * s).unwrap_or(0.0);
                            let q = Rect::new(x + dw - 8.0 * s - t.width() as f64 - iw - 14.0 * s, y + dh - 8.0 * s - t.height() as f64 - 6.0 * s, x + dw - 8.0 * s, y + dh - 8.0 * s);
                            if q.x0 > x && q.y0 > y { scene.fill(Fill::NonZero, Affine::IDENTITY, Color::BLACK.multiply_alpha(0.6 * fade), None, &RoundedRect::from_rect(q, 4.0 * s));
                                if let Some(i) = &icon { draw_layout(scene, i, Affine::translate((q.x0 + 7.0 * s, q.center().y - i.height() as f64 / 2.0))); }
                                draw_layout(scene, &t, Affine::translate((q.x0 + 7.0 * s + iw, q.y0 + 3.0 * s))); } }
                        // a picture made of another file (a Photoshop file, an SVG ...) says which, small, in its corner
                        if let Some(p) = pill { let t = fonts.layout(&p, Family::Sans, (10.5 * s) as f32, 600.0, text());
                            let q = Rect::new(x + 8.0 * s, y + dh - 8.0 * s - t.height() as f64 - 4.0 * s, x + 8.0 * s + t.width() as f64 + 12.0 * s, y + dh - 8.0 * s);
                            if q.y0 > y && q.x1 < x + dw { scene.fill(Fill::NonZero, Affine::IDENTITY, panel().multiply_alpha(0.85 * fade), None, &RoundedRect::from_rect(q, 4.0 * s)); draw_layout(scene, &t, Affine::translate((q.x0 + 6.0 * s, q.y0 + 2.0 * s))); } }
                        // what was drawn on the picture, or on this page of the PDF (row 325)
                        if !video { crate::ink::page_paint(scene, b.id, descriptor, &rec, r); }
                    }
                    View::Loading => if !pdf { scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &box_) },
                    View::Missing { name, looked } => words(scene, fonts, "Not found", &name, &looked),
                    View::Failed { name, why } => words(scene, fonts, "Cannot be shown", &name, &why),
                    // a file chip (row 320): an icon by the kind of file, its name, its size - or that it is missing
                    View::Other if rec.get("kind").and_then(|k| k.as_str()) == Some("file") => {
                        let st = media.file_state(descriptor); let chip = Rect::new(r.x0, r.y0 + 4.0 * s, r.x0 + r.width().min(440.0 * s), r.y1 - 4.0 * s);
                        scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(chip, 6.0 * s));
                        let ext = rec.get("ext").and_then(|k| k.as_str()).unwrap_or(""); let name = rec.get("name").and_then(|k| k.as_str()).unwrap_or("");
                        let slug = if st.dir { "folder-simple" } else { match ext { "zip" | "rar" | "7z" | "tar" | "gz" | "dmg" => "file-archive", "wav" | "mp3" | "aif" | "aiff" | "flac" | "m4a" | "ogg" => "file-audio", "txt" | "md" | "rtf" | "doc" | "docx" | "pages" | "odt" => "file-text", "xls" | "xlsx" | "csv" | "numbers" | "ods" => "file-xls", "ppt" | "pptx" | "key" => "file-ppt",
                            "rs" | "py" | "js" | "ts" | "json" | "xml" | "html" | "css" | "c" | "cpp" | "h" | "sh" | "toml" | "yaml" | "yml" => "file-code", _ => "file" } };
                        let tone = if st.found { text() } else { dim() };
                        if let Some(g) = fonts.icon(slug, (22.0 * s) as f32, tone).or_else(|| fonts.icon("file", (22.0 * s) as f32, tone)) { draw_layout(scene, &g, Affine::translate((chip.x0 + 12.0 * s, chip.center().y - g.height() as f64 / 2.0))); }
                        let tx = chip.x0 + 44.0 * s; let l = fonts.layout_fit(name, Family::Sans, (14.0 * s) as f32, 400.0, tone, chip.x1 - tx - 12.0 * s);
                        draw_layout(scene, &l, Affine::translate((tx, chip.y0 + 6.0 * s)));
                        let under = if !st.found { if st.path.is_some() { "Missing".to_string() } else { "Missing \u{2014} its volume is not mapped on this machine".to_string() } } else if st.dir { "Folder".to_string() } else { match st.size { Some(n) => format!("{}{}", bytes(n), if ext.is_empty() { String::new() } else { format!(" \u{00b7} {}", ext.to_uppercase()) }), None => ext.to_uppercase() } };
                        let l = fonts.layout_fit(&under, Family::Sans, (12.0 * s) as f32, 400.0, if st.found { dim() } else { conflict() }, chip.x1 - tx - 12.0 * s);
                        draw_layout(scene, &l, Affine::translate((tx, chip.y0 + 26.0 * s)));
                    }
                    View::Other => {
                        scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &box_);
                        let v = &rec;
                        let label = format!("{} \u{2014} {}", v.get("kind").and_then(|k| k.as_str()).unwrap_or("image"), v.get("name").and_then(|k| k.as_str()).or(v.get("src").and_then(|k| k.as_str())).unwrap_or(""));
                        let l = fonts.layout_fit(&label, Family::Sans, (12.0 * s) as f32, 400.0, dim(), r.width() - 24.0 * s);
                        draw_layout(scene, &l, Affine::translate((r.x0 + 12.0 * s, r.y0 + 10.0 * s)));
                    }
                }
                if pdf { scene.stroke(&Stroke::new(s.max(1.0)), Affine::IDENTITY, line(), None, &r); }
                annotate(scene, fonts, &over);
            }
            (Kind::Table { header_rows, .. }, _) => {
                for (i, row) in doc.children(Some(b.id)).iter().enumerate() {
                    let Some(rr) = layout.rect(doc, *row) else { continue }; let rr = rr + kurbo::Vec2::new(ox, oy);
                    let row_bg = match doc.get(*row).map(|x| &x.kind) { Some(Kind::Row { bg, .. }) => hex(bg), _ => None };
                    if let Some(c) = row_bg.or((i < *header_rows as usize).then_some(header())) { fill(scene, rr, c); }
                    for cell in doc.children(Some(*row)) {
                        let Some(cr) = layout.rect(doc, *cell) else { continue }; let cr = cr + kurbo::Vec2::new(ox, oy);
                        // a fill written with its strength (a pasted sheet's, row 644) is drawn as it is on light paper and as a tint on dark, where the text on it is light
                        if let Some(Kind::Cell { bg, .. }) = doc.get(*cell).map(|x| &x.kind) { if let Some(c) = hex(bg) { fill(scene, cr, if bg.len() == 9 && !light() { c.multiply_alpha(mn_layout::TINT) } else { c }); } }
                        scene.stroke(&Stroke::new(s.max(1.0)), Affine::IDENTITY, line(), None, &cr);
                    }
                }
            }
            (kind, Some(Part::Text { layout: text, dx, dy })) => {
                let (tx, ty) = (r.x0 + *dx as f64, r.y0 + *dy as f64);
                match kind {
                    Kind::Code { .. } => scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(r, 6.0 * s)),
                    Kind::Quote => fill(scene, Rect::new(r.x0 + 4.0 * s, r.y0, r.x0 + 7.0 * s, r.y1), line()),
                    // the marker is drawn, not typed: the bundled face has no hollow bullet
                    Kind::Bullet { depth } => { let c = kurbo::Circle::new((tx - 11.0 * s, ty + st.body as f64 * layout.scale as f64 * st.line_height as f64 * 0.5), 2.2 * s);
                        if depth % 2 == 0 { scene.fill(Fill::NonZero, Affine::IDENTITY, dim(), None, &c) } else { scene.stroke(&Stroke::new(1.2 * s), Affine::IDENTITY, dim(), None, &c) } }
                    Kind::Numbered { depth } => { let g = fonts.layout(&format!("{}.", number(doc, b.id, *depth)), Family::Sans, (st.body * layout.scale) as f32, 400.0, dim()); draw_layout(scene, &g, Affine::translate((tx - 6.0 * s - g.width() as f64, ty))); }
                    Kind::Task { state, .. } => {
                        let bx = Rect::new(tx - 20.0 * s, ty + 3.0 * s, tx - 6.0 * s, ty + 17.0 * s); let rr = RoundedRect::from_rect(bx, 3.0 * s);
                        match state { 0 => scene.stroke(&Stroke::new(1.5 * s), Affine::IDENTITY, dim(), None, &rr),
                            1 => { scene.stroke(&Stroke::new(1.5 * s), Affine::IDENTITY, accent(), None, &rr); fill(scene, Rect::new(bx.x0 + 3.0 * s, bx.center().y - s, bx.x1 - 3.0 * s, bx.center().y + s), accent()); }
                            _ => { scene.fill(Fill::NonZero, Affine::IDENTITY, accent(), None, &rr); let k = kurbo::BezPath::from_vec(vec![kurbo::PathEl::MoveTo((bx.x0 + 3.0 * s, bx.center().y).into()), kurbo::PathEl::LineTo((bx.x0 + 6.0 * s, bx.y1 - 3.5 * s).into()), kurbo::PathEl::LineTo((bx.x1 - 3.0 * s, bx.y0 + 3.5 * s).into())]); scene.stroke(&Stroke::new(1.8 * s), Affine::IDENTITY, Color::WHITE, None, &k); } }
                    }
                    _ => {}
                }
                // a typed column's cell (row 317, stage 3): a check is a box in the place of its hidden label; a timecode
                // that does not read as one is drawn dimmed; a chip takes its colour from its COLUMN's list
                let typed = if *kind == Kind::Paragraph { mn_edit::typed::typed_of(doc, b.id) } else { None };
                let boxed = matches!(&typed, Some(x) if x.kind == mn_doc::ColumnKind::Check);
                if boxed { let state = match mn_edit::typed::chosen(&b.text, &b.spans).as_deref() { Some("1") => 1, Some("2") => 2, _ => 0 }; check_mark(scene, check_box(tx, ty, s), state, s); }
                let faint = matches!(&typed, Some(x) if matches!(x.kind, mn_doc::ColumnKind::Timecode { fps } if !b.text.trim().is_empty() && mn_edit::typed::parse_timecode(&b.text, fps).is_none()));
                let listed = |id: &str| match &typed { Some(mn_edit::typed::Typed { kind: mn_doc::ColumnKind::Choice { options }, .. }) => options.iter().find(|o| o.id == id).and_then(|o| hex(&o.color)), _ => None };
                // behind the text: highlights and chips; over it: underlines and strike-throughs
                for sp in b.spans.as_slice().iter().filter(|_| !boxed) {
                    let rects = layout.range_rects(doc, b.id, sp.start, sp.end);
                    for q in rects { let q = q + kurbo::Vec2::new(ox, oy);
                        match &sp.mark {
                            Mark::Highlight(c) => { if let Some(c) = mn_layout::tint(c) { fill(scene, q, c) } }
                            Mark::Choice(payload) => { let v: serde_json::Value = serde_json::from_str(payload).unwrap_or_default(); let sel = v.get("v").and_then(|x| x.as_str()).unwrap_or("");
                                let c = v.get("o").and_then(|o| o.as_array()).and_then(|o| o.iter().find(|x| x.get("id").and_then(|i| i.as_str()) == Some(sel))).and_then(|o| o.get("c")).and_then(|c| c.as_str()).and_then(hex).unwrap_or(header());
                                let c = listed(sel).unwrap_or(c); let c = if light() { c.multiply_alpha(0.38) } else { c }; scene.fill(Fill::NonZero, Affine::IDENTITY, c, None, &RoundedRect::from_rect(q.inflate(5.0 * s, 0.0), 9.0 * s)); }
                            Mark::Code => scene.fill(Fill::NonZero, Affine::IDENTITY, panel(), None, &RoundedRect::from_rect(q.inflate(2.0 * s, 0.0), 3.0 * s)),
                            _ => {}
                        }
                    }
                }
                if faint { scene.push_layer(Fill::NonZero, peniko::Mix::Normal, 0.45, Affine::IDENTITY, &r); }
                if !boxed { draw_layout(scene, text, Affine::translate((tx, ty))); }
                if faint { scene.pop_layer(); }
                if let (Kind::Code { lang }, Some(copied)) = (kind, tools) { code_tools_paint(scene, fonts, r, lang, copied == Some(b.id), s); }
                for sp in b.spans.as_slice().iter().filter(|_| !boxed) {
                    let k = sp.mark.kind(); if !matches!(k, MarkKind::Underline | MarkKind::Link | MarkKind::Strike) { continue }
                    for q in layout.range_rects(doc, b.id, sp.start, sp.end) { let q = q + kurbo::Vec2::new(ox, oy);
                        let y = if k == MarkKind::Strike { q.y0 + q.height() * 0.56 } else { q.y1 - 3.0 * s };
                        scene.stroke(&Stroke::new(s.max(1.0)), Affine::IDENTITY, if k == MarkKind::Link { st.link } else { st.text }, None, &Line::new((q.x0, y), (q.x1, y))); }
                }
            }
            _ => {}
        }
    }
    for _ in clipped { scene.pop_layer(); }
    animating
}
