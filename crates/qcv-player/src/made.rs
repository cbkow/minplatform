//! Pictures made by their number, for clips that are not files (canon row 673): black now, slates when they come. Frame-
//! addressed like an image sequence, but nothing is read and nothing is waited for. A gap in a playlist is another thing:
//! it has no picture, so the one before it stays.
use crate::{frame_handle::FrameHandle, video_decoder::State, Error};
use min_present::{Chroma, ColorMeta, Frame, Matrix, Pixels, Plane, PlanarLayout, Primaries, Range, Transfer};
use qcv_timeline::{Clip, GENERATED_BLACK};
use std::sync::{atomic::{AtomicBool, AtomicI32, AtomicU32, Ordering::Relaxed}, Arc};

pub struct Made { size: (u32, u32), frames: i32, fps: f64, zeros: Arc<Vec<u8>>, playing: AtomicBool, at: AtomicI32, /// what was handed out last; -1 = the next ask gets a picture whatever it asks for
    shown: AtomicI32, seeks: AtomicU32, /// a seek whose picture was not fetched yet
    landed: AtomicBool }

impl Made {
    pub fn open(clip: &Clip) -> Result<Made, Error> {
        if clip.media_path != GENERATED_BLACK { return Err(Error::Open(format!("no such generated clip: {}", clip.media_path))) }
        let size = (clip.source_width.max(2), clip.source_height.max(2));
        Ok(Made { size, frames: clip.source_duration.max(1) as i32, fps: clip.source_rate.as_f64(), zeros: Arc::new(vec![0; size.0 as usize * size.1 as usize]), playing: AtomicBool::new(false), at: AtomicI32::new(0), shown: AtomicI32::new(-1), seeks: AtomicU32::new(0), landed: AtomicBool::new(false) })
    }
    fn picture(&self, n: i32) -> FrameHandle {
        self.shown.store(n, Relaxed); self.landed.store(false, Relaxed);
        let (width, height) = self.size; let plane = || Plane { data: self.zeros.clone(), width, height, pitch: width };
        let meta = ColorMeta { matrix: Matrix::Identity, range: Range::Full, transfer: Transfer::Bt1886, primaries: Primaries::Bt709, bit_depth: 8, chroma: Chroma::Rgb, range_forced: false, rotation: 0, sar: (1, 1), mastering: None, raw: None };
        let frame = Frame { width, height, pixels: Pixels::Planar { planes: vec![plane(), plane(), plane()], layout: PlanarLayout::Rgb { bytes_per_sample: 1, code_bits: 8, float: false, alpha: false, legal_expand: false } }, meta };
        FrameHandle { frame, pts: n as i64, pts_us: if self.fps > 0.0 { (n as f64 / self.fps * 1e6) as i64 } else { 0 }, frame_no: n, keyframe: true, decode_ms: 0.0 }
    }
    fn go(&self, f: i32) { self.at.store(f.clamp(0, self.frames - 1), Relaxed); self.shown.store(-1, Relaxed); }
    pub fn play(&self) { self.playing.store(true, Relaxed) }
    pub fn pause(&self) { self.playing.store(false, Relaxed) }
    pub fn is_playing(&self) -> bool { self.playing.load(Relaxed) }
    pub fn state(&self) -> State { State::Decoding }
    pub fn seek_to_frame(&self, f: i32) { self.go(f); self.landed.store(true, Relaxed); self.seeks.fetch_add(1, Relaxed); }
    pub fn scrub_to(&self, f: i32) { self.go(f) }
    pub fn seeks_performed(&self) -> u32 { self.seeks.load(Relaxed) }
    pub fn published_seq(&self) -> u64 { self.seeks.load(Relaxed) as u64 }
    pub fn current_frame(&self) -> i32 { self.at.load(Relaxed) }
    pub fn fetch_front(&self) -> Option<FrameHandle> { self.landed.load(Relaxed).then(|| self.picture(self.at.load(Relaxed))) }
    pub fn fetch_due(&self, f: i32) -> (Option<FrameHandle>, u32) {
        let f = if f == i32::MAX { self.at.load(Relaxed) } else { f.clamp(0, self.frames - 1) }; self.at.store(f, Relaxed);
        ((self.shown.load(Relaxed) != f).then(|| self.picture(f)), 0)
    }
    pub fn fetch_latest(&self) -> Option<FrameHandle> { let n = self.shown.load(Relaxed); (n >= 0).then(|| self.picture(n)) }
}
