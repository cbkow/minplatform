//! The three ways an output is made, the cheapest that does the job: the program's frames copied, decoded straight into the
//! encoder, or through the graphics card. When a copy is not possible, the reasons are told.
use crate::{delivery::{Codec, Color, Delivery, Size}, shape::{self, Picture, Place}, Rate};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scan { Progressive, TopFirst, BottomFirst, Unknown }
/// What the file says about its picture.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub picture: Picture, pub rate: Rate, /// frames; every one of them is there, at an even pace
    pub frames: i64, pub steady: bool, /// `apch`, `avc1` …; empty for an image sequence
    pub fourcc: String, pub bits: u32, /// stored as RGB
    pub rgb: bool, pub alpha: bool, /// 0 to 255 rather than 16 to 235
    pub full_range: bool, /// each frame stands alone, so it can be cut anywhere
    pub all_key_frames: bool, pub scan: Scan,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way { Copy, Straight, Card }
#[derive(Clone, Debug, PartialEq)]
pub struct Picked {
    pub way: Way, pub width: u32, pub height: u32, pub place: Place,
    /// more than 8 bits become 8, so the delivery's dither setting counts (and is shown)
    pub to_8_bits: bool,
    /// why the frames are not copied, where one could expect it (a ProRes delivery of a ProRes file); sentences
    pub not_copied: Vec<String>,
}

/// The error is a sentence for the user.
pub fn pick(s: &Source, d: &Delivery) -> Result<Picked, String> {
    if s.picture.width == 0 || s.picture.height == 0 || s.frames <= 0 { return Err("This file has no picture that can be read.".into()) }
    let own = shape::own_size(&s.picture);
    let (width, height) = match d.size { Size::Source => own, Size::Fixed { width, height } => (width, height) };
    let untouched = s.picture.is_plain() && (width, height) == (s.picture.width, s.picture.height);
    // a size kept, with an odd edge made even: not enlarged, the pixel stays black
    let place = if d.size == Size::Source { Place { x: 0, y: 0, width, height } } else { shape::fit(&s.picture, width, height) };
    let colored = d.color != Color::AsIs;
    let to_8_bits = s.bits > 8 && d.bits() == 8;
    let interlaced = matches!(s.scan, Scan::TopFirst | Scan::BottomFirst);

    let mut no = vec![];
    if let Codec::Prores { profile } = &d.encode {
        if s.fourcc.starts_with("ap") {
            if s.fourcc != profile.fourcc() { no.push("The file is another kind of ProRes.".to_string()); }
            if !untouched { no.push("The size or shape changes.".into()); }
            if colored { no.push("The color changes.".into()); }
            if !s.steady { no.push("The file's frame rate is not steady.".into()); }
            if no.is_empty() && s.all_key_frames { return Ok(Picked { way: Way::Copy, width, height, place, to_8_bits: false, not_copied: no }) }
        }
    }
    if interlaced { return Err("This file is interlaced. It can only be copied to the same kind of ProRes for now.".into()) }
    if !s.steady { return Err("This file's frame rate is not steady, so its frames cannot be kept as they are.".into()) }
    // FFmpeg's own step from more bits to 8 differs between the systems (S30), so that one is ours
    let straight = untouched && !colored && !to_8_bits && !s.rgb && !s.full_range && (!s.alpha || (matches!(&d.encode, Codec::Prores { profile } if profile.fourcc().starts_with("ap4")) || d.pixels().is_some_and(|p| p.contains("yuva"))));
    Ok(Picked { way: if straight { Way::Straight } else { Way::Card }, width, height, place, to_8_bits, not_copied: no })
}

#[cfg(test)]
mod tests {
    use super::*; use crate::delivery::{ProRes, Speed};
    fn src() -> Source { Source { picture: Picture { width: 1920, height: 1080, pixel_aspect: 1.0, turns: 0 }, rate: Rate::new(24000, 1001), frames: 720, steady: true, fourcc: "apch".into(), bits: 10, rgb: false, alpha: false, full_range: false, all_key_frames: true, scan: Scan::Progressive } }
    fn hq() -> Delivery { Delivery::new("HQ", Codec::Prores { profile: ProRes::Hq }) }
    fn h264() -> Delivery { Delivery::new("P", Codec::H264 { aim: crate::delivery::Aim::Quality(18), speed: Speed::Medium }) }
    #[test] fn the_same_prores_is_copied() { let p = pick(&src(), &hq()).unwrap(); assert_eq!((p.way, p.width, p.not_copied.len()), (Way::Copy, 1920, 0)); }
    #[test] fn a_copy_refused_says_why() {
        let p = pick(&Source { fourcc: "apcn".into(), ..src() }, &hq()).unwrap(); assert_eq!((p.way, p.not_copied.len()), (Way::Straight, 1));
        let d = Delivery { size: Size::Fixed { width: 1080, height: 1920 }, color: Color::Preset("x".into()), ..hq() };
        let p = pick(&src(), &d).unwrap(); assert_eq!((p.way, p.not_copied.len(), p.place.height), (Way::Card, 2, 608));
        // nobody expects an H.264 file to be copied into ProRes
        assert!(pick(&Source { fourcc: "avc1".into(), bits: 8, all_key_frames: false, ..src() }, &hq()).unwrap().not_copied.is_empty());
    }
    #[test] fn eight_bits_are_our_own_step() {
        let p = pick(&src(), &h264()).unwrap(); assert_eq!((p.way, p.to_8_bits), (Way::Card, true));
        let p = pick(&Source { bits: 8, fourcc: "avc1".into(), ..src() }, &h264()).unwrap(); assert_eq!((p.way, p.to_8_bits), (Way::Straight, false));
        let hevc = Delivery::new("H", Codec::Hevc { aim: crate::delivery::Aim::Quality(20), speed: Speed::Medium }); assert_eq!(pick(&src(), &hevc).unwrap().way, Way::Straight);
    }
    #[test] fn rgb_alpha_turned_and_wide_pixels_go_through_the_card() {
        let hevc = Delivery::new("H", Codec::Hevc { aim: crate::delivery::Aim::Quality(20), speed: Speed::Medium }); let way = |s: Source| pick(&s, &hevc).unwrap().way;
        assert_eq!(way(Source { rgb: true, ..src() }), Way::Card); assert_eq!(way(Source { alpha: true, ..src() }), Way::Card); assert_eq!(way(Source { full_range: true, ..src() }), Way::Card);
        let turned = Picture { turns: 1, ..src().picture }; let p = pick(&Source { picture: turned, ..src() }, &hq()).unwrap(); assert_eq!((p.way, p.width, p.height), (Way::Card, 1080, 1920));
        assert_eq!(way(Source { picture: Picture { pixel_aspect: 2.0, ..src().picture }, ..src() }), Way::Card);
    }
    #[test] fn interlaced_and_unsteady_files() {
        let i = Source { scan: Scan::TopFirst, ..src() }; assert_eq!(pick(&i, &hq()).unwrap().way, Way::Copy); assert!(pick(&i, &h264()).unwrap_err().contains("interlaced"));
        assert!(pick(&Source { steady: false, ..src() }, &hq()).unwrap_err().contains("not steady"));
        assert!(pick(&Source { frames: 0, ..src() }, &hq()).is_err());
    }
}
