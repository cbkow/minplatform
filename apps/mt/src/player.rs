//! The player of Prepare: a file as it is (Source), or an output as it will be (Result).
use crate::model::Outcome;
use mt_task::{shape::Place, task::Trim};
use qcv_player::{Action, AudioPlayer, HwDevice, Source, Transport, TransportOptions};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View { #[default] Source, Result }
/// What an open player shows; another one needs another player. A trim alone does not.
#[derive(Clone, Debug, PartialEq)]
pub struct Shows { pub path: String, pub view: View, /// Result: the delivery, and how much black
    pub delivery: usize, pub black: (i64, i64) }
pub struct Play { pub t: Transport, pub shows: Shows, /// Result: the output's size and the picture's place in it
    pub canvas: Option<((u32, u32), Place)>, pub program: Option<String>, trim: Trim, head: i64, pub landed: bool }

pub struct Sound { pub looping: bool, pub muted: bool, pub volume: f32 }
fn ready(mut t: Transport, s: &Sound) -> Transport { match AudioPlayer::new() { Ok(a) => t.set_audio(Box::new(a)), Err(e) => log::warn!("no sound: {e}") } t.set_loop_enabled(s.looping); t.audio.set_muted(s.muted); t.audio.set_volume(s.volume); t }
fn options(hw: Option<HwDevice>, s: &Sound) -> TransportOptions { TransportOptions { hw, loop_enabled: s.looping, ..Default::default() } }

impl Play {
    /// `points`: the file's in and out (-1 = none).
    pub fn source(shows: Shows, trim: Trim, points: (i64, i64), hw: Option<HwDevice>, s: &Sound) -> Result<Play, String> {
        let mut t = ready(Transport::open(&Source::File(shows.path.clone()), options(hw, s)).map_err(|e| e.to_string())?, s); t.set_in_out_points(points.0 as i32, points.1 as i32);
        Ok(Play { t, shows, canvas: None, program: None, trim, head: 0, landed: false })
    }
    pub fn result(shows: Shows, trim: Trim, o: &Outcome, hw: Option<HwDevice>, s: &Sound) -> Result<Play, String> {
        let t = ready(Transport::open_playlist(o.timeline.clone(), options(hw, s)).map_err(|e| e.to_string())?, s);
        Ok(Play { t, shows, canvas: Some(((o.picked.width, o.picked.height), o.picked.place)), program: Some(o.program.clone()), trim, head: o.lengths.head, landed: false })
    }
    /// The trim moved under an open Result: the same clips, longer or shorter.
    pub fn retrim(&mut self, trim: Trim, o: &Outcome) { if trim == self.trim { return } let at = self.frame_of_file(); self.trim = trim; self.t.set_timeline(o.timeline.clone()); self.go_to(at); }
    /// The file's frame under the playhead (in black: the program's nearest).
    pub fn frame_of_file(&self) -> i64 { let f = self.t.current_frame() as i64; match self.shows.view { View::Source => f, View::Result => (self.trim.first + f - self.head).clamp(self.trim.first, self.trim.end - 1) } }
    pub fn go_to(&mut self, file_frame: i64) { let f = match self.shows.view { View::Source => file_frame, View::Result => self.head + file_frame.clamp(self.trim.first, self.trim.end - 1) - self.trim.first }; self.t.seek_to_frame(f as i32); }
    /// The file's in and out as the transport has them now.
    pub fn points(&self) -> (Option<i64>, Option<i64>) { let p = |v: i32| (v >= 0).then_some(v as i64); (p(self.t.in_point()), p(self.t.out_point())) }
    pub fn act(&mut self, a: Action) { self.t.apply(a, Instant::now()); }
    pub fn busy(&self) -> bool { self.t.is_playing() || self.t.is_fast_seeking() || self.t.is_scrubbing() || self.t.seek_in_flight() || !self.landed }
}
