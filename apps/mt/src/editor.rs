//! The preset editor, in the right panel: a name, a format, what it aims at, or FFmpeg's settings in one field (the owner,
//! 2026-12-17: variables for the command, not its inputs and outputs), and what every delivery has. It holds a draft; nothing
//! changes until it is saved.
use kurbo::{Affine, Rect};
use min_theme::{tokens as t, Color};
use min_ui::{paint, Event, Family, Fonts, Key, KeyEvent, Named, NumberField, Picker, ScrollBar, Slider, Switch, TextArea, TextButton, TextField, Variant};
use mt_task::{delivery::{Aim, Alpha, Codec, Container, Delivery, Pad, ProRes, Size, Speed}, name, options, sound::SoundChoice, Rate};
use std::{sync::{atomic::{AtomicBool, Ordering::Relaxed}, mpsc, Arc}, time::{Duration, Instant}};
use vello::Scene;

const PRORES: [(ProRes, &str); 6] = [(ProRes::Proxy, "ProRes 422 Proxy"), (ProRes::Lt, "ProRes 422 LT"), (ProRes::Standard, "ProRes 422"), (ProRes::Hq, "ProRes 422 HQ"), (ProRes::P4444, "ProRes 4444"), (ProRes::P4444Xq, "ProRes 4444 XQ")];
const H264: usize = 6; const HEVC: usize = 7; const FFMPEG: usize = 8;
const KINDS: [(Container, &str); 3] = [(Container::Mp4, "MP4"), (Container::Mov, "QuickTime (.mov)"), (Container::Mkv, "Matroska (.mkv)")];
const SPEEDS: [(Speed, &str, &str); 5] = [(Speed::Faster, "Faster", "faster"), (Speed::Fast, "Fast", "fast"), (Speed::Medium, "Medium", "medium"), (Speed::Slow, "Slow, smaller files", "slow"), (Speed::Slower, "Slower", "slower")];
const SIZES: [(u32, u32); 5] = [(1920, 1080), (3840, 2160), (1080, 1920), (1080, 1350), (1080, 1080)];
// the pickers, the one-line fields, the number fields
const FORMAT: usize = 0; const KIND: usize = 1; const AIM: usize = 2; const SPEED: usize = 3; const SIZE: usize = 4; const SOUND: usize = 5; const ALPHA: usize = 6; const ENCODER: usize = 7;
const NAME: usize = 0; const AVERAGE: usize = 1; const MOST: usize = 2; const END: usize = 3; const FILE: usize = 4; const OPTIONS: usize = 5; const MEGA: usize = 6;
const QUALITY: usize = 0; const WIDTH: usize = 1; const HEIGHT: usize = 2; const KBPS: usize = 3; const HEAD: usize = 4; const TAIL: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Slot { Line(usize), Number(usize), Text }
#[derive(Clone, PartialEq, Debug)]
enum Tried { No, Soon(Instant), Now, Good, Bad(String) }
pub enum Out { None, Cancel, Save, SaveNew }
/// What the example of the file's name is made from.
pub struct Example { pub name: String, pub size: (u32, u32), pub rate: Rate, pub date: String }

pub struct Editor { pub from: Delivery, /// it may be saved over
    own: bool, held: bool, rate: Rate, pick: [Picker; 8], line: [TextField; 7], num: [NumberField; 6], slider: Slider, text: TextArea, dither: Switch, cancel: TextButton, save: TextButton, save_new: TextButton, more: bool, more_rect: Rect, bar: ScrollBar,
    order: Vec<Slot>, area: Rect, tried: Tried, asked: (String, String), left_out: Vec<String>, stop: Arc<AtomicBool>, tell: mpsc::Sender<(String, String, Result<(), String>)>, told: mpsc::Receiver<(String, String, Result<(), String>)>, wake: Arc<dyn Fn() + Send + Sync> }

/// The same encode as FFmpeg's settings, to go on from.
fn as_settings(d: &Delivery) -> (String, String) {
    let aimed = |c: &str, pix: &str, a: &Aim, s: &Speed| { let a = match a { Aim::Quality(q) => format!("-crf {q}"), Aim::Size(_) => "-crf 18".into(), Aim::Bitrate { average, max } => format!("-b:v {average}k -maxrate {max}k -bufsize {}k", max * 2) }; let pix = if d.pixels().is_some() { String::new() } else { format!(" -pix_fmt {pix}") }; format!("-c:v {c} {a} -preset {}{pix} {}", SPEEDS.iter().find(|x| x.0 == *s).map_or("medium", |x| x.2), d.options) };
    let (t, e) = match &d.encode {
        Codec::H264 { aim, speed } => (aimed("libx264", "yuv420p", aim, speed), d.extension()), Codec::Hevc { aim, speed } => (aimed("libx265", "yuv420p10le", aim, speed), d.extension()),
        Codec::Prores { profile } => (format!("-c:v prores_ks -profile:v {} -vendor apl0 {}", PRORES.iter().position(|p| p.0 == *profile).unwrap_or(3), if matches!(profile, ProRes::P4444 | ProRes::P4444Xq) { if d.keeps_alpha() { "-pix_fmt yuva444p10le" } else { "-pix_fmt yuv444p10le" } } else { "-pix_fmt yuv422p10le" }), "mov"),
        Codec::Other { encoder, .. } => (format!("-c:v {encoder} {}", d.options), d.extension()), Codec::Command { lines, extension } => (lines.clone(), extension.as_str()) };
    (t.trim().to_string(), e.to_string())
}
fn mbps(k: u32) -> String { let s = format!("{:.2}", k as f64 / 1000.0); s.trim_end_matches('0').trim_end_matches('.').to_string() }
fn kbps(s: &str) -> Option<u32> { s.trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v > 0.0 && *v <= 2000.0).map(|v| (v * 1000.0).round() as u32) }

impl Editor {
    pub fn new(d: &Delivery, own: bool, held: bool, rate: Rate, own_tail: Pad, wake: Arc<dyn Fn() + Send + Sync>) -> Editor {
        let p = |v: Vec<&str>, i: usize| Picker::new(v.into_iter().map(String::from).collect(), i); let line = |mono: bool, text: &str, hint: &str| { let mut f = TextField::new(if mono { Family::Mono } else { Family::Sans }, if mono { t::CODE_SIZE_S } else { t::FONT_SIZE_75 }); f.placeholder = hint.into(); f.set_text(text); f };
        let (aim, speed, format) = match &d.encode { Codec::H264 { aim, speed } => (*aim, *speed, H264), Codec::Hevc { aim, speed } => (*aim, *speed, HEVC), Codec::Prores { profile } => (Aim::Quality(18), Speed::Medium, PRORES.iter().position(|x| x.0 == *profile).unwrap_or(3)), _ => (Aim::Quality(18), Speed::Medium, FFMPEG) };
        let (q, (a, m)) = match aim { Aim::Quality(q) => (q, (20_000, 40_000)), Aim::Bitrate { average, max } => (18, (average, max)), Aim::Size(_) => (18, (20_000, 40_000)) }; let mega = if let Aim::Size(k) = aim { k } else { 25_000 }; let (w, h) = match d.size { Size::Fixed { width, height } => (width, height), _ => (1920, 1080) };
        let mut formats: Vec<&str> = PRORES.iter().map(|x| x.1).collect(); formats.extend(["H.264", "HEVC", "FFmpeg settings"]); let mut sizes = vec!["As it is".to_string()]; sizes.extend(SIZES.iter().map(|s| format!("{} x {}", s.0, s.1))); sizes.push("Other\u{2026}".into()); let size = if d.size == Size::Source { 0 } else { SIZES.iter().position(|s| *s == (w, h)).map_or(SIZES.len() + 1, |i| i + 1) };
        let mut text = TextArea::new(Family::Mono, t::CODE_SIZE_S); text.placeholder = "-c:v libx264 -crf 18 -vf scale=1280:-2".into(); let mut end = "mp4".to_string(); if format == FFMPEG { let (t, e) = as_settings(d); text.set_text(&t); end = e; }
        let (tell, told) = mpsc::channel(); let n = |v: i64, a, b| NumberField::new(v, a, b, 1);
        let mut e = Editor { from: d.clone(), own, held, rate, pick: [p(formats, format), p(KINDS.iter().map(|k| k.1).collect(), KINDS.iter().position(|k| k.0 == d.container()).unwrap_or(0)), p(vec!["Quality", "Bitrate", "File size"], match aim { Aim::Quality(_) => 0, Aim::Bitrate { .. } => 1, Aim::Size(_) => 2 }), p(SPEEDS.iter().map(|s| s.1).collect(), SPEEDS.iter().position(|s| s.0 == speed).unwrap_or(2)), Picker::new(sizes, size), p(super::ui::SOUNDS.iter().map(|s| s.1).collect(), super::ui::SOUNDS.iter().position(|s| s.0 == d.sound).unwrap_or(0)), p(vec!["Keep", "Flatten over black"], !d.keeps_alpha() as usize), p(vec!["Best quality", "Faster"], d.faster as usize)],
            line: [line(false, &d.name, "Name"), line(true, &mbps(a), ""), line(true, &mbps(m), ""), line(true, &end, "mp4"), line(true, &d.file_name, name::DEFAULT_PATTERN), line(true, if format == FFMPEG { "" } else { &d.options }, ""), line(true, &mbps(mega), "25")], num: [n(q as i64, 1, 51), n(w as i64, 16, 16_384), n(h as i64, 16, 16_384), n(d.sound_kbps.unwrap_or(0) as i64, 0, 3_000).zero_label("Auto"), n(d.head.frames(rate), 0, 14_400), n(d.tail.unwrap_or(own_tail).frames(rate), 0, 14_400)],
            slider: Slider::new(Self::of_quality(q as i64)), text, dither: Switch::new(d.dither), cancel: TextButton::new("Cancel", Variant::Secondary).size_s(), save: TextButton::new("Save", Variant::Primary).size_s(), save_new: TextButton::new("Save as New", Variant::Secondary).size_s(), more: false, more_rect: Rect::ZERO, bar: ScrollBar::default(), order: vec![], area: Rect::ZERO, tried: Tried::No, asked: Default::default(), left_out: vec![], stop: Arc::new(AtomicBool::new(false)), tell, told, wake };
        e.typed_on(); e
    }
    /// To the right is better: x264 counts the other way round.
    fn of_quality(q: i64) -> f32 { (51 - q) as f32 / 50.0 }
    fn ffmpeg(&self) -> bool { self.pick[FORMAT].selected == FFMPEG }
    fn whole(&self) -> bool { self.ffmpeg() && options::is_whole(self.text.text()) }
    /// What it would be saved as. The error is a sentence.
    pub fn draft(&self) -> Result<Delivery, String> {
        let f = self.pick[FORMAT].selected; let mut d = self.from.clone(); d.name = self.line[NAME].text().trim().into(); let kind = KINDS[self.pick[KIND].selected].0;
        let aim = if self.pick[AIM].selected == 0 { Aim::Quality(self.num[QUALITY].value as u8) } else if self.pick[AIM].selected == 2 { let t = self.line[MEGA].text().trim().to_uppercase(); Aim::Size(t.trim_end_matches("MB").trim().replace(',', ".").parse::<f64>().ok().filter(|v| *v > 0.0 && *v < 1e6).map(|v| (v * 1000.0) as u32).ok_or("The file size is a number of megabytes, such as 25.")?) } else { Aim::Bitrate { average: kbps(self.line[AVERAGE].text()).ok_or("The average bitrate is a number of megabits, such as 20.")?, max: kbps(self.line[MOST].text()).ok_or("The maximum bitrate is a number of megabits, such as 40.")? } }; let speed = SPEEDS[self.pick[SPEED].selected].0;
        d.options = if f == H264 || f == HEVC { self.line[OPTIONS].text().trim().into() } else { String::new() }; d.holder = None;
        d.encode = match f { H264 => Codec::H264 { aim, speed }, HEVC => Codec::Hevc { aim, speed }, FFMPEG => { let x = options::typed(self.text.text())?; Codec::Command { lines: x.text, extension: self.line[END].text().trim().trim_start_matches('.').to_lowercase() } } i => Codec::Prores { profile: PRORES[i].0 } }; if (f == H264 || f == HEVC) && kind != Container::Mp4 { d.holder = Some(kind); }
        d.size = match self.pick[SIZE].selected { 0 => Size::Source, i if i <= SIZES.len() => Size::Fixed { width: SIZES[i - 1].0, height: SIZES[i - 1].1 }, _ => Size::Fixed { width: self.num[WIDTH].value as u32, height: self.num[HEIGHT].value as u32 } };
        d.faster = (f == H264 || f == HEVC) && self.pick[ENCODER].selected == 1;
        let keep = self.pick[ALPHA].selected == 0; d.alpha = match f { 4 | 5 if !keep => Some(Alpha::Flatten), HEVC if keep => Some(Alpha::Keep), _ => None };
        d.sound = super::ui::SOUNDS[self.pick[SOUND].selected].0; d.sound_kbps = Some(self.num[KBPS].value as u32).filter(|k| *k > 0);
        // seconds stay seconds where nobody touched them
        let pad = |new: i64, old: Option<Pad>| if old.is_some_and(|o| o.frames(self.rate) == new) { old } else { Some(Pad::Frames(new as u32)) }; d.head = pad(self.num[HEAD].value, Some(self.from.head)).unwrap_or(Pad::NONE); if self.from.tail.is_some() || self.num[TAIL].value != 0 { d.tail = pad(self.num[TAIL].value, self.from.tail); }
        if d.is_whole_command() { d.size = Size::Source; d.sound = SoundChoice::AsIs; d.sound_kbps = None; d.head = Pad::NONE; d.tail = None; }
        d.dither = self.dither.on; d.file_name = self.line[FILE].text().trim().into(); if d.file_name.is_empty() { d.file_name = name::DEFAULT_PATTERN.into(); } d.check()?; Ok(d)
    }
    /// Settings changed: they are tried half a second after the last key.
    fn typed_on(&mut self) { self.stop.store(true, Relaxed); self.tried = if self.ffmpeg() && !self.held && !self.text.text().trim().is_empty() { Tried::Soon(Instant::now() + Duration::from_millis(500)) } else { Tried::No }; }
    /// A whole line of FFmpeg loses what is the application's as soon as it is pasted.
    fn take_line(&mut self, text: &str) -> bool { match options::typed(text) { Ok(x) if x.extension.is_some() || x.text != text.trim() => { self.text.set_text(&x.text); if let Some(e) = x.extension { self.line[END].set_text(&e); } self.left_out = x.left_out; true } _ => false } }
    /// Time goes by: start a try that is due, take in its answer. True: draw.
    pub fn tick(&mut self, now: Instant) -> bool {
        let mut dirty = false; while let Ok((a, b, r)) = self.told.try_recv() { if (a, b) == self.asked && self.tried == Tried::Now { self.tried = match r { Ok(()) => Tried::Good, Err(e) => Tried::Bad(e) }; dirty = true; } }
        if let Tried::Soon(at) = self.tried && now >= at {
            dirty = true; match self.draft_command() { Err(e) => self.tried = Tried::Bad(e), Ok((l, x)) => { self.tried = Tried::Now; self.asked = (l.clone(), x.clone()); self.stop = Arc::new(AtomicBool::new(false)); let (stop, tell, wake) = (self.stop.clone(), self.tell.clone(), self.wake.clone()); std::thread::spawn(move || { let r = mt_encode::command::try_settings(&l, &x, &stop); if !stop.load(Relaxed) { let _ = tell.send((l, x, r)); wake(); } }); } }
        }
        dirty
    }
    fn draft_command(&self) -> Result<(String, String), String> { let x = options::typed(self.text.text())?; let e = self.line[END].text().trim().trim_start_matches('.').to_lowercase(); options::check_command(&x.text, &e)?; Ok((x.text, e)) }
    pub fn animating(&self, now: Instant) -> bool { matches!(self.tried, Tried::Soon(_)) || self.bar.animating(now) || self.text.animating(now) || self.slider.animating(now) || self.pick.iter().any(|p| p.animating(now)) || [&self.cancel, &self.save, &self.save_new].iter().any(|b| b.animating(now)) }

    // ---- input ---------------------------------------------------------------------------------------------------------
    fn focused(&self) -> Option<Slot> { if self.text.focused { return Some(Slot::Text) } if let Some(i) = self.line.iter().position(|f| f.focused) { return Some(Slot::Line(i)) } self.num.iter().position(|n| n.focused()).map(Slot::Number) }
    fn number_is(&mut self, i: usize) { if i == QUALITY { self.slider.value = Self::of_quality(self.num[QUALITY].value); } }
    pub fn is_typed_in(&self) -> bool { self.focused().is_some() }
    fn leave(&mut self) { for f in &mut self.line { f.focused = false; } self.text.focused = false; for i in 0..self.num.len() { if self.num[i].blur().is_some() { self.number_is(i); } } }
    fn go_to(&mut self, s: Slot, fonts: &mut Fonts) { self.leave(); match s { Slot::Text => self.text.focused = true, Slot::Line(i) => { self.line[i].focused = true; self.line[i].select_all(fonts); } Slot::Number(i) => { self.num[i].field.focused = true; self.num[i].field.select_all(fonts); } } }
    fn picked(&mut self, i: usize, before: usize) {
        if i != FORMAT { return } let f = self.pick[FORMAT].selected; if f != before { self.pick[ALPHA].selected = (f == HEVC) as usize; }
        if self.ffmpeg() && self.text.text().trim().is_empty() { let mut d = self.from.clone(); let now = self.pick[FORMAT].selected; self.pick[FORMAT].selected = before; if let Ok(x) = self.draft() { d = x; } self.pick[FORMAT].selected = now; let (t, e) = as_settings(&d); self.text.set_text(&t); self.line[END].set_text(&e); } self.typed_on();
    }
    pub fn has_menu(&self) -> bool { self.pick.iter().any(|p| p.is_open()) }
    pub fn close_menu(&mut self) { for p in &mut self.pick { p.close(); } }
    pub fn event(&mut self, e: &Event, now: Instant, fonts: &mut Fonts, bounds: Rect, s: f64) -> Out {
        if let Some(i) = self.pick.iter().position(|p| p.is_open()) { let before = self.pick[i].selected; if self.pick[i].event(e, now, fonts, bounds, s).0.is_some() { self.picked(i, before); } return Out::None }
        if self.cancel.event(e, now).0 { return Out::Cancel } if self.save.event(e, now).0 { self.leave(); return Out::Save } if self.save_new.event(e, now).0 { self.leave(); return Out::SaveNew }
        if self.bar.event(e, now).1 { return Out::None } let down = matches!(e, Event::Down { .. });
        // what is scrolled out of sight is not pressed
        if down && e.pos().is_some_and(|(x, y)| !self.area.contains(kurbo::Point::new(x, y))) { self.leave(); return Out::None }
        for i in 0..self.pick.len() { if self.pick[i].rect != Rect::ZERO { self.pick[i].event(e, now, fonts, bounds, s); } }
        for i in 0..self.num.len() { if self.num[i].rect != Rect::ZERO && self.num[i].event(e, fonts).0.is_some() { self.number_is(i); } } for f in &mut self.line { if f.rect != Rect::ZERO { f.pointer(e, fonts); } else { f.focused = false; } }
        if self.text.rect != Rect::ZERO { self.text.pointer(e, fonts); if down && let Some((x, y)) = e.pos() && !self.text.hit(x, y) { self.text.focused = false; } }
        if self.slider.rect != Rect::ZERO && let (Some(v), _) = self.slider.event(e, now, s) { self.num[QUALITY].blur(); self.num[QUALITY].set(51 - (v * 50.0).round() as i64); }
        if self.dither.rect != Rect::ZERO { self.dither.event(e, now); }
        if let Event::Down { x, y, button: min_ui::Button::Primary } = *e && self.more_rect.contains(kurbo::Point::new(x, y)) { self.more = !self.more; } Out::None
    }
    pub fn wheel(&mut self, x: f64, y: f64, dy: f64, fonts: &mut Fonts, now: Instant) { if let Some(p) = self.pick.iter_mut().find(|p| p.is_open()) { p.wheel(-dy); return } if self.text.rect != Rect::ZERO && self.text.hit(x, y) && self.text.overflows(fonts) { self.text.wheel(x, y, -dy, fonts); } else { self.bar.wheel(-dy, now); } }
    pub fn copy(&mut self, cut: bool, fonts: &mut Fonts) -> Option<String> { let r = match self.focused()? { Slot::Text => self.text.copy(cut, fonts), Slot::Line(i) => self.line[i].copy(cut, fonts), Slot::Number(i) => self.num[i].field.copy(cut, fonts) }; if cut && matches!(self.focused(), Some(Slot::Text | Slot::Line(END))) { self.typed_on(); } r }
    pub fn paste(&mut self, text: &str, fonts: &mut Fonts) {
        match self.focused() { None => {} Some(Slot::Line(i)) => { self.line[i].paste(text, fonts); if i == END { self.typed_on(); } } Some(Slot::Number(i)) => { self.num[i].field.paste(text, fonts); }
            Some(Slot::Text) => { if !(text.contains("ffmpeg") || options::is_whole(text)) || !self.take_line(text) { self.text.paste(text, fonts); } self.typed_on(); } }
    }
    pub fn key(&mut self, k: &KeyEvent, fonts: &mut Fonts) -> Out {
        if k.cmd && let Key::Char(c) = &k.key && c.eq_ignore_ascii_case("s") { self.leave(); return if self.own { Out::Save } else { Out::SaveNew } }
        if k.key == Key::Named(Named::Escape) { if self.has_menu() { self.close_menu(); } else if self.focused().is_some() { self.leave(); } else { return Out::Cancel } return Out::None }
        let at = self.focused();
        if k.key == Key::Named(Named::Tab) { if self.order.is_empty() { return Out::None } let n = self.order.len(); let i = at.and_then(|a| self.order.iter().position(|o| *o == a)); let to = match i { Some(i) if k.shift => (i + n - 1) % n, Some(i) => (i + 1) % n, None => 0 }; self.go_to(self.order[to], fonts); return Out::None }
        match at { None => {} Some(Slot::Text) => { let before = self.text.text().len(); let r = self.text.key(k, fonts); if r == min_ui::FieldResponse::Changed || before != self.text.text().len() { self.left_out.clear(); self.typed_on(); } } Some(Slot::Number(i)) => { if self.num[i].key(k, fonts).is_some() { self.number_is(i); } }
            Some(Slot::Line(i)) => match self.line[i].key(k, fonts) { min_ui::FieldResponse::Accepted => self.leave(), min_ui::FieldResponse::Changed if i == END => self.typed_on(), _ => {} } }
        Out::None
    }

    // ---- drawing --------------------------------------------------------------------------------------------------------
    fn words(fonts: &mut Fonts, scene: &mut Scene, text: &str, x: f64, y: f64, c: Color, max: f64, s: f64) -> f64 { let l = fonts.layout_width(text, Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(c), Some(max as f32)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x, y))); l.height() as f64 }
    /// `about`: what the name's example is made from, for a size the draft gives.
    pub fn paint(&mut self, scene: &mut Scene, fonts: &mut Fonts, v: Rect, s: f64, now: Instant, about: &dyn Fn(&Delivery) -> Example) {
        let (ink, sub, bad) = (t::NEUTRAL_CONTENT_COLOR_DEFAULT, t::NEUTRAL_SUBDUED_CONTENT_COLOR_DEFAULT, t::NEGATIVE_CONTENT_COLOR_DEFAULT); let pad = 16.0 * s; let foot = 52.0 * s; let draft = self.draft(); let (x0, x1) = (v.x0 + pad, v.x1 - pad); let fx = v.x0 + 124.0 * s; let fh = t::FIELD_HEIGHT_S as f64 * s; let step = 34.0 * s; let wide = x1 - x0;
        self.area = Rect::new(v.x0, v.y0, v.x1, v.y1 - foot); let top = v.y0 + 14.0 * s - self.bar.offset; let mut y = top; scene.push_clip_layer(peniko::Fill::NonZero, Affine::IDENTITY, &self.area);
        for r in self.pick.iter_mut().map(|p| &mut p.rect).chain(self.line.iter_mut().map(|f| &mut f.rect)).chain(self.num.iter_mut().map(|n| &mut n.rect)) { *r = Rect::ZERO; } self.text.rect = Rect::ZERO; self.slider.rect = Rect::ZERO; self.dither.rect = Rect::ZERO; self.more_rect = Rect::ZERO; self.order.clear();
        let (f, whole) = (self.pick[FORMAT].selected, self.whole()); let x26 = f == H264 || f == HEVC;
        let label = |fonts: &mut Fonts, scene: &mut Scene, text: &str, y: f64| { let l = fonts.layout(text, Family::Sans, t::DETAIL_SIZE_M * s as f32, t::FONT_WEIGHT_REGULAR as f32, paint::color(sub)); min_ui::fonts::draw_layout(scene, &l, Affine::translate((x0, y + (fh - l.height() as f64) / 2.0))); };
        macro_rules! pick { ($name:expr, $i:expr) => {{ label(fonts, scene, $name, y); let p = &mut self.pick[$i]; p.rect = Rect::new(fx, y, x1, y + fh); p.paint(scene, fonts, s, now); y += step; }} }
        macro_rules! line { ($name:expr, $i:expr, $w:expr, $after:expr) => {{ label(fonts, scene, $name, y); let e = if $w > 0.0 { fx + $w * s } else { x1 }; self.line[$i].layout(fonts, Rect::new(fx, y, e, y + fh), s); self.line[$i].paint(scene, fonts, s); self.order.push(Slot::Line($i)); Self::words(fonts, scene, $after, e + 10.0 * s, y + fh / 2.0 - 7.0 * s, sub, 80.0 * s, s); y += step; }} }
        macro_rules! num { ($i:expr, $x:expr, $w:expr) => {{ self.num[$i].layout(fonts, Rect::new($x, y, $x + $w * s, y + fh), s); self.num[$i].paint(scene, fonts, s); self.order.push(Slot::Number($i)); }} }
        line!("Name", NAME, 0.0, ""); pick!("Format", FORMAT);
        if f == FFMPEG {
            let h = 118.0 * s; self.text.layout(fonts, Rect::new(x0, y, x1, y + h), s); self.text.paint(scene, fonts, s); self.order.push(Slot::Text); y += h + 8.0 * s;
            let (said, c) = if self.held { ("This came from somebody else. It is tried and run once you have allowed it, at Start.".to_string(), sub) } else { match &self.tried { Tried::Bad(e) => (e.clone(), bad), Tried::Soon(_) | Tried::Now => ("Trying it\u{2026}".into(), sub), _ if self.text.text().trim().is_empty() => ("Type or paste what FFmpeg should do. The files, the trim and the folder are the application's.".into(), sub),
                _ if whole => ("FFmpeg runs this as it is written.".into(), sub), Tried::Good => ("FFmpeg takes this. Filters in it are not shown in Result.".into(), sub), _ => (String::new(), sub) } };
            if !said.is_empty() { y += Self::words(fonts, scene, &said, x0, y, c, wide, s) + 8.0 * s; } if !self.left_out.is_empty() { y += Self::words(fonts, scene, &format!("Left out, because it is about reading the file: {}", self.left_out.join(", ")), x0, y, sub, wide, s) + 8.0 * s; }
            if whole { let k = if options::knows_trim(self.text.text()) { "Black, sizes and sound are up to it." } else { "Black, sizes and sound are up to it, and so is the trim: without {start} and {duration} it takes the whole file." }; y += Self::words(fonts, scene, k, x0, y, sub, wide, s) + 8.0 * s; }
            let (h, l) = (18.0 * s, fonts.icon(if self.more { "caret-down" } else { "caret-right" }, 12.0 * s as f32, paint::color(sub))); self.more_rect = Rect::new(x0, y, x1, y + h); if let Some(l) = l { min_ui::fonts::draw_layout(scene, &l, Affine::translate((x0, y + (h - l.height() as f64) / 2.0))); } Self::words(fonts, scene, "Several passes, or a second file", x0 + 18.0 * s, y + 2.0 * s, sub, wide, s); y += h + 4.0 * s;
            if self.more { y += Self::words(fonts, scene, "Write the whole command, one line for each pass, and name the files with {input} and {output}. {start} and {duration} are the trim in seconds, {first}, {last} and {frames} the same in frames, {temp} a folder for its own files, {name} the file's name.", x0, y, sub, wide, s) + 4.0 * s; } y += 8.0 * s;
            line!("File type", END, 84.0, "");
        }
        if f == 4 || f == 5 || f == HEVC { pick!("Alpha", ALPHA); if f == HEVC && self.pick[ALPHA].selected == 0 { y += Self::words(fonts, scene, "Files with alpha are made 8-bit by Apple\u{2019}s encoder, on a Mac. Speed does not apply to them.", fx, y - 4.0 * s, sub, x1 - fx, s) + 4.0 * s; } }
        if x26 { pick!("File type", KIND); pick!("Aim for", AIM);
            if self.pick[AIM].selected == 0 { label(fonts, scene, "Quality", y); num!(QUALITY, x1 - 64.0 * s, 64.0); self.slider.rect = Rect::new(fx - 6.0 * s, y, x1 - 72.0 * s, y + fh); self.slider.paint(scene, s, now); y += step; y += Self::words(fonts, scene, "A lower number looks better and takes more room. 18 is hard to tell from the original.", fx, y - 4.0 * s, sub, x1 - fx, s) + 4.0 * s; }
            else if self.pick[AIM].selected == 2 { line!("At most", MEGA, 84.0, "MB"); y += Self::words(fonts, scene, "Each file gets the best picture that fits. Most are made twice, and each is checked.", fx, y - 4.0 * s, sub, x1 - fx, s) + 4.0 * s; }
            else { line!("Average", AVERAGE, 84.0, "Mbps"); line!("At most", MOST, 84.0, "Mbps"); }
            let own = f == HEVC && self.pick[ALPHA].selected == 0;
            if !own { pick!("Encoder", ENCODER); if self.pick[ENCODER].selected == 1 { y += Self::words(fonts, scene, "This computer\u{2019}s own encoder: Apple\u{2019}s on a Mac, the graphics card\u{2019}s on Windows. Several times as quick; the files can be a little larger for the same look. A computer without one makes the file the usual way.", fx, y - 4.0 * s, sub, x1 - fx, s) + 4.0 * s; } }
            if own || self.pick[ENCODER].selected == 0 { pick!("Speed", SPEED); } else { self.pick[SPEED].rect = Rect::ZERO; } if !self.from.options.is_empty() { line!("Encoder options", OPTIONS, 0.0, ""); } }
        if !whole {
            y += 6.0 * s; paint::hline(scene, x0, x1, y - 4.0 * s, s, t::DIVIDER_COLOR); y += 8.0 * s; pick!("Size", SIZE); if self.pick[SIZE].selected > SIZES.len() { num!(WIDTH, fx, 78.0); num!(HEIGHT, fx + 86.0 * s, 78.0); y += step; }
            pick!("Sound", SOUND); if x26 && KINDS[self.pick[KIND].selected].0 == Container::Mp4 && super::ui::SOUNDS[self.pick[SOUND].selected].0 != SoundChoice::Silent { label(fonts, scene, "Sound bitrate", y); num!(KBPS, fx, 84.0); Self::words(fonts, scene, "kbps", fx + 94.0 * s, y + fh / 2.0 - 7.0 * s, sub, 80.0 * s, s); y += step; }
            for (n, i) in [("Black before", HEAD), ("Black after", TAIL)] { label(fonts, scene, n, y); num!(i, fx, 84.0); Self::words(fonts, scene, "frames", fx + 94.0 * s, y + fh / 2.0 - 7.0 * s, sub, 80.0 * s, s); y += step; }
            if f == H264 { label(fonts, scene, "Dithering", y); let (w, h) = Switch::size(s); self.dither.rect = Rect::new(fx, y + (fh - h) / 2.0, fx + w, y + (fh + h) / 2.0); self.dither.paint(scene, s, now); y += step; }
        }
        y += 6.0 * s; paint::hline(scene, x0, x1, y - 4.0 * s, s, t::DIVIDER_COLOR); y += 8.0 * s; line!("File name", FILE, 0.0, "");
        if let Ok(d) = &draft { let e = about(d); let n = name::fill(&d.file_name, &name::Values { name: &e.name, delivery: &d.name, width: e.size.0, height: e.size.1, rate: e.rate, date: &e.date }); y += Self::words(fonts, scene, &format!("{n}.{}", d.extension()), x0, y, ink, wide, s) + 4.0 * s; } y += Self::words(fonts, scene, &format!("It can use {}.", name::TOKENS.map(|t| format!("{{{t}}}")).join(" ")), x0, y, sub, wide, s) + 10.0 * s;
        let empty = f == FFMPEG && self.text.text().trim().is_empty(); if let Err(e) = &draft && !empty && !matches!(&self.tried, Tried::Bad(b) if b == e) { y += Self::words(fonts, scene, e, x0, y, bad, wide, s) + 10.0 * s; }
        scene.pop_layer(); self.bar.set(self.area, y - top + 28.0 * s, s); self.bar.paint(scene, now);
        let cy = v.y1 - foot / 2.0; paint::hline(scene, v.x0, v.x1, v.y1 - foot, s, t::DIVIDER_COLOR); self.save.enabled = self.own && draft.is_ok(); self.save_new.enabled = draft.is_ok(); let mut e = x1;
        self.save_new.variant = if self.own { Variant::Secondary } else { Variant::Primary }; for (b, on) in [(&mut self.save, self.own), (&mut self.save_new, true), (&mut self.cancel, true)] { if !on { b.rect = Rect::ZERO; continue } let (w, h) = b.measure(fonts, s); b.rect = Rect::new(e - w, cy - h / 2.0, e, cy + h / 2.0); b.paint(scene, fonts, s, now); e -= w + 8.0 * s; }
    }
    pub fn paint_menus(&mut self, scene: &mut Scene, fonts: &mut Fonts, s: f64) { for p in &self.pick { p.paint_menu(scene, fonts, s); } }
    /// Scripted looks: a control by its name.
    pub fn demo(&mut self, what: &str, v: &str, fonts: &mut Fonts) {
        let pick = ["format", "type", "aim", "speed", "size", "sound", "alpha", "encoder"].iter().position(|w| *w == what); let line = ["name", "average", "most", "end", "file", "options", "mega"].iter().position(|w| *w == what); let num = ["quality", "width", "height", "kbps", "head", "tail"].iter().position(|w| *w == what);
        if let Some(i) = pick { let b = self.pick[i].selected; self.pick[i].select_text(v); self.picked(i, b); } else if let Some(i) = line { self.line[i].set_text(v); if i == END { self.typed_on(); } } else if let Some(i) = num { self.num[i].set(v.parse().unwrap_or(0)); self.number_is(i); } else { match what { "paste" => { self.go_to(Slot::Text, fonts); self.text.set_text(""); self.paste(v, fonts); } "more" => self.more = !self.more, "scroll" => { self.bar.wheel(v.parse().unwrap_or(0.0), Instant::now()); } "say" => eprintln!("MT_DEMO: {:?} {:?}", self.tried, self.draft()), _ => eprintln!("MT_DEMO: edit {what}?") } }
    }
}
impl Drop for Editor { fn drop(&mut self) { self.stop.store(true, Relaxed); } }
