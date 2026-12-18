//! A delivery: one kind of output, saved as JSON, imported, exported, shared. It holds settings only, never a command for
//! FFmpeg, so a stranger's file can do nothing but encode. Keys this version does not know are kept when it is saved again.
use crate::{name, sound::SoundChoice, Rate};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The newest format this version writes and reads.
pub const FORMAT: u32 = 1;

/// A length of padding. Seconds count as timecode does: one second at 23.976 is 24 frames.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pad { Frames(u32), Seconds(f64) }
impl Pad {
    pub const NONE: Pad = Pad::Frames(0);
    pub fn frames(self, rate: Rate) -> i64 { match self { Pad::Frames(n) => n as i64, Pad::Seconds(s) => (s.max(0.0) * rate.as_f64().round()).round() as i64 } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProRes { Proxy, Lt, Standard, Hq, #[serde(rename = "4444")] P4444, #[serde(rename = "4444xq")] P4444Xq }
impl ProRes {
    /// The four characters a QuickTime file names the codec by.
    pub fn fourcc(self) -> &'static str { match self { ProRes::Proxy => "apco", ProRes::Lt => "apcs", ProRes::Standard => "apcn", ProRes::Hq => "apch", ProRes::P4444 => "ap4h", ProRes::P4444Xq => "ap4x" } }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Speed { Faster, Fast, Medium, Slow, Slower }

/// What an encoder aims at: how good it looks (lower is better, as x264 and x265 count), or how much a second takes, in kilobits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Aim { Quality(u8), Bitrate { average: u32, max: u32 }, /// the finished file is never larger than this many times 1000 bytes
    Size(u32) }
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "codec", rename_all = "snake_case")]
pub enum Codec {
    Prores { profile: ProRes },
    /// 8-bit 4:2:0, unless the options name other pixels
    H264 { aim: Aim, speed: Speed },
    /// 10-bit 4:2:0, unless the options name other pixels
    Hevc { aim: Aim, speed: Speed },
    /// any encoder of our FFmpeg, by its name; everything about it is in the options
    Other { encoder: String, container: Container },
    /// FFmpeg's program: settings the application puts the files around (`options::settings`), or whole lines run as written
    /// (`options::expand`), one for each run
    Command { lines: String, extension: String },
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container { Mov, Mp4, Mkv, Mxf }
impl Container {
    pub fn extension(self) -> &'static str { match self { Container::Mov => "mov", Container::Mp4 => "mp4", Container::Mkv => "mkv", Container::Mxf => "mxf" } }
    /// The name FFmpeg writes it by.
    pub fn format(self) -> &'static str { match self { Container::Mkv => "matroska", c => c.extension() } }
    pub fn of(extension: &str) -> Option<Container> { [Container::Mov, Container::Mp4, Container::Mkv, Container::Mxf].into_iter().find(|c| c.extension() == extension).or((extension == "m4v").then_some(Container::Mp4)) }
}

/// What becomes of a picture's alpha, in the formats that can hold it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alpha { Keep, /// over black
    Flatten }
/// The output's size: the source's own, or a fixed one the picture is fitted into.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Size { #[default] Source, Fixed { width: u32, height: u32 } }

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Delivery {
    pub format: u32,
    pub id: String,
    pub name: String,
    pub encode: Codec,
    #[serde(default)] pub size: Size,
    #[serde(default)] pub sound: SoundChoice,
    /// the file's color is applied (`task::Look`); false: the picture stays as the file has it
    #[serde(default = "yes", rename = "apply_color")] pub color: bool,
    /// black before the program
    #[serde(default = "no_pad")] pub head: Pad,
    /// black after it; not said = the person's own setting
    #[serde(default, skip_serializing_if = "Option::is_none")] pub tail: Option<Pad>,
    /// used only where more than 8 bits become 8
    #[serde(default = "yes")] pub dither: bool,
    /// another kind of file than the format's usual one
    #[serde(default, skip_serializing_if = "Option::is_none")] pub holder: Option<Container>,
    /// the encoder's options, as FFmpeg writes them
    #[serde(default, skip_serializing_if = "String::is_empty")] pub options: String,
    /// not said: ProRes 4444 keeps it, HEVC does not
    #[serde(default, skip_serializing_if = "Option::is_none")] pub alpha: Option<Alpha>,
    /// where the sound is compressed: kilobits a second, all channels; not said = 160 for each channel
    #[serde(default, skip_serializing_if = "Option::is_none")] pub sound_kbps: Option<u32>,
    /// H.264 and HEVC by the computer's own encoder - Apple's, the graphics card's - where it has one
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub faster: bool,
    #[serde(default = "default_pattern")] pub file_name: String,
    /// what a newer version wrote and this one does not know
    #[serde(flatten)] pub other: Map<String, Value>,
}
fn no_pad() -> Pad { Pad::NONE }
fn yes() -> bool { true }
fn default_pattern() -> String { name::DEFAULT_PATTERN.into() }

impl Delivery {
    pub fn new(name: &str, encode: Codec) -> Delivery {
        Delivery { format: FORMAT, id: uuid::Uuid::new_v4().to_string(), name: name.into(), encode, size: Size::Source, sound: SoundChoice::AsIs, color: true, head: Pad::NONE, tail: None, dither: true, holder: None, options: String::new(), alpha: None, sound_kbps: None, faster: false, file_name: default_pattern(), other: Map::new() }
    }
    /// What comes with the application. Their identities never change.
    pub fn built_in() -> Vec<Delivery> {
        let h264 = Codec::H264 { aim: Aim::Quality(18), speed: Speed::Medium };
        let d = |id: &str, name: &str, encode: Codec, size: Option<(u32, u32)>| Delivery { id: format!("builtin-{id}"), size: size.map_or(Size::Source, |(width, height)| Size::Fixed { width, height }), ..Delivery::new(name, encode) };
        vec![
            d("prores-422hq", "ProRes 422 HQ", Codec::Prores { profile: ProRes::Hq }, None),
            d("prores-4444", "ProRes 4444", Codec::Prores { profile: ProRes::P4444 }, None),
            d("h264", "H.264 posting", h264.clone(), None),
            d("hevc-10", "HEVC 10-bit", Codec::Hevc { aim: Aim::Quality(20), speed: Speed::Medium }, None),
            d("social-16x9", "Social 16x9", h264.clone(), Some((1920, 1080))),
            d("social-9x16", "Social 9x16", h264.clone(), Some((1080, 1920))),
            d("social-4x5", "Social 4x5", h264.clone(), Some((1080, 1350))),
            d("social-1x1", "Social 1x1", h264, Some((1080, 1080))),
        ]
    }
    /// Read a delivery someone sent. The error is a sentence for the user.
    pub fn from_json(text: &str) -> Result<Delivery, String> {
        let v: Value = serde_json::from_str(text).map_err(|_| "This is not a delivery file.".to_string())?;
        match v.get("format").and_then(Value::as_u64) {
            None => return Err("This is not a delivery file.".into()),
            Some(f) if f > FORMAT as u64 => return Err("This delivery was made by a newer version of the application.".into()),
            _ => {}
        }
        let d: Delivery = serde_json::from_value(v).map_err(|e| format!("This delivery cannot be read: {e}."))?;
        d.check()?;
        Ok(d)
    }
    pub fn to_json(&self) -> String { serde_json::to_string_pretty(self).expect("a delivery is plain data") }
    pub fn container(&self) -> Container { self.holder.unwrap_or(match &self.encode { Codec::Prores { .. } => Container::Mov, Codec::Other { container, .. } => *container, _ => Container::Mp4 }) }
    pub fn extension(&self) -> &str { if let Codec::Command { extension, .. } = &self.encode { extension } else { self.container().extension() } }
    pub fn is_command(&self) -> bool { matches!(self.encode, Codec::Command { .. }) }
    /// A command that deals with the files itself: no black, no sizes, no colours of ours.
    pub fn is_whole_command(&self) -> bool { matches!(&self.encode, Codec::Command { lines, .. } if crate::options::is_whole(lines)) }
    /// What FFmpeg is given to read when the file alone will not do: the same program, its pictures and its sound as they are.
    pub fn prepared(&self, pixels: &str) -> Delivery { Delivery { encode: Codec::Other { encoder: "rawvideo".into(), container: Container::Mov }, options: format!("-pix_fmt {pixels}"), holder: None, sound_kbps: None, ..self.clone() } }
    /// The most the finished file may take, in bytes.
    pub fn at_most(&self) -> Option<u64> { match &self.encode { Codec::H264 { aim: Aim::Size(k), .. } | Codec::Hevc { aim: Aim::Size(k), .. } => Some(*k as u64 * 1000), _ => None } }
    /// The same with another aim.
    pub fn aimed(&self, new: Aim) -> Delivery { let mut d = self.clone(); if let Codec::H264 { aim, .. } | Codec::Hevc { aim, .. } = &mut d.encode { *aim = new; } d }
    /// Alpha comes through, where a file has it.
    pub fn keeps_alpha(&self) -> bool {
        match &self.encode { Codec::Prores { profile } => matches!(profile, ProRes::P4444 | ProRes::P4444Xq) && self.alpha != Some(Alpha::Flatten), Codec::Hevc { .. } if self.alpha == Some(Alpha::Keep) => true, Codec::Command { .. } => true, _ => self.pixels().is_some_and(|p| p.contains("yuva")) }
    }
    /// HEVC with alpha is another encoder's work (Apple's), in 8 bits.
    /// Asked to be made by the computer's own encoder. (HEVC with alpha is Apple's in any case.)
    pub fn is_faster(&self) -> bool { self.faster && matches!(self.encode, Codec::H264 { .. } | Codec::Hevc { .. }) && !self.is_hevc_alpha() }
    pub fn is_hevc_alpha(&self) -> bool { matches!(self.encode, Codec::Hevc { .. }) && self.alpha == Some(Alpha::Keep) }
    /// The pixels the options name, by FFmpeg's word.
    pub fn pixels(&self) -> Option<String> { crate::options::parse(&self.options).ok()?.into_iter().rev().find(|o| o.0 == "pix_fmt").map(|o| o.1) }
    pub fn bits(&self) -> u32 {
        if let Codec::Prores { profile } = self.encode { return if matches!(profile, ProRes::P4444 | ProRes::P4444Xq) { 12 } else { 10 } }
        match self.pixels().filter(|p| !p.starts_with("nv")) { Some(p) => [16, 14, 12, 10, 9].into_iter().find(|b| p.trim_end_matches("le").ends_with(&b.to_string())).unwrap_or(8), None => if matches!(self.encode, Codec::Hevc { .. }) && !self.pixels().is_some() { 10 } else { 8 } }
    }
    /// Is every setting one that can be used?
    pub fn check(&self) -> Result<(), String> {
        if self.id.trim().is_empty() || self.name.trim().is_empty() { return Err("The delivery has no name.".into()) }
        if let Size::Fixed { width, height } = self.size {
            if !(16..=16384).contains(&width) || !(16..=16384).contains(&height) { return Err(format!("{width} x {height} is not a size that can be made.")) }
            if width % 2 == 1 || height % 2 == 1 { return Err(format!("{width} x {height}: width and height have to be even.")) }
        }
        if self.is_hevc_alpha() && self.container() == Container::Mkv { return Err("HEVC with alpha goes into an MP4 or a QuickTime file.".into()) }
        match &self.encode {
            Codec::H264 { aim: Aim::Quality(q), .. } | Codec::Hevc { aim: Aim::Quality(q), .. } if !(1..=51).contains(q) => return Err(format!("{q} is not a quality between 1 and 51.")),
            Codec::H264 { aim: Aim::Bitrate { average, max }, .. } | Codec::Hevc { aim: Aim::Bitrate { average, max }, .. } if *average < 50 || *max < *average || *max > 2_000_000 => return Err("The bitrate is at least 50 kbps, and its maximum not below it.".into()),
            Codec::H264 { aim: Aim::Size(k), .. } | Codec::Hevc { aim: Aim::Size(k), .. } if !(100..=1_000_000_000).contains(k) => return Err("The file size is at least 0.1 MB.".into()),
            Codec::Other { encoder, .. } if encoder.is_empty() || !encoder.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => return Err(format!("\u{201c}{encoder}\u{201d} is not an encoder's name.")),
            Codec::Command { lines, extension } => crate::options::check_command(lines, extension)?, _ => {}
        }
        if !self.is_command() { crate::options::parse(&self.options)?; } if self.sound_kbps.is_some_and(|k| !(32..=3_000).contains(&k)) { return Err("The sound's bitrate is between 32 and 3000 kbps.".into()) }
        for p in [Some(self.head), self.tail].into_iter().flatten() {
            let ok = match p { Pad::Frames(n) => n <= 36_000, Pad::Seconds(s) => s.is_finite() && (0.0..=600.0).contains(&s) };
            if !ok { return Err("The black before or after is longer than ten minutes.".into()) }
        }
        name::check_pattern(&self.file_name)
    }
}

/// What to do with a delivery that is there already (same identity).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Import { Replace, KeepBoth }
/// `None` = it was there already and differs, and nobody has said what to do: ask.
pub fn import(list: &mut Vec<Delivery>, mut new: Delivery, answer: Option<Import>) -> Option<String> {
    let Some(at) = list.iter().position(|d| d.id == new.id) else { let id = new.id.clone(); list.push(new); return Some(id) };
    if list[at] == new { return Some(new.id) }
    // the application's own are never replaced
    let answer = if new.id.starts_with("builtin-") { Some(Import::KeepBoth) } else { answer };
    match answer? {
        Import::Replace => { let id = new.id.clone(); list[at] = new; Some(id) }
        Import::KeepBoth => {
            new.id = uuid::Uuid::new_v4().to_string();
            let base = new.name.clone(); let mut n = 2;
            while list.iter().any(|d| d.name == new.name) { new.name = format!("{base} {n}"); n += 1; }
            let id = new.id.clone(); list.push(new); Some(id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn built_ins_are_sound_and_survive_json() {
        for d in Delivery::built_in() { d.check().unwrap(); assert_eq!(Delivery::from_json(&d.to_json()).unwrap(), d); }
    }
    #[test] fn unknown_settings_are_kept() {
        let d = Delivery::from_json(r#"{"format":1,"id":"x","name":"A","encode":{"codec":"h264","aim":{"quality":18},"speed":"medium"},"look":"house-slate","timing":{"pop":true}}"#).unwrap();
        let v: Value = serde_json::from_str(&d.to_json()).unwrap();
        assert_eq!(v["look"], "house-slate"); assert_eq!(v["timing"]["pop"], true);
        assert!(d.dither); assert_eq!(d.tail, None); assert!(v.get("tail").is_none());
    }
    #[test] fn bad_files_are_refused_in_words() {
        for (t, w) in [("no", "not a delivery"), ("{}", "not a delivery"), (r#"{"format":9}"#, "newer version"),
            (r#"{"format":1,"id":"x","name":"A","encode":{"codec":"h264","aim":{"quality":99},"speed":"medium"}}"#, "quality"),
            (r#"{"format":1,"id":"x","name":"A","encode":{"codec":"h264","aim":{"quality":18},"speed":"medium"},"size":{"fixed":{"width":1081,"height":1920}}}"#, "even"),
            (r#"{"format":1,"id":"x","name":"A","encode":{"codec":"rm -rf"}}"#, "cannot be read"),
            (r#"{"format":1,"id":"x","name":"A","encode":{"codec":"h264","aim":{"quality":18},"speed":"medium"},"file_name":"{nmae}"}"#, "{nmae}")] {
            let e = Delivery::from_json(t).unwrap_err(); assert!(e.contains(w), "{t}: {e}");
        }
    }
    #[test] fn seconds_count_as_timecode_does() {
        let r = |n, d| Rate::new(n, d);
        for (rate, n) in [(r(24000, 1001), 168), (r(24, 1), 168), (r(25, 1), 175), (r(30000, 1001), 210), (r(50, 1), 350), (r(60000, 1001), 420)] { assert_eq!(Pad::Seconds(7.0).frames(rate), n); }
        assert_eq!(Pad::Frames(2).frames(r(25, 1)), 2);
    }
    #[test] fn importing_asks_then_replaces_or_keeps_both() {
        let a = Delivery { id: "x".into(), ..Delivery::new("A", Codec::Prores { profile: ProRes::Hq }) }; let b = Delivery { dither: false, ..a.clone() };
        let mut l = vec![]; assert!(import(&mut l, a.clone(), None).is_some()); assert!(import(&mut l, a.clone(), None).is_some()); assert_eq!(l.len(), 1);
        assert_eq!(import(&mut l, b.clone(), None), None); assert_eq!(l, vec![a.clone()]);
        let id = import(&mut l, b.clone(), Some(Import::KeepBoth)).unwrap(); assert_ne!(id, "x"); assert_eq!((l.len(), l[1].name.as_str()), (2, "A 2"));
        import(&mut l, b.clone(), Some(Import::Replace)); assert_eq!(l[0], b);
        let mut l = Delivery::built_in(); let n = l.len(); let own = l[0].clone(); import(&mut l, Delivery { dither: false, ..own.clone() }, Some(Import::Replace)); assert_eq!((l.len(), &l[0]), (n + 1, &own));
    }
}
