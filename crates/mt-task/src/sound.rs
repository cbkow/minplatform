//! Sound: as it is, nearly always (the owner, 2026-12-17). Two other choices: the stereo that is in the file, and 5.1 mixed
//! down. Channels are found by the labels the file gives them; with no labels the person picks the pair, we never guess.
use crate::delivery::Container;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SoundChoice { #[default] AsIs, Stereo, MixDown51, Silent }

/// What a file says a channel is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Label { Left, Right, Center, Lfe, LeftSurround, RightSurround, /// the left and right of a mixdown made by someone else (also Lt / Rt)
    DownmixLeft, DownmixRight, Unknown }
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Track { pub channels: Vec<Label>, /// uncompressed
    pub pcm: bool }
/// A channel of the file: track, then channel in it, both from 0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Channel { pub track: usize, pub channel: usize }

#[derive(Clone, Debug, PartialEq)]
pub enum Plan {
    /// no sound in the file
    None,
    /// every track with its channels; `aac` = compressed, because the container holds no PCM
    Tracks { aac: bool },
    Stereo { left: Channel, right: Channel, aac: bool },
    /// left, right, center, left surround, right surround; the LFE is left out
    Mix { from: [Channel; 5], aac: bool },
    /// the person has to say which two channels: this many to choose from
    Pick { channels: usize },
    /// a sentence for the user
    No(&'static str),
}

/// -3 dB: what the center and the surrounds go into left and right with.
pub const MIX_LEVEL: f32 = std::f32::consts::FRAC_1_SQRT_2;

fn all(tracks: &[Track]) -> Vec<(Channel, Label)> { tracks.iter().enumerate().flat_map(|(t, k)| k.channels.iter().enumerate().map(move |(c, l)| (Channel { track: t, channel: c }, *l))).collect() }
/// The one channel with this label; none when two have it.
fn only(ch: &[(Channel, Label)], l: Label) -> Option<Channel> { let mut i = ch.iter().filter(|(_, x)| *x == l); let a = i.next()?; i.next().is_none().then_some(a.0) }

fn surround(tracks: &[Track]) -> Option<[Channel; 5]> {
    use Label::*;
    let five = |ch: &[(Channel, Label)]| Some([only(ch, Left)?, only(ch, Right)?, only(ch, Center)?, only(ch, LeftSurround)?, only(ch, RightSurround)?]);
    // one track that has all five, else single channels that make them up
    let ch = all(tracks);
    let whole: Vec<_> = (0..tracks.len()).filter_map(|t| five(&ch.iter().copied().filter(|(c, _)| c.track == t).collect::<Vec<_>>())).collect();
    match whole.len() { 1 => Some(whole[0]), 0 => five(&ch.iter().copied().filter(|(c, _)| tracks[c.track].channels.len() == 1).collect::<Vec<_>>()), _ => None }
}
fn stereo(tracks: &[Track]) -> Option<(Channel, Channel)> {
    use Label::*;
    let ch = all(tracks);
    if let (Some(l), Some(r)) = (only(&ch, DownmixLeft), only(&ch, DownmixRight)) { return Some((l, r)) }
    // a track of two: labelled, or the only such track there is
    let pairs: Vec<usize> = (0..tracks.len()).filter(|&t| tracks[t].channels.len() == 2 && matches!(tracks[t].channels[..], [Left, Right] | [Unknown, Unknown])).collect();
    if let [t] = pairs[..] { return Some((Channel { track: t, channel: 0 }, Channel { track: t, channel: 1 })) }
    if !pairs.is_empty() || surround(tracks).is_some() { return None }
    Some((only(&ch, Left)?, only(&ch, Right)?))
}

/// `picked`: the pair the person chose for this file, which wins.
pub fn plan(tracks: &[Track], choice: SoundChoice, picked: Option<(Channel, Channel)>, container: Container) -> Plan {
    let ch = all(tracks); if ch.is_empty() || choice == SoundChoice::Silent { return Plan::None }
    let aac = container == Container::Mp4;
    match choice {
        SoundChoice::Silent => Plan::None, SoundChoice::AsIs => Plan::Tracks { aac },
        SoundChoice::Stereo => {
            let there = |c: Channel| ch.iter().any(|(x, _)| *x == c);
            if let Some((left, right)) = picked.filter(|(l, r)| there(*l) && there(*r)) { return Plan::Stereo { left, right, aac } }
            if ch.len() == 1 { return Plan::No("This file has one channel of sound, not a stereo pair.") }
            match stereo(tracks) { Some((left, right)) => Plan::Stereo { left, right, aac }, None => Plan::Pick { channels: ch.len() } }
        }
        SoundChoice::MixDown51 => surround(tracks).map_or(Plan::No("No 5.1 sound was found in this file."), |from| Plan::Mix { from, aac }),
    }
}

#[cfg(test)]
mod tests {
    use super::*; use Label::*;
    fn t(c: &[Label]) -> Track { Track { channels: c.to_vec(), pcm: true } }
    fn c(track: usize, channel: usize) -> Channel { Channel { track, channel } }
    const S51: [Label; 6] = [Left, Right, Center, Lfe, LeftSurround, RightSurround];
    const MOV: Container = Container::Mov;
    #[test] fn as_it_is() {
        assert_eq!(plan(&[], SoundChoice::Stereo, None, MOV), Plan::None);
        assert_eq!(plan(&[t(&S51), t(&[Left, Right])], SoundChoice::AsIs, None, MOV), Plan::Tracks { aac: false });
        assert_eq!(plan(&[t(&[Left, Right])], SoundChoice::AsIs, None, Container::Mp4), Plan::Tracks { aac: true });
    }
    #[test] fn the_stereo_beside_the_surround_is_taken() {
        let s = |tr: &[Track]| plan(tr, SoundChoice::Stereo, None, MOV);
        let is = |l, r| Plan::Stereo { left: l, right: r, aac: false };
        assert_eq!(s(&[t(&S51), t(&[Left, Right])]), is(c(1, 0), c(1, 1)));
        assert_eq!(s(&[t(&[Left, Right, Center, Lfe, LeftSurround, RightSurround, DownmixLeft, DownmixRight])]), is(c(0, 6), c(0, 7)));
        assert_eq!(s(&[t(&[Left]), t(&[Right])]), is(c(0, 0), c(1, 0)));
        assert_eq!(s(&[t(&[Unknown, Unknown])]), is(c(0, 0), c(0, 1)));
        // six single channels and two more: the surround's own left and right are not the stereo
        let mut eight: Vec<Track> = S51.iter().map(|l| t(&[*l])).collect(); assert_eq!(s(&eight), Plan::Pick { channels: 6 });
        eight.extend([t(&[DownmixLeft]), t(&[DownmixRight])]); assert_eq!(s(&eight), is(c(6, 0), c(7, 0)));
    }
    #[test] fn no_labels_no_guess() {
        let eight: Vec<Track> = (0..8).map(|_| t(&[Unknown])).collect();
        assert_eq!(plan(&eight, SoundChoice::Stereo, None, MOV), Plan::Pick { channels: 8 });
        assert_eq!(plan(&eight, SoundChoice::Stereo, Some((c(6, 0), c(7, 0))), MOV), Plan::Stereo { left: c(6, 0), right: c(7, 0), aac: false });
        assert_eq!(plan(&eight, SoundChoice::Stereo, Some((c(6, 0), c(9, 0))), MOV), Plan::Pick { channels: 8 });
        assert_eq!(plan(&[t(&[Left, Right]), t(&[Left, Right])], SoundChoice::Stereo, None, MOV), Plan::Pick { channels: 4 });
        assert!(matches!(plan(&[t(&[Unknown])], SoundChoice::Stereo, None, MOV), Plan::No(_)));
        assert!(matches!(plan(&eight, SoundChoice::MixDown51, None, MOV), Plan::No(_)));
    }
    #[test] fn the_mix() {
        let from = [c(0, 0), c(0, 1), c(0, 2), c(0, 4), c(0, 5)];
        assert_eq!(plan(&[t(&S51), t(&[Left, Right])], SoundChoice::MixDown51, None, MOV), Plan::Mix { from, aac: false });
        let six: Vec<Track> = S51.iter().map(|l| t(&[*l])).collect(); assert!(matches!(plan(&six, SoundChoice::MixDown51, None, MOV), Plan::Mix { .. }));
    }
}
