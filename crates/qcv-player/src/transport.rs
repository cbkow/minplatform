//! `Transport` — ported from `WindowManager`'s transport slice (`QCView-Player/src/window/window_manager.{h,cpp}`: play /
//! pause / togglePlayback with `m_userWantsPlayback`, seekToTime / seekToFrame (+AndResume) with the 50 ms playlist
//! debounce and `applyPlaylistSeek`'s clip resolve, stepFrames, seekToStart / End, the review speeds, loop + in / out
//! with `pushInOutToTimer`, the fast-seek shuttle (`startFastSeek` / `stopFastSeek` and its 33 ms tick), begin / endModal,
//! the end-of-stream loop wrap, the in / out snap, `playlistAdvanceToClip`'s next-non-gap / loop-to-first rules) plus
//! `TimelinePanel.qml`'s scrub gesture (pause, preview through the scrub decoder, the heavy seek on release). Canon §8.5:
//! ONE object owns the decoders, the scrub decoders, the audio hooks, the shuttle and the clock; the UI binds to it,
//! never to its parts; the constants (row 88) live here once. Row 84's "ONE Sequencer": the Transport dispatches the
//! clock's timeline frame to the clip's decoder slot through `qcv-timeline`'s resolve.
//!
//! Every source is a timeline: single media is a one-clip locked timeline (`Editor::load_single_media`), a playlist is
//! `load_playlist`'s. Two decoder SLOTS (row 85, S2's gapless pair): the active clip's, and the next non-gap clip's
//! prewarmed on its in-point (opened on a thread so the tick never stalls); at the cut the prewarmed slot becomes active
//! and its in-point frame is already due — no black, no duplicate. QCView reopens its one decoder at every clip change
//! (the frame-1 flash and the boundary stall S2 measured away); the swap-on-demand path stays for seeks past the prewarm.
//!
//! The one structural divergence, carried from step 1b: the streaming decoder runs `Policy::Clocked`, so the
//! `PlaybackTimer` LEADS playback here (QCView's single-video mode lets the decoder pace itself and mirrors the timer
//! from `currentFrameChanged`; its shuttle / dual / image-sequence paths are timer-leads already). A seek while playing
//! holds the integrator until the sought frame lands and re-seats the timer there (QCView's decoder re-baselines its
//! pacing on that same frame); the loop wrap is the timer's; FrameLocked advances one frame per refresh only when the
//! decoder has delivered it ("playback slows rather than skipping").
use crate::{ffmpeg::{OpenOptions, SeqOptions, SessionInfo}, frame_handle::FrameHandle, frame_index::FrameIndex, hw::HwDevice, key_map::Action, playback_timer::{ClockPolicy, PlaybackTimer}, scrub_decoder::{ScrubDecoder, ScrubOptions}, sequence_decoder::{cache_reads, SequenceDecoder, SlotDecoder}, image_sequence_cache::StreamingConfig, source::Source, video_decoder::{Policy, State, VideoDecoder}, Error};
use qcv_meta::VideoMetadata;
use qcv_timeline::{rescale, Clip, ClipMediaKind, Editor, InOutRange, MediaInfo, Rate, Timeline};
use std::{collections::BTreeMap, sync::{mpsc, Arc}, thread, time::{Duration, Instant}};

/// Fast-seek (FF / RW) — the old app's TimelinePlaybackController constants: 2× initial, 32× cap, doubles per second, 33 ms tick.
pub const FAST_SEEK_INITIAL_SPEED: f64 = 2.0;
pub const FAST_SEEK_MAX_SPEED: f64 = 32.0;
pub const FAST_SEEK_ACCELERATION: f64 = 2.0;
pub const FAST_SEEK_TICK_MS: u64 = 33;
/// An audio-only file's timebase (QCView `loadSingleMedia(item, m_audio->duration(), 24.0, true)`: "synthetic 24 fps").
pub const AUDIO_ONLY_FPS: u32 = 24;
/// R cycles this ring (nearest current → next); ⇧R snaps to 1×; the setter clamps 0.25 .. 4.
pub const REVIEW_SPEEDS: [f64; 6] = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0];
/// A burst of playlist seeks collapses to one `apply_playlist_seek` for the latest target.
pub const PLAYLIST_SEEK_DEBOUNCE_MS: u64 = 50;
/// Frames decoded ahead of the clock (QCView's slot of one, widened for the clock; the presenter's ring holds 3 more).
pub const LOOKAHEAD: usize = 3;

/// The audio player's call sites, in QCView's shape; step 2b implements them. `NoAudio` is silence.
pub trait AudioHooks {
    fn has_audio(&self) -> bool { false }
    /// The OUTPUT tap (canon row 227 step 3; QCView's output-bus tap): the device thread's mix, BEFORE Listen / mute / volume, copied
    /// while on; `drain_tap` takes what arrived (interleaved stereo at 48 kHz).
    fn set_output_tap(&mut self, _on: bool) {}
    fn drain_tap(&mut self, _out: &mut Vec<f32>) {}
    fn play(&mut self) {}
    fn pause(&mut self) {}
    fn seek(&mut self, _source_sec: f64) {}
    /// hold after play until the first picture lands; `release_hold` at the frame that landed
    fn set_hold(&mut self, _on: bool) {}
    fn release_hold(&mut self, _source_sec: f64) {}
    /// the drift-correction loop, fed the master clock while playing
    fn update(&mut self, _source_sec: f64) {}
    fn set_tempo(&mut self, _speed: f64) {}
    fn begin_shuttle(&mut self, _path: &str, _source_sec: f64, _signed_speed: f64) {}
    fn shuttle_target(&mut self, _path: &str, _source_sec: f64, _signed_speed: f64) {}
    fn end_shuttle(&mut self) {}
    fn shuttle_active(&self) -> bool { false }
    fn toggle_mute(&mut self) {}
    fn volume_step(&mut self, _delta: f32) {}
    fn set_volume(&mut self, _v: f32) {}
    /// Dual view (row 211): a side's own gain under the master volume / mute (its mute; silence in a gap). 1 = as is.
    fn set_side_gain(&mut self, _g: f32) {}
    /// The shell's persisted mute (QCView `audio/muted`), as against the M key's toggle.
    fn set_muted(&mut self, _m: bool) {}
    /// QCView `audio/syncOffsetMs`: positive delays the audio.
    fn set_sync_offset_ms(&mut self, _ms: i32) {}
    /// QCView `audio/scrubMuted`: no shuttle / scrub grains while set.
    fn set_scrub_muted(&mut self, _m: bool) {}
    /// The Inspector's Mix picker (QCView's routing pill): Auto / 5.1 → 2 / channels 7-8.
    fn set_routing_mode(&mut self, _m: crate::audio::RoutingMode) {}
    fn routing_mode(&self) -> crate::audio::RoutingMode { crate::audio::RoutingMode::Auto }
    /// Per-channel peak levels for the Inspector's meters (0..1, the decoder's frame peaks; 16 slots).
    fn peak_levels(&self) -> [f32; 16] { [0.0; 16] }
    /// Open the file's audio (false = none); the Transport calls it per clip.
    fn open(&mut self, _path: &str) -> bool { false }
    fn close(&mut self) {}
    /// Every refresh (deferred device stops and the like).
    fn tick(&mut self, _now: Instant) {}
    fn is_muted(&self) -> bool { false }
    fn volume(&self) -> f32 { 1.0 }
    fn device_latency_ms(&self) -> f64 { 0.0 }
    fn source_channels(&self) -> usize { 0 }
    fn layout_name(&self) -> String { String::new() }
    fn stats(&mut self) -> Option<crate::audio::AudioStats> { None }
    /// Drain the drift samples gathered since the last call (the stats line).
    fn take_drift(&mut self) -> Vec<f32> { vec![] }
}
pub struct NoAudio;
impl AudioHooks for NoAudio {}

#[derive(Default, Debug)]
pub struct Stats {
    /// shown-frame lateness vs the clock, ms (negative = early)
    pub lateness_ms: Vec<f32>, /// refreshes per shown frame → count
    pub cadence: BTreeMap<i64, u32>, pub dropped: u32, pub late: u32, pub black: u32, pub shown: u32, pub decode_ms: Vec<f32>, pub loops: u32,
    /// seek issued → the sought frame landed (the stream's own answer), ms
    pub seek_land_ms: Vec<f32>, /// clip swaps: prewarm hits / fresh opens
    pub swaps_prewarmed: u32, pub swaps_opened: u32,
}

#[derive(Clone)]
pub struct TransportOptions { pub hw: Option<HwDevice>, /// the intra-codec device (Windows: FFmpeg's Vulkan device for ProRes / FFV1 / APV, S6)
    pub hw_intra: Option<HwDevice>, pub threads: i32, /// None = no scrub decoder (tests)
    pub scrub: Option<ScrubOptions>, /// QCView: `playback/loopEnabled`, default ON ("press play, watch a cycle, scrub, watch again")
    pub loop_enabled: bool, pub clock_policy: ClockPolicy, /// one refresh in ms — the "late" threshold
    pub refresh_ms: f32, /// image sequences: the cache's window + IO threads (Settings ▸ Performance)
    pub seq: StreamingConfig, /// a single sequence's EXR layer at open (the item's; QCView `startImageSequence`); "" = the default
    pub seq_layer: String, /// the presenter's uploader: sequences copy the next frames to the GPU ahead (QCView's GPU upload thread)
    pub uploader: Option<min_present::engine::Uploader> }
impl Default for TransportOptions { fn default() -> Self { TransportOptions { hw: None, hw_intra: None, threads: 0, scrub: Some(ScrubOptions::default()), loop_enabled: true, clock_policy: ClockPolicy::WallClock, refresh_ms: 1000.0 / 60.0, seq: StreamingConfig::default(), seq_layer: String::new(), uploader: None } } }

/// What a pending swap does once its clip has opened: the latest scrub target, a seek (timeline frame, source frame), or rest
/// at the in-point it was opened on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum After { Scrub(i32), Seek(i64, i32), AtIn }
struct Pending { clip: usize, rx: mpsc::Receiver<Result<Slot, Error>>, autoplay: bool, after: After }
/// A slot that leaves the transport is dropped on a thread: its decoders join their threads (seconds on a NAS / Windows).
fn drop_off_thread(s: Slot) {
    struct Leaving; impl Drop for Leaving { fn drop(&mut self) { RETIRING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); } }
    RETIRING.fetch_add(1, std::sync::atomic::Ordering::SeqCst); let leaving = Leaving;
    thread::Builder::new().name("qcv-slot-drop".into()).spawn(move || { let _leaving = leaving; drop(s); }).ok();   // (not started: the closure - and the slot - are dropped here)
}
/// Slots being dropped on their threads right now.
static RETIRING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// Before the GPU device goes at the end of the process: wait (at most `most`) for the slots still being dropped on
/// their threads - they release hardware frames, and on Windows a release that runs while Direct3D is being unloaded
/// is a fault. True: none is left.
pub fn wait_retired(most: std::time::Duration) -> bool {
    let until = std::time::Instant::now() + most;
    while RETIRING.load(std::sync::atomic::Ordering::SeqCst) > 0 { if std::time::Instant::now() >= until { return false } thread::sleep(std::time::Duration::from_millis(5)); }
    true
}

/// A decoder slot: one clip's streaming decoder (+ its scrub decoder), with the clip's source window.
pub struct Slot { pub clip: usize, pub decoder: SlotDecoder, pub scrub: Option<ScrubDecoder>, pub info: SessionInfo, pub index: Arc<FrameIndex>, pub path: String, pub src_rate: Rate, pub src_in: i64, pub src_out: i64, /// parked on its in-point with the lookahead queued (a prewarmed slot); false once it has played
    pub positioned_at_in: bool }
impl Slot {
    /// An audio-only file (canon row 277): no decoder, no scrub decoder — a slot of `duration × rate` frames with no picture.
    /// The rate is the clip's (QCView's synthetic 24 fps for a single file). The cover art some files carry is NOT opened:
    /// FFmpeg reports it as a one-frame video stream, which would make the file one frame long.
    fn open_audio(clip_index: usize, clip: &Clip) -> Result<Slot, Error> {
        let rate = if clip.source_rate.as_f64() > 0.0 { clip.source_rate } else { Rate::new(AUDIO_ONLY_FPS, 1) };
        let secs = match crate::audio::chunk_reader::AudioChunkReader::open(&clip.media_path, crate::audio::RoutingMode::Auto)? { Some(r) => r.duration(), None => return Err(Error::Open("no audio stream".into())) };
        if !(secs > 0.0) { return Err(Error::Open("the audio's duration is unknown".into())) }
        let frames = ((secs * rate.as_f64()).round() as i32).max(1);
        let info = SessionInfo { width: 0, height: 0, frame_count: frames, codec_name: String::new(), codec_short: "audio".into(), pix_fmt: String::new(), hw_accel: String::new(), source_timecode: None, drop_frame: false,
            time_base: (rate.den as i32, rate.num as i32), frame_rate: (rate.num as i32, rate.den as i32), intra_only: true, meta: Default::default(), duration_secs: secs, tags: Default::default() };
        let index = Arc::new(FrameIndex::new(rate.den as i32, rate.num as i32, rate.num as i32, rate.den as i32, frames, true));
        Ok(Slot { clip: clip_index, decoder: SlotDecoder::Audio(Default::default()), scrub: None, info, index, path: clip.media_path.clone(), src_rate: rate, src_in: clip.source_in, src_out: clip.source_out, positioned_at_in: false })
    }
    /// A clip that is made, not read (canon row 673). It is there at once.
    fn open_made(clip_index: usize, clip: &Clip) -> Result<Slot, Error> {
        let d = crate::made::Made::open(clip)?; let rate = clip.source_rate; let frames = clip.source_duration.max(1) as i32;
        let info = SessionInfo { width: clip.source_width, height: clip.source_height, frame_count: frames, codec_name: String::new(), codec_short: "made".into(), pix_fmt: String::new(), hw_accel: String::new(), source_timecode: None, drop_frame: false,
            time_base: (rate.den as i32, rate.num as i32), frame_rate: (rate.num as i32, rate.den as i32), intra_only: true, meta: Default::default(), duration_secs: frames as f64 / rate.as_f64(), tags: Default::default() };
        let index = Arc::new(FrameIndex::new(rate.den as i32, rate.num as i32, rate.num as i32, rate.den as i32, frames, true));
        Ok(Slot { clip: clip_index, decoder: SlotDecoder::Made(d), scrub: None, info, index, path: clip.media_path.clone(), src_rate: rate, src_in: clip.source_in, src_out: clip.source_out, positioned_at_in: false })
    }
    fn open(clip_index: usize, clip: &Clip, opts: &TransportOptions) -> Result<Slot, Error> {
        if clip.media_kind == ClipMediaKind::Audio { return Slot::open_audio(clip_index, clip) }
        if clip.media_kind == ClipMediaKind::Generated { return Slot::open_made(clip_index, clip) }
        // A remote sequence (canon row 624): a provider reads the file, frames come by number as from the sequence cache.
        if clip.media_kind == ClipMediaKind::RemoteSequence || (clip.media_kind == ClipMediaKind::Video && crate::remote_decoder::reads(&clip.media_path)) {
            let d = crate::remote_decoder::RemoteDecoder::open(&clip.media_path, opts.seq.read_ahead, opts.seq.read_behind, opts.uploader.clone())?;
            let (info, index) = (d.info.clone(), d.frame_index().clone());
            return Ok(Slot { clip: clip_index, decoder: SlotDecoder::Remote(d), scrub: None, info, index, path: clip.media_path.clone(), src_rate: clip.source_rate, src_in: clip.source_in, src_out: clip.source_out, positioned_at_in: false })
        }
        let src = if clip.media_kind == ClipMediaKind::ImageSequence { Source::Sequence { pattern: if clip.sequence_pattern.is_empty() { clip.media_path.clone() } else { clip.sequence_pattern.clone() }, rate: clip.source_rate, start: clip.sequence_start_frame, end: clip.sequence_end_frame, label: clip.name.clone() } } else { Source::File(clip.media_path.clone()) };
        // An image sequence min-image reads goes through QCView's sequence cache (step 2c); DPX / TGA / BMP stay on FFmpeg's image2.
        // `QCV_SEQ_FFMPEG=1` forces the image2 route (the A/B against the cache).
        if let Source::Sequence { pattern, rate, start, end, .. } = &src && cache_reads(pattern) && std::env::var_os("QCV_SEQ_FFMPEG").is_none() {
            let layer = if clip.sequence_exr_layer.is_empty() { opts.seq_layer.as_str() } else { clip.sequence_exr_layer.as_str() };
            let d = SequenceDecoder::open(pattern, *rate, *start, *end, opts.seq, layer)?;
            // the cache's wrap follows the loop from the open (QCView set it only on a toggle: a fresh sequence wrapped with loop off)
            d.cache().set_looping(opts.loop_enabled);
            d.seed_missing(&clip.sequence_missing);
            let mut d = d;
            if let Some(u) = &opts.uploader && std::env::var("QCV_SEQ_GPU_UPLOAD").as_deref() != Ok("0") { d.set_uploader(u.clone()); }
            let (info, index) = (d.info.clone(), d.frame_index().clone());
            return Ok(Slot { clip: clip_index, decoder: SlotDecoder::Sequence(d), scrub: None, info, index, path: clip.media_path.clone(), src_rate: clip.source_rate, src_in: clip.source_in, src_out: clip.source_out, positioned_at_in: false })
        }
        let open = OpenOptions { threads: opts.threads, hw: opts.hw.clone(), hw_intra: opts.hw_intra.clone(), seq: match &src { Source::Sequence { rate, start, .. } => Some(SeqOptions { rate: *rate, start_number: *start }), _ => None }, fast: false , live: None };
        let mut decoder = VideoDecoder::new(Policy::Clocked { lookahead: LOOKAHEAD });
        decoder.open(src.path(), &open)?;
        let info = decoder.info.clone().unwrap();
        let index = decoder.frame_index().cloned().ok_or_else(|| Error::Open("no frame index".into()))?;
        let scrub = match (&opts.scrub, &src) {
            (Some(so), Source::File(_)) => { let so = ScrubOptions { hw: opts.hw.clone(), hw_intra: opts.hw_intra.clone(), ..so.clone() }; match ScrubDecoder::open(src.path(), &so, index.clone(), decoder.external_sink()) { Ok(s) => Some(s), Err(e) => { log::warn!("Transport: no scrub decoder: {e}"); None } } }
            _ => None,
        };
        Ok(Slot { clip: clip_index, decoder: SlotDecoder::Video(decoder), scrub, info, index, path: clip.media_path.clone(), src_rate: clip.source_rate, src_in: clip.source_in, src_out: clip.source_out, positioned_at_in: false })
    }
}

struct FastSeek { dir: i32, speed: f64, started: Instant, last: Instant, last_tick: Instant, position_sec: f64 }

pub struct Transport {
    /// a playlist's clips' own audio routing, by the clip's file ([`Transport::set_clip_routing`]); empty = the player's one routing
    clip_routing: std::collections::HashMap<String, crate::audio::RoutingMode>,
    pub timeline: Timeline, pub timer: PlaybackTimer, pub audio: Box<dyn AudioHooks>, opts: TransportOptions, range_override: crate::RangeOverride,
    slots: Vec<Slot>, active: usize, /// the spare slot's open in flight: (clip index, the receiver)
    prewarm: Option<(usize, mpsc::Receiver<Result<Slot, Error>>)>,
    /// a clip that was NOT prewarmed, opening on a thread (the UI keeps running; the current picture holds): what to do on landing
    pending: Option<Pending>,
    /// an edit scrub (a trim / slip preview) is holding the scrub gesture
    edit_scrub: bool,
    rate: Rate, frames: i32, fps: f64,
    review_speed: f64, loop_enabled: bool, in_point: i32, out_point: i32,
    /// user intent, captured BEFORE the decoder flips — the loop wrap reads it to decide on the auto-resume
    user_wants_playback: bool,
    fast: Option<FastSeek>, modal_active: bool, modal_was_playing: bool, scrubbing: Option<bool>,
    /// a single video's scrub target (timeline frame): the clock moves once, on release (QCView's single-media scrub)
    scrub_pos: Option<i64>, /// the skim audio's drag velocity (QCView `scrubAudioMove`): (started, last ms, last s, EMA), and whether it runs
    skim: Option<(Instant, f64, f64, f64)>,
    /// a seek in flight on the active slot: (target SOURCE frame, the decoder's seek + publish counters when issued, issued at)
    seek_gate: Option<(i32, u32, u64, Instant)>,
    playlist_active: bool, pending_playlist_seek: Option<(f64, Instant)>, resume_after_playlist_seek: bool,
    pub stats: Stats, last_shown: Option<i64>, refreshes_on_current: i64, pub refresh_ms: f32, current: Option<FrameHandle>, first_landed: bool,
    /// `play` held the audio until the next picture lands (QCView releases on the first frame published after play)
    audio_hold_pending: bool,
    trace_play: Option<Instant>, trace_n: u32,
    /// dual view (row 211): a SIDE — its clock never integrates; the dual's master puts the playhead (`follow`)
    follower: bool, follow_frame: i64,
    /// the file the audio player has open: the ACTIVE clip's (QCView: the audio follows `sourcePathChanged` at every clip change)
    audio_path: String,
}

impl Transport {
    /// Single media: a one-clip locked timeline around the file (QCView's `loadSingleMedia`).
    pub fn open(src: &Source, opts: TransportOptions) -> Result<Transport, Error> { Transport::open_kind(src, false, opts) }
    /// An audio-only file (QCView's audio mode, canon row 277): the same one-clip timeline at 24 fps with no picture — the
    /// wall clock runs the playhead and the audio follows it.
    pub fn open_audio(path: &str, opts: TransportOptions) -> Result<Transport, Error> { Transport::open_kind(&Source::from_path(path, None), true, opts) }
    fn open_kind(src: &Source, audio: bool, opts: TransportOptions) -> Result<Transport, Error> {
        let probe_clip = Clip { media_path: src.path().to_string(), media_kind: if audio { ClipMediaKind::Audio } else if matches!(src, Source::Sequence { .. }) { ClipMediaKind::ImageSequence } else { ClipMediaKind::Video }, source_rate: match src { Source::Sequence { rate, .. } => *rate, _ => Rate::new(24, 1) }, sequence_start_frame: match src { Source::Sequence { start, .. } => *start as i64, _ => 1 }, sequence_end_frame: match src { Source::Sequence { end, .. } => *end as i64, _ => 1 }, ..Clip::empty() };
        let slot = Slot::open(0, &probe_clip, &opts)?;
        let rate = slot.info.rate(); let frames = slot.info.frame_count as i64;
        let mut editor = Editor::default();
        editor.load_single_media(&MediaInfo { id: String::new(), name: src.display(), path: src.path().to_string(), kind: probe_clip.media_kind, rate, duration: frames, width: slot.info.width, height: slot.info.height, has_audio: audio, sequence_pattern: String::new(), sequence_start_frame: probe_clip.sequence_start_frame, sequence_end_frame: probe_clip.sequence_start_frame + frames - 1, sequence_exr_layer: String::new(), sequence_missing: vec![] });
        let seq_layer = opts.seq_layer.clone();
        let mut t = Transport::from_timeline(editor.timeline, opts, false);
        if probe_clip.media_kind == ClipMediaKind::ImageSequence { t.timeline.tracks[0].clips[0].sequence_exr_layer = seq_layer; }   // the hover keys carry it
        let first = t.timeline.tracks[0].clips[0].clone();
        let mut slot = slot; slot.clip = 0; slot.src_rate = first.source_rate; slot.src_in = first.source_in; slot.src_out = first.source_out;
        t.slots.push(slot); t.active = 0;
        if audio { t.first_landed = true; return Ok(t) }   // no picture to land: no seek gate
        // QCView's open: the decoder opens PAUSED and WindowManager ends with seekToFrame(0) — the pending seek runs whatever the
        // play state and publishes frame 0 through the seek gate; the gate captures the counts BEFORE the seek so the landing counts
        let (seeks_before, seq_before) = (t.slots[0].decoder.seeks_performed(), t.slots[0].decoder.published_seq());
        t.seek_gate = Some((0, seeks_before, seq_before, Instant::now()));
        t.slots[0].decoder.seek_to_frame(0);
        Ok(t)
    }
    /// A playlist (`Editor::load_playlist`'s timeline): the first non-gap clip opens on slot A positioned at its in-point,
    /// the next one prewarms on B (QCView's `startPlaylist` → `playlistAdvanceToClip(0, autoplay = false)`).
    pub fn open_playlist(timeline: Timeline, opts: TransportOptions) -> Result<Transport, Error> {
        let mut t = Transport::from_timeline(timeline, opts, true);
        let Some(first) = t.find_non_gap_clip(0, 1) else { return Err(Error::Open("empty playlist".into())) };
        let clip = t.timeline.tracks[0].clips[first].clone();
        let slot = Slot::open(first, &clip, &t.opts)?;
        slot.decoder.seek_to_frame(clip.source_in as i32);
        if slot.decoder.is_audio_only() { t.first_landed = true; }   // an audio clip first: no picture to land
        else { t.seek_gate = Some((clip.source_in as i32, slot.decoder.seeks_performed(), slot.decoder.published_seq(), Instant::now())); }
        t.slots.push(slot); t.active = 0;
        t.timer.seek(clip.start as f64 / t.fps);
        t.ensure_prewarm();
        Ok(t)
    }
    fn from_timeline(timeline: Timeline, opts: TransportOptions, playlist: bool) -> Transport {
        let rate = timeline.rate; let fps = rate.as_f64(); let frames = timeline.duration as i32;
        let mut timer = PlaybackTimer::new();
        timer.set_frame_rate(fps); timer.set_duration(if fps > 0.0 { frames as f64 / fps } else { 0.0 }); timer.set_clock_policy(opts.clock_policy); timer.set_looping(opts.loop_enabled);
        Transport { clip_routing: Default::default(), timeline, timer, audio: Box::new(NoAudio), loop_enabled: opts.loop_enabled, refresh_ms: opts.refresh_ms, opts, range_override: crate::RangeOverride::Auto,
            slots: vec![], active: 0, prewarm: None, pending: None, edit_scrub: false, rate, frames, fps,
            review_speed: 1.0, in_point: -1, out_point: -1, user_wants_playback: false,
            fast: None, modal_active: false, modal_was_playing: false, scrubbing: None, scrub_pos: None, skim: None, seek_gate: None,
            playlist_active: playlist, pending_playlist_seek: None, resume_after_playlist_seek: false,
            stats: Stats::default(), last_shown: None, refreshes_on_current: 0, current: None, first_landed: false, audio_hold_pending: false, trace_play: None, trace_n: 0, follower: false, follow_frame: 0, audio_path: String::new() }
    }
    /// The timeline changed under us (an edit): durations re-seat; the active clip index is re-found by id order.
    pub fn set_timeline(&mut self, timeline: Timeline) {
        self.timeline = timeline; self.frames = self.timeline.duration as i32;
        self.timer.set_duration(if self.fps > 0.0 { self.frames as f64 / self.fps } else { 0.0 });
        for s in &mut self.slots { if let Some(c) = self.timeline.tracks.first().and_then(|t| t.clips.get(s.clip)) { if s.src_in != c.source_in { s.positioned_at_in = false; } s.src_in = c.source_in; s.src_out = c.source_out; } }
        self.ensure_prewarm();   // a waiting clip whose in point moved is parked again (it came in at its old one)
    }

    /// QCView `TimelineController::setFrameRate` (the image-sequence inspector's chips): retune a single sequence in place —
    /// the frame count stays, the same frame stays under the playhead, in/out (frames) stay, the cache keeps its frames.
    pub fn set_sequence_rate(&mut self, rate: Rate) -> bool {
        if self.playlist_active || rate == self.rate || rate.as_f64() <= 0.0 || self.slots[self.active].decoder.as_sequence().is_none() { return false }
        let frame = self.current_frame();
        self.rate = rate; self.fps = rate.as_f64(); self.timeline.rate = rate;
        if let Some(c) = self.timeline.tracks.first_mut().and_then(|t| t.clips.first_mut()) { c.source_rate = rate; }
        let s = &mut self.slots[self.active];
        s.src_rate = rate;
        if let SlotDecoder::Sequence(d) = &mut s.decoder { d.set_rate(rate); s.info = d.info.clone(); s.index = d.frame_index().clone(); }
        self.timer.set_frame_rate(self.fps); self.timer.set_duration(self.frames as f64 / self.fps); self.timer.seek(frame as f64 / self.fps);
        self.push_in_out_to_timer();
        true
    }

    /// QCView `setImageSeqLayer`: the cache reloads at the new EXR layer (its generation bumps, the window refills); the
    /// clip carries it so the hover thumbnails key on it.
    pub fn set_sequence_layer(&mut self, layer: &str) -> bool {
        let a = self.active;
        let Some(d) = self.slots[a].decoder.as_sequence() else { return false };
        if d.cache().layer() == layer { return false }
        d.cache().set_layer(layer);
        let clip = self.slots[a].clip;
        if let Some(c) = self.timeline.tracks.first_mut().and_then(|t| t.clips.get_mut(clip)) { c.sequence_exr_layer = layer.to_string(); }
        let f = self.current_frame(); self.slots[a].decoder.seek_to_frame(f);   // re-show the frame under the playhead at the new layer
        true
    }

    // ---- reads --------------------------------------------------------------------------------------------------
    pub fn info(&self) -> &SessionInfo { &self.slots[self.active].info }
    /// The active clip's metadata (the Inspector's rows come from `qcv-meta` on the project side; this is the session's).
    pub fn probe(&self) -> VideoMetadata { qcv_meta::extract(&self.slots[self.active].path) }
    pub fn decoder(&self) -> &SlotDecoder { &self.slots[self.active].decoder }
    pub fn scrub(&mut self) -> Option<&mut ScrubDecoder> { self.slots[self.active].scrub.as_mut() }
    pub fn active_slot(&self) -> &Slot { &self.slots[self.active] }
    pub fn frame_index(&self) -> &Arc<FrameIndex> { &self.slots[self.active].index }
    pub fn rate(&self) -> Rate { self.rate }
    /// timeline frames
    pub fn frame_count(&self) -> i32 { self.frames }
    pub fn path(&self) -> &str { &self.slots[self.active].path }
    pub fn current(&self) -> Option<&FrameHandle> { self.current.as_ref() }
    /// the first frame has landed (the clock is seated)
    pub fn started(&self) -> bool { self.first_landed }
    pub fn is_playing(&self) -> bool { self.timer.is_playing() }
    /// played through to the end, not looping (QCView: "play stops at the end")
    pub fn at_end(&self) -> bool { !self.loop_enabled && self.timer.duration() > 0.0 && self.timer.position() >= self.timer.duration() && !self.timer.is_playing() }
    /// the TIMELINE frame under the playhead (`currentFrameUnified`)
    pub fn current_frame(&self) -> i32 { self.scrub_pos.map(|f| f as i32).unwrap_or_else(|| self.timer.current_frame()).clamp(0, (self.frames - 1).max(0)) }
    pub fn review_speed(&self) -> f64 { self.review_speed }
    pub fn loop_enabled(&self) -> bool { self.loop_enabled }
    /// QCView's per-clip Range override (Inspector ▸ Color ▸ Range: Auto / Full / Limited) on the active clip's stream and scrub decoders.
    pub fn set_range_override(&mut self, r: crate::RangeOverride) {
        self.range_override = r;
        let slot = &mut self.slots[self.active];
        slot.decoder.set_range_override(r);
        if let Some(sc) = slot.scrub.as_mut() { sc.set_range_override(r); }
    }
    pub fn range_override(&self) -> crate::RangeOverride { self.range_override }
    /// The thumbnail cache's key for the open video (its Range override included).
    pub fn thumb_key(&self) -> String {
        let key = crate::thumbnail_cache::range_key(self.path(), self.range_override);
        if self.decoder().as_remote().is_some_and(|r| r.display()) { key + crate::thumbnail_cache::VIEW_DISPLAY } else { key }
    }
    pub fn in_point(&self) -> i32 { self.in_point }
    pub fn out_point(&self) -> i32 { self.out_point }
    pub fn has_in_out_range(&self) -> bool { self.in_point >= 0 && self.out_point > self.in_point }
    pub fn is_fast_seeking(&self) -> bool { self.fast.is_some() }
    pub fn modal_active(&self) -> bool { self.modal_active }
    pub fn seek_in_flight(&self) -> bool { self.seek_gate.is_some() || self.pending.is_some() || self.pending_playlist_seek.is_some() }   // a clip still opening off-thread (or the 50-ms debounce) counts
    pub fn is_playlist(&self) -> bool { self.playlist_active }
    /// The clip under the playhead is an audio-only file: nothing is shown for it.
    pub fn is_audio_only(&self) -> bool { self.slots[self.active].decoder.is_audio_only() }
    pub fn active_clip_index(&self) -> usize { self.slots[self.active].clip }
    pub fn prewarmed_clip(&self) -> Option<usize> { self.slots.iter().enumerate().find(|(i, _)| *i != self.active).map(|(_, s)| s.clip) }
    fn clip(&self, i: usize) -> Option<&Clip> { self.timeline.tracks.first().and_then(|t| t.clips.get(i)) }
    /// timeline frame → (clip index, source frame) through the flattener
    fn resolve(&self, tl_frame: i64) -> Option<(usize, i64)> {
        let t = self.timeline.tracks.first()?;
        let c = self.timeline.visible_clip_at(tl_frame)?;
        let i = t.clips.iter().position(|x| x.id == c.id)?;
        Some((i, self.timeline.timeline_to_source(c, tl_frame)?))
    }
    fn tl_frame_of(&self, slot: &Slot, src_frame: i64) -> i64 { let start = self.clip(slot.clip).map(|c| c.start).unwrap_or(0); start + rescale(src_frame - slot.src_in, slot.src_rate, self.rate) }
    /// `playlistFindNonGapClip`
    fn find_non_gap_clip(&self, from: isize, dir: isize) -> Option<usize> {
        let t = self.timeline.tracks.first()?; let mut i = from;
        while i >= 0 && (i as usize) < t.clips.len() { if !t.clips[i as usize].is_gap { return Some(i as usize) } i += dir; }
        None
    }

    // ---- dual view: a side following the master (row 211) ------------------------------------------------------------
    /// Make this transport a dual side: its clock stops integrating and `follow` sets it; loop wraps and the end are the master's.
    pub fn set_follower(&mut self, on: bool) { self.follower = on; }
    /// Drop this transport with its decoder slots joined on threads (a dual side replaced: seconds on a NAS / Windows).
    pub fn retire(mut self) { for sl in self.slots.drain(..) { drop_off_thread(sl); } }
    pub fn is_follower(&self) -> bool { self.follower }
    /// The master put the playhead on this side's timeline frame `frame` (may be past the end: nothing shows there).
    pub fn follow(&mut self, frame: i64) {
        self.follow_frame = frame;
        if self.fps <= 0.0 || self.seek_gate.is_some() { return }   // a landing in flight re-seats the clock itself
        let f = frame.clamp(0, (self.frames as i64 - 1).max(0));
        if f != self.timer.current_frame() as i64 { self.timer.seek(f as f64 / self.fps); }
    }
    /// A picture exists at this side's timeline frame (inside the timeline, on a clip — not a gap).
    pub fn has_picture_at(&self, frame: i64) -> bool { frame >= 0 && frame < self.frames as i64 && self.resolve(frame).is_some() }

    // ---- play / pause ---------------------------------------------------------------------------------------------
    pub fn play(&mut self) {
        self.user_wants_playback = true;
        if self.at_end() && !self.follower { self.seek_to_frame(0); }   // play from the end restarts (the timer clamps at duration); a dual side's restart is the master's
        self.timer.play(); self.slots[self.active].decoder.play();
        if std::env::var_os("QCV_AUDIO_TRACE").is_some() { self.trace_play = Some(Instant::now()); self.trace_n = 12; log::info!("trace: play() at timer {:.4}", self.timer.position()); }
        // audio-only: there is no first picture to wait for — the audio starts with the clock (QCView: timer->play, m_audio->play)
        if self.audio.has_audio() && self.is_audio_only() { let p = self.audio_position(); self.audio.seek(p); self.audio.play(); return }
        if self.audio.has_audio() { let p = self.audio_position(); self.audio.seek(p); self.audio.set_hold(true); self.audio.play(); self.audio_hold_pending = true; }
    }
    pub fn pause(&mut self) {
        self.user_wants_playback = false;
        self.timer.pause(); self.slots[self.active].decoder.pause(); self.audio.pause();
    }
    pub fn toggle_playback(&mut self) { if self.timer.is_playing() { self.pause() } else { self.play() } }

    // ---- seeks (timeline time) ------------------------------------------------------------------------------------
    /// The canonical seek. `seconds` is a TIMELINE position.
    pub fn seek_to_time(&mut self, seconds: f64) {
        let seconds = seconds.max(0.0);
        if self.playlist_active { self.pending_playlist_seek = Some((seconds, Instant::now())); return }   // coalesced; `tick` fires it
        if self.fps <= 0.0 { return }
        let tl = ((seconds * self.fps).round() as i64).clamp(0, (self.frames as i64 - 1).max(0));
        let Some((_, src)) = self.resolve(tl) else { return };
        self.issue_seek(tl, src as i32);
    }
    pub fn seek_to_frame(&mut self, frame: i32) { if self.fps > 0.0 { self.seek_to_time(frame as f64 / self.fps) } }
    /// Pauses the decoder NOW so it stops publishing pre-seek frames through the debounce; the commit resumes it.
    pub fn seek_to_frame_and_resume(&mut self, frame: i32, resume: bool) {
        if resume && self.playlist_active && self.slots[self.active].decoder.is_playing() { self.slots[self.active].decoder.pause(); }
        self.resume_after_playlist_seek = resume;
        self.seek_to_frame(frame);
    }
    pub fn seek_to_start(&mut self) { self.seek_to_frame(0) }
    pub fn seek_to_end(&mut self) { if self.frames > 0 { self.seek_to_frame(self.frames - 1) } }
    /// Pause first — stepping while playing is ambiguous (the wall clock would race the step); clamp to the media.
    pub fn step_frames(&mut self, delta: i32) {
        if delta == 0 { return }
        if self.is_playing() { self.pause(); }
        let target = (self.current_frame() + delta).clamp(0, (self.frames - 1).max(0));
        self.seek_to_frame(target);
    }
    fn issue_seek(&mut self, tl_frame: i64, src_frame: i32) {
        // audio-only (QCView: `timer->seek(s)` then `m_audio->seek(s)`, playing or not): nothing lands, so no gate
        if self.is_audio_only() { self.seek_gate = None; self.timer.seek(tl_frame as f64 / self.fps); self.slots[self.active].decoder.seek_to_frame(src_frame); let p = self.audio_position(); self.audio.seek(p); return }
        let d = &self.slots[self.active].decoder;
        self.seek_gate = Some((src_frame, d.seeks_performed(), d.published_seq(), Instant::now()));
        self.timer.seek(tl_frame as f64 / self.fps);   // immediate feedback for readouts; the landing re-seats it exactly
        self.slots[self.active].decoder.seek_to_frame(src_frame);
        if !self.is_playing() { let p = self.audio_position(); self.audio.seek(p); }
    }
    /// `applyPlaylistSeek`: the clip containing `pos` (past the end → the last non-gap; inside a gap → the next non-gap, else
    /// the previous); swap if it isn't the active one (the prewarmed slot when it matches, a fresh open otherwise); then
    /// the decoder seek to the source frame, the timer to `pos`, the deferred resume.
    fn apply_playlist_seek(&mut self, pos: f64) {
        if !self.playlist_active || self.fps <= 0.0 { return }
        let Some(track) = self.timeline.tracks.first() else { return };
        let tl = (pos * self.fps).round() as i64;
        let mut target = track.clips.iter().position(|c| c.contains(tl));
        if target.is_none() { target = self.find_non_gap_clip(track.clips.len() as isize - 1, -1); }
        let Some(mut target) = target else { return };
        if track.clips[target].is_gap { let Some(t) = self.find_non_gap_clip(target as isize, 1).or_else(|| self.find_non_gap_clip(target as isize, -1)) else { return }; target = t; }
        let was_playing = self.timer.is_playing();
        let (start, src_in, src_rate) = { let c = &self.timeline.tracks[0].clips[target]; (c.start, c.source_in, c.source_rate) };
        let src = src_in + rescale(tl - start, self.rate, src_rate);
        if target != self.slots[self.active].clip { if !self.swap_to(target, was_playing) { self.set_after(After::Seek(tl, src as i32)); self.timer.seek(tl as f64 / self.fps); return } }
        else { self.pending = None; }   // back on the active clip: a pending open for another clip is stale
        self.issue_seek(tl, src as i32);
        if self.resume_after_playlist_seek { self.resume_after_playlist_seek = false; self.slots[self.active].decoder.play(); if !self.timer.is_playing() { self.timer.play(); } }
    }
    /// `playlistAdvanceToClip`: make `clip` the active one — the prewarmed slot when it holds that clip, else a fresh open
    /// (QCView's path); position on `src_frame` or the in-point; autoplay as asked.
    /// Make `clip` the active one. A prewarmed / already-open slot swaps NOW (true). Otherwise the clip opens on a thread and
    /// the swap lands in `pump_pending` (false) — DEVIATION from QCView's synchronous `playlistAdvanceToClip`: its open costs
    /// ~50–100 ms; ours on 5.7K ProRes from a NAS on Windows took ~4 s and froze the UI mid-scrub (2026-11-08).
    fn swap_to(&mut self, clip: usize, autoplay: bool) -> bool {
        self.pump_prewarm();
        if let Some(i) = self.slots.iter().position(|s| s.clip == clip) {
            if i != self.active { self.slots[self.active].decoder.pause(); self.active = i; self.stats.swaps_prewarmed += 1; }
            self.slots[self.active].positioned_at_in = false;
            self.pending = None;
            self.last_shown = None; self.seek_gate = None;
            if autoplay { self.slots[self.active].decoder.play(); }
            self.audio_follows_clip();
            self.ensure_prewarm();
            return true
        }
        if let Some(p) = self.pending.as_mut() { if p.clip == clip { p.autoplay = autoplay; return false } }
        let Some(c) = self.clip(clip).cloned() else { return false };
        let opts = self.opts.clone();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new().name("qcv-swap-open".into()).spawn(move || { let r = Slot::open(clip, &c, &opts).map(|s| { s.decoder.seek_to_frame(c.source_in as i32); s }); if let Err(mpsc::SendError(r)) = tx.send(r) { if let Ok(s) = r { drop(s); } } }).ok();
        self.pending = Some(Pending { clip, rx, autoplay, after: After::AtIn });   // a newer target replaces an older pending open (its slot is dropped on its thread)
        false
    }
    fn set_after(&mut self, after: After) { if let Some(p) = self.pending.as_mut() { p.after = after; } }
    /// A pending swap whose clip has opened lands: the spare slot takes it (the old one dropped off-thread), the latest target applies.
    fn pump_pending(&mut self) {
        let Some(p) = &self.pending else { return };
        let r = match p.rx.try_recv() { Ok(r) => r, Err(mpsc::TryRecvError::Empty) => return, Err(mpsc::TryRecvError::Disconnected) => { self.pending = None; return } };
        let p = self.pending.take().unwrap();
        let s = match r { Ok(s) => s, Err(e) => { log::warn!("Transport: open of clip {}: {e}", p.clip); return } };
        self.slots[self.active].decoder.pause();
        self.active = self.place(s);
        self.stats.swaps_opened += 1;
        self.last_shown = None; self.seek_gate = None;
        match p.after {
            After::Scrub(src) => { let sl = &mut self.slots[self.active]; if let Some(sd) = &mut sl.scrub { sd.request_frame(src); } else { sl.decoder.seek_to_frame(src); } }
            After::Seek(tl, src) => { self.issue_seek(tl, src); if self.resume_after_playlist_seek { self.resume_after_playlist_seek = false; self.slots[self.active].decoder.play(); if !self.timer.is_playing() { self.timer.play(); } } }
            After::AtIn => {}
        }
        if p.autoplay { self.slots[self.active].decoder.play(); }
        self.audio_follows_clip();
        log::info!("Transport: clip {} opened off the UI thread", p.clip);
        self.ensure_prewarm();
    }
    /// A slot that has opened takes its place: the spare one's, of the pair. Clips that are MADE have a pair of their own
    /// beside it, so that a frame of black between two passes of a video does not close the video (canon row 673).
    fn place(&mut self, s: Slot) -> usize {
        let made = s.decoder.is_made();
        if self.slots.iter().filter(|o| o.decoder.is_made() == made).count() >= 2 && let Some(i) = (0..self.slots.len()).find(|i| *i != self.active && self.slots[*i].decoder.is_made() == made) {
            let old = std::mem::replace(&mut self.slots[i], s); drop_off_thread(old); return i
        }
        self.slots.push(s); self.slots.len() - 1
    }
    /// The next non-gap clip after the active one (the first one when looping at the end) opens on the spare slot, on a
    /// thread, positioned at its in-point — ready before the cut.
    fn ensure_prewarm(&mut self) {
        if !self.playlist_active { return }
        let active_clip = self.slots[self.active].clip;
        let next = self.find_non_gap_clip(active_clip as isize + 1, 1).or_else(|| if self.loop_enabled { self.find_non_gap_clip(0, 1) } else { None });
        let Some(next) = next else { return };
        if next == active_clip { return }
        if let Some(i) = self.slots.iter().position(|s| s.clip == next) {
            if i != self.active && !self.slots[i].positioned_at_in { let s = &mut self.slots[i]; s.decoder.pause(); s.decoder.seek_to_frame(s.src_in as i32); s.positioned_at_in = true; }   // the loop's return to a clip already open: re-park it
            return
        }
        if let Some((c, _)) = &self.prewarm { if *c == next { return } }
        let Some(clip) = self.clip(next).cloned() else { return };
        let opts = self.opts.clone();
        let (tx, rx) = mpsc::channel();
        thread::Builder::new().name("qcv-prewarm".into()).spawn(move || { let r = Slot::open(next, &clip, &opts).map(|mut s| { s.decoder.seek_to_frame(clip.source_in as i32); s.positioned_at_in = true; s }); tx.send(r).ok(); }).ok();
        self.prewarm = Some((next, rx));
    }
    /// A finished prewarm lands in the spare slot.
    fn pump_prewarm(&mut self) {
        let Some((clip, rx)) = &self.prewarm else { return };
        let clip = *clip;
        match rx.try_recv() {
            Ok(Ok(s)) => { self.prewarm = None; self.place(s); log::info!("Transport: prewarmed clip {clip}"); }
            Ok(Err(e)) => { self.prewarm = None; log::warn!("Transport: prewarm of clip {clip}: {e}"); }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => { self.prewarm = None; }
        }
    }

    // ---- the scrub gesture (TimelinePanel: press pauses, moves preview through the scrub decoder, release seeks) ----
    pub fn begin_scrub(&mut self) {
        if self.scrubbing.is_some() { return }
        let was_playing = self.is_playing();
        if was_playing { self.timer.pause(); self.audio.pause(); }
        // QCView's press pauses the STREAMING decoder unconditionally (TimelinePanel.qml pressAt: `videoDecoder.pause()`), not
        // only when the clock ran: the decoder opens in its decoding state to prefill the clocked lookahead while the timer is
        // paused, and a live decoder refills the slot behind every scrub preview the moment the preview clears it — the tick
        // then shows ITS frames (the clip "plays" toward the pointer; 398 stream frames vs 132 previews in the 2026-11-07 trace).
        self.slots[self.active].decoder.pause();
        self.scrubbing = Some(was_playing);
    }
    /// The clock moves per scrub move only where QCView moves it (playlists `scrubToTimelineFrame`, image sequences `commitTime`);
    /// a single video's drag drives the scrub decoder alone and seeks the timer once, on release.
    fn scrub_moves_clock(&self) -> bool { self.playlist_active || self.slots[self.active].decoder.is_frame_addressed() || self.is_audio_only() }   // audio-only: QCView's `commitTime` per move
    /// QCView `beginScrubAudio` / `scrubAudioMove`: the shuttle grain engine at the drag's velocity — signed source-seconds per
    /// wall second, clamped to ±32, EMA-smoothed with a dt-scaled alpha (τ = 40 ms). Speed 0 at the press: the engine's hold
    /// detection keeps it silent until the drag moves. Image sequences and clips without audio have none.
    fn skim_audio(&mut self, tl: i64) {
        if self.fps <= 0.0 || self.slots[self.active].decoder.is_frame_addressed() || !self.audio.has_audio() { return }
        let sec = tl as f64 / self.fps;
        let (path, src) = self.audio_source_at(sec);
        match &mut self.skim {
            None => { self.skim = Some((Instant::now(), 0.0, sec, 0.0)); self.audio.begin_shuttle(&path, src, 0.0); }
            Some((t0, last_ms, last_s, ema)) => {
                let now = t0.elapsed().as_secs_f64() * 1000.0; let dt = (now - *last_ms) * 1e-3;
                if dt > 0.0005 { let v = ((sec - *last_s) / dt).clamp(-32.0, 32.0); let alpha = 1.0 - (-dt / 0.040).exp(); *ema += alpha * (v - *ema); *last_ms = now; *last_s = sec; }
                let speed = *ema;
                if self.audio.shuttle_active() { self.audio.shuttle_target(&path, src, speed); }
            }
        }
    }
    /// `frame` is a TIMELINE frame; a cross-clip drag swaps first (QCView pays the open there too).
    pub fn scrub_to_frame(&mut self, frame: i32) {
        let tl = (frame as i64).clamp(0, (self.frames as i64 - 1).max(0));
        let Some((clip, src)) = self.resolve(tl) else { return };
        if clip != self.slots[self.active].clip { if !self.swap_to(clip, false) { self.set_after(After::Scrub(src as i32)); if self.fps > 0.0 { self.timer.seek(tl as f64 / self.fps); } self.seek_gate = None; return } }
        else { self.pending = None; }
        let s = &mut self.slots[self.active];
        if let Some(sd) = &mut s.scrub { sd.request_frame(src as i32); } else { s.decoder.scrub_to(src as i32); }
        if self.scrub_moves_clock() { if self.fps > 0.0 { self.timer.seek(tl as f64 / self.fps); } } else { self.scrub_pos = Some(tl); }
        self.seek_gate = None;
        if self.scrubbing.is_some() && !self.edit_scrub { self.skim_audio(tl); }
    }
    /// The heavy decoder seek lands here; playback resumes if the press interrupted it.
    pub fn end_scrub(&mut self) {
        let Some(was_playing) = self.scrubbing.take() else { return };
        // QCView's release: the skim audio stops FIRST (the commit below re-seats the normal pipeline), then the clock moves once
        if self.skim.take().is_some() && self.audio.shuttle_active() { self.audio.end_shuttle(); }
        let tl = self.current_frame() as i64;
        if self.scrub_pos.take().is_some() && self.fps > 0.0 { self.timer.seek(tl as f64 / self.fps); }
        if let Some((_, src)) = self.resolve(tl) { self.issue_seek(tl, src as i32); }
        if was_playing { self.play(); }
    }
    pub fn is_scrubbing(&self) -> bool { self.scrubbing.is_some() }
    /// QCView `previewEditScrubFrame` (playlist): show SOURCE frame `src` of clip `clip_id` through the scrub decoder — only when
    /// that clip is the active one (the shared scrub decoder is open on it; another clip shows nothing, as in QCView). The first
    /// call pauses like a scrub press (`beginEditScrub`); the clock never moves.
    pub fn edit_preview(&mut self, clip_id: &str, src: i64) -> bool {
        // the active clip — or any clip on the same file (a dual side cut in two: one file, one scrub decoder serves both)
        let active_id = self.timeline.tracks.first().and_then(|t| t.clips.get(self.slots[self.active].clip)).map(|c| c.id.clone());
        let same_file = self.timeline.tracks.first().and_then(|t| t.clips.iter().find(|c| c.id == clip_id)).is_some_and(|c| c.media_path == self.slots[self.active].path);
        if active_id.as_deref() != Some(clip_id) && !same_file { return false }
        if self.scrubbing.is_none() { self.begin_scrub(); self.edit_scrub = true; }
        let s = &mut self.slots[self.active];
        if let Some(sd) = &mut s.scrub { sd.request_frame(src.max(0) as i32); } else { s.decoder.seek_to_frame(src.max(0) as i32); }
        true
    }
    /// QCView `endEditScrub`: the pre-edit frame again (the timer never moved), playback resumes if the press interrupted it.
    pub fn end_edit_preview(&mut self) {
        if !std::mem::take(&mut self.edit_scrub) { return }
        let f = self.current_frame(); self.scrub_to_frame(f); self.end_scrub();
    }
    /// A playlist's clips keep the routing chosen for their own file (QCView's per-clip choice; the port played every clip
    /// of a playlist with the one routing the player had). `by_path`: each clip's file → its routing; a file not named is
    /// Auto. Takes effect at once for the clip that is playing and at every cut after.
    pub fn set_clip_routing(&mut self, by_path: std::collections::HashMap<String, crate::audio::RoutingMode>) {
        self.clip_routing = by_path; let path = self.audio_path.clone(); self.route_for(&path);
    }
    fn route_for(&mut self, path: &str) {
        if self.clip_routing.is_empty() { return }
        let m = self.clip_routing.get(path).copied().unwrap_or(crate::audio::RoutingMode::Auto);
        if self.audio.routing_mode() != m { self.audio.set_routing_mode(m); }
    }
    /// Install an audio player (QCView's `AudioPlayer`): opens the active clip's audio on it.
    pub fn set_audio(&mut self, mut audio: Box<dyn AudioHooks>) {
        let path = self.path().to_string();
        if !self.clip_routing.is_empty() { audio.set_routing_mode(self.clip_routing.get(&path).copied().unwrap_or(crate::audio::RoutingMode::Auto)); }
        if !path.is_empty() && !self.slots[self.active].decoder.is_made() { audio.open(&path); }
        self.audio = audio; self.audio_path = path;
    }
    /// The active clip changed (a playlist's cut, a seek or a drag into another clip): the audio player opens THAT clip's
    /// file — QCView's `playlistAdvanceToClip` reopens it through `sourcePathChanged`. The port had opened the first clip's
    /// file once and played it under every clip (found 2026-11-11). A clip with no audio stream leaves the player silent.
    /// Synchronous, as QCView's: a few ms on a local disk.
    fn audio_follows_clip(&mut self) {
        let path = self.slots[self.active].path.clone();
        if path == self.audio_path { return }
        self.audio_path = path.clone();
        if self.slots[self.active].decoder.is_made() { self.audio.close(); self.audio_hold_pending = false; return }   // black is silent
        self.route_for(&path);
        self.audio.open(&path);
        self.audio_hold_pending = false;
        if self.audio.has_audio() { self.audio.set_tempo(self.review_speed); let p = self.audio_position(); self.audio.seek(p); if self.timer.is_playing() && self.scrubbing.is_none() && self.fast.is_none() { self.audio.play(); } }
    }

    // ---- review speed ---------------------------------------------------------------------------------------------
    pub fn set_review_speed(&mut self, speed: f64) {
        let speed = speed.clamp(0.25, 4.0);
        if (self.review_speed - speed).abs() < 1e-9 { return }
        self.review_speed = speed;
        for s in &self.slots { s.decoder.set_playback_speed(speed); }
        self.timer.set_playback_speed(speed);
        if self.audio.has_audio() { self.audio.set_tempo(speed); let p = self.audio_position(); self.audio.seek(p); }
        log::info!("Transport: review speed {speed:.2}x");
    }
    pub fn cycle_review_speed(&mut self) {
        let (mut nearest, mut best) = (0usize, f64::MAX);
        for (i, s) in REVIEW_SPEEDS.iter().enumerate() { let d = (s - self.review_speed).abs(); if d < best { best = d; nearest = i; } }
        self.set_review_speed(REVIEW_SPEEDS[(nearest + 1) % REVIEW_SPEEDS.len()]);
    }

    // ---- loop + in / out ------------------------------------------------------------------------------------------
    pub fn set_loop_enabled(&mut self, on: bool) {
        if self.loop_enabled == on { return }
        self.loop_enabled = on;
        self.timer.set_looping(on);   // the timer wraps the whole timeline; a playlist's wrap resolves to its first clip
        self.push_in_out_to_timer();
        if on { self.ensure_prewarm(); }
    }
    /// In / out points are off in playlist mode (the TransportBar hides them there).
    pub fn set_in_point_at_current(&mut self) {
        if self.frames <= 0 || self.playlist_active { return }
        let new_in = self.current_frame().clamp(0, self.frames - 1);
        if self.out_point >= 0 && new_in >= self.out_point { self.out_point = -1; }   // "I clears O when they'd cross"
        if new_in == self.in_point { return }
        self.in_point = new_in; self.push_in_out_to_timer();
        if self.has_in_out_range() && !self.loop_enabled { self.set_loop_enabled(true); }   // auto-enable once the range becomes valid
    }
    pub fn set_out_point_at_current(&mut self) {
        if self.frames <= 0 || self.playlist_active { return }
        let new_out = self.current_frame().clamp(0, self.frames - 1);
        if self.in_point >= 0 && new_out <= self.in_point { self.in_point = -1; }
        if new_out == self.out_point { return }
        self.out_point = new_out; self.push_in_out_to_timer();
        if self.has_in_out_range() && !self.loop_enabled { self.set_loop_enabled(true); }
    }
    /// Both points at once, for a file whose points were kept (the transcoder's list); -1 = none. `out` is the last frame kept.
    pub fn set_in_out_points(&mut self, in_point: i32, out_point: i32) {
        if self.playlist_active || self.frames <= 0 { return } let last = self.frames - 1;
        self.in_point = in_point.clamp(-1, last); self.out_point = out_point.clamp(-1, last); if self.out_point >= 0 && self.in_point >= self.out_point { self.in_point = -1; }
        self.push_in_out_to_timer();
    }
    pub fn clear_in_out_points(&mut self) { if self.in_point < 0 && self.out_point < 0 { return } self.in_point = -1; self.out_point = -1; self.push_in_out_to_timer(); }
    fn push_in_out_to_timer(&mut self) {
        if self.fps <= 0.0 || !self.has_in_out_range() { self.timer.set_loop_range(0.0, 0.0); }
        else { self.timer.set_loop_range(self.in_point as f64 / self.fps, (self.out_point + 1) as f64 / self.fps); }   // out is inclusive: +1 so the wrap fires after it shows
        // network read-ahead: loop on + a range → hydrate the whole range under review; otherwise the playhead window only
        let hydrate = self.loop_enabled && self.has_in_out_range() && !self.playlist_active;
        self.slots[self.active].decoder.set_read_ahead_range(if hydrate { self.in_point } else { -1 }, if hydrate { self.out_point } else { -1 });
        // an image sequence's cache: wrap with the loop, fill only [in, out] when a range is set (QCView's `setLoopRange` —
        // "save disk I/O for long sequences where the user is reviewing a small region"); off in playlist mode
        if let Some(seq) = self.slots[self.active].decoder.as_sequence() {
            let c = seq.cache();
            c.set_looping(self.loop_enabled);
            if self.has_in_out_range() && !self.playlist_active { c.set_loop_range(self.in_point, self.out_point) } else { c.clear_loop_range() }
        }
    }

    // ---- the shuttle (hold-to-fast-seek) ----------------------------------------------------------------------------
    pub fn start_fast_seek(&mut self, direction: i32, now: Instant) {
        if direction == 0 { return }
        let direction = direction.signum();
        if let Some(f) = &self.fast { if f.dir == direction { return } }   // re-press / repeat: no-op; opposite: restart snappy
        if self.review_speed != 1.0 { self.set_review_speed(1.0); }        // shuttle and review speed are mutually exclusive
        if self.is_playing() { self.timer.pause(); self.audio.pause(); }
        self.slots[self.active].decoder.pause();   // unconditional, as the scrub press (a live decoder would refill the slot behind the shuttle's seeks)
        let position_sec = if self.fps > 0.0 { self.current_frame().max(0) as f64 / self.fps } else { 0.0 };
        self.seek_gate = None;   // the gesture drives the clock; no in-flight landing may drag it back
        let signed = direction as f64 * FAST_SEEK_INITIAL_SPEED;
        if self.audio.has_audio() { let (p, s) = self.audio_source_at(position_sec); self.audio.begin_shuttle(&p, s, signed); }
        self.fast = Some(FastSeek { dir: direction, speed: FAST_SEEK_INITIAL_SPEED, started: now, last: now, last_tick: now, position_sec });
    }
    fn fast_seek_tick(&mut self, now: Instant) {
        let Some(f) = &mut self.fast else { return };
        let delta = (now - f.last).as_secs_f64(); let elapsed = (now - f.started).as_secs_f64();
        f.last = now; f.last_tick = now;
        f.speed = (FAST_SEEK_INITIAL_SPEED * FAST_SEEK_ACCELERATION.powf(elapsed)).min(FAST_SEEK_MAX_SPEED);   // geometric: doubles every second
        let signed = f.speed * f.dir as f64;
        f.position_sec += delta * signed;
        if self.fps <= 0.0 || self.frames <= 0 { return }
        let max_sec = (self.frames - 1) as f64 / self.fps;
        f.position_sec = f.position_sec.clamp(0.0, max_sec);   // hold at the edge until release
        let pos = f.position_sec; let tl = (pos * self.fps).round() as i64;
        // timer-leads-decoder: the clock advances every tick, the decoder chases async; playlists skip the per-tick decoder
        // seeks (a cross-clip swap is the one expensive hit — deferred to the release)
        self.timer.seek(pos);
        if !self.playlist_active { if let Some((_, src)) = self.resolve(tl) { self.slots[self.active].decoder.seek_to_frame(src as i32); } }
        if self.audio.shuttle_active() { let (p, s) = self.audio_source_at(pos); self.audio.shuttle_target(&p, s, signed); }
    }
    pub fn stop_fast_seek(&mut self) {
        let Some(f) = self.fast.take() else { return };
        if self.audio.shuttle_active() { self.audio.end_shuttle(); }   // before the final commit re-seats the normal pipeline
        if self.fps > 0.0 && self.frames > 0 { let target = ((f.position_sec * self.fps).round() as i32).clamp(0, self.frames - 1); self.seek_to_frame(target); }   // the final commit (idempotent if the last tick targeted it)
    }

    // ---- modals -----------------------------------------------------------------------------------------------------
    /// A modal pauses on the frame it freezes (the backdrop capture is the presenter's); `end_modal` resumes.
    pub fn begin_modal(&mut self) { if self.modal_active { return } self.modal_was_playing = self.is_playing(); if self.modal_was_playing { self.pause(); } self.modal_active = true; }
    pub fn end_modal(&mut self) { if !self.modal_active { return } self.modal_active = false; if self.modal_was_playing { self.modal_was_playing = false; self.play(); } }

    /// The key map's transport actions; returns false for the shell's (background, screenshots, fullscreen, annotations).
    pub fn apply(&mut self, a: Action, now: Instant) -> bool {
        match a {
            Action::ShuttleBegin(d) => self.start_fast_seek(d, now), Action::ShuttleEnd => self.stop_fast_seek(),
            Action::Step(n) => self.step_frames(n), Action::TogglePlayback => self.toggle_playback(),
            Action::SeekToStart => self.seek_to_start(), Action::SeekToEnd => self.seek_to_end(),
            Action::SetInPoint => self.set_in_point_at_current(), Action::SetOutPoint => self.set_out_point_at_current(), Action::ClearInOut => self.clear_in_out_points(),
            Action::ToggleLoop => { let on = !self.loop_enabled; self.set_loop_enabled(on) }
            Action::CycleReviewSpeed => self.cycle_review_speed(), Action::ResetReviewSpeed => self.set_review_speed(1.0),
            Action::ToggleMute => self.audio.toggle_mute(), Action::VolumeUp => self.audio.volume_step(0.05), Action::VolumeDown => self.audio.volume_step(-0.05),
            _ => return false,
        }
        true
    }

    // ---- the refresh ------------------------------------------------------------------------------------------------
    /// One refresh: the shuttle's 33 ms tick, the playlist debounce, the prewarm landing, the clock, the clip dispatch,
    /// then the frame due now (if a new one).
    pub fn tick(&mut self, now: Instant) -> Option<&FrameHandle> {
        self.audio.tick(now);
        if let Some(f) = &self.fast { if now - f.last_tick >= Duration::from_millis(FAST_SEEK_TICK_MS) { self.fast_seek_tick(now); } }
        if let Some((sec, at)) = self.pending_playlist_seek { if now - at >= Duration::from_millis(PLAYLIST_SEEK_DEBOUNCE_MS) { self.pending_playlist_seek = None; self.apply_playlist_seek(sec); } }
        self.pump_prewarm();
        self.pump_pending();
        if self.is_audio_only() { self.seek_gate = None; }   // nothing lands on an audio clip (a loop wrap or a swap may have armed the gate)
        // a seek in flight: the integrator holds; the sought frame re-seats the clock when it lands
        if let Some((target, seeks_before, seq_before, issued)) = self.seek_gate {
            let a = self.active;
            let performed = self.slots[a].decoder.seeks_performed() != seeks_before || !self.first_landed;   // the open's first frame needs no seek
            if !performed { if self.slots[a].decoder.front_is_external() { let h = self.slots[a].decoder.fetch_front()?; return self.show(h, now) } return None }   // pre-seek frames: the seek clears them
            let Some(h) = self.slots[a].decoder.fetch_front() else {
                // the landing was published and then consumed by a scrub publish (the slot replaces): the picture is the same
                // target's; seat the clock on the decoder. A prewarm's own in-point landing (below the target) never qualifies.
                let d = &self.slots[a].decoder;
                if d.published_seq() > seq_before && d.current_frame() >= target { self.seek_gate = None; self.stats.seek_land_ms.push((now - issued).as_secs_f32() * 1000.0); let cf = d.current_frame() as i64; let tl = self.tl_frame_of(&self.slots[a], cf); if self.fps > 0.0 { self.timer.seek(tl as f64 / self.fps); } }
                return None
            };
            if h.frame_no < 0 { return self.show(h, now) }   // a scrub preview: shown, the gate stays
            if h.frame_no < target { return None }           // a prewarmed slot's in-point frame (or any pre-target one): dropped, the landing is still to come
            self.seek_gate = None;   // post-seek, the oldest queued = the landing (at or past the target: keyframe-rounded landings included)
            self.stats.seek_land_ms.push((now - issued).as_secs_f32() * 1000.0);
            let tl = self.tl_frame_of(&self.slots[a], h.frame_no as i64);
            if self.fps > 0.0 { self.timer.seek(tl as f64 / self.fps); }
            if self.audio.has_audio() && self.is_playing() { let p = self.audio_position(); if let Some(t0) = self.trace_play { log::info!("trace: hold released at the seek landing, master {p:.4}, timer {:.4}, frame {}, {:.1} ms after play()", self.timer.position(), h.frame_no, t0.elapsed().as_secs_f32() * 1000.0); } self.audio.release_hold(p); self.audio_hold_pending = false; }
            return self.show(h, now);
        }
        if self.fast.is_some() || self.scrubbing.is_some() { let (h, _) = self.slots[self.active].decoder.fetch_due(i32::MAX); return self.show(h?, now) }   // the gesture drives the clock; frames land whenever
        let tl = match self.timer.clock_policy() {
            ClockPolicy::WallClock if self.follower => {
                // a dual side: the master placed the playhead; past this side's end (or in a gap) nothing shows
                if !self.has_picture_at(self.follow_frame) { return None }
                self.current_frame() as i64
            }
            ClockPolicy::WallClock => {
                self.timer.update(now);
                if self.timer.wrapped { self.on_loop_wrap(); return None }
                if self.timer.is_playing() && !self.timer.looping() && self.timer.duration() > 0.0 && self.timer.position() >= self.timer.duration() { self.timer.pause(); self.slots[self.active].decoder.pause(); self.audio.pause(); }   // EndOfStream: play stops at the end
                self.current_frame() as i64
            }
            ClockPolicy::FrameLocked => if self.timer.is_playing() { self.current_frame() as i64 + 1 } else { self.current_frame() as i64 },
        };
        // the clip dispatch (QCView's boundary cross: the mirror sees sourceTime pass sourceOut → playlistAdvanceToClip)
        let Some((clip, src)) = self.resolve(tl.min(self.frames as i64 - 1)) else { return None };   // a gap or past the end: the picture holds
        if clip != self.slots[self.active].clip { let playing = self.timer.is_playing(); if !self.swap_to(clip, playing) { return None } }
        // audio-only: no picture comes — the audio drift-corrects toward the clock (QCView's 33 ms pump: `m_audio->update(timer->position())`)
        if self.is_audio_only() { self.current = None; self.last_shown = None; if self.audio.has_audio() && self.is_playing() { let p = self.audio_position(); self.audio.update(p); } return None }
        let (h, dropped) = self.slots[self.active].decoder.fetch_due(src as i32);
        self.stats.dropped += dropped;
        let h = h?;
        if self.timer.clock_policy() == ClockPolicy::FrameLocked && self.timer.is_playing() && h.frame_no >= 0 {
            self.timer.advance_by_frame();
            if !self.timer.looping() && self.timer.current_frame() >= self.frames { self.timer.pause(); self.slots[self.active].decoder.pause(); }
        }
        if self.audio.has_audio() && self.is_playing() { let p = self.audio_position(); if self.trace_n > 0 { self.trace_n -= 1; if let Some(t0) = self.trace_play { log::info!("trace: update master {p:.4} timer {:.4} frame {} wall since play {:.1} ms", self.timer.position(), self.timer.current_frame(), t0.elapsed().as_secs_f32() * 1000.0); } } self.audio.update(p); }
        self.show(h, now)
    }
    /// The timer wrapped (the whole timeline or [in, out]): re-seat the decoder at the wrap frame (swapping clips when the
    /// wrap lands in another one) and keep going if the user wants playback.
    fn on_loop_wrap(&mut self) {
        self.stats.loops += 1;
        if self.frames <= 1 { return }   // a 1-frame source: nothing to loop
        let tl = self.current_frame() as i64;
        let Some((clip, src)) = self.resolve(tl).or_else(|| { let c = self.find_non_gap_clip(0, 1)?; let k = self.clip(c)?; Some((c, k.source_in)) }) else { return };
        if clip != self.slots[self.active].clip { if !self.swap_to(clip, self.user_wants_playback) { return } }
        let a = self.active;
        // audio-only: the audio re-seats at the wrap (QCView's pump resyncs it after the timer's native wrap)
        if self.slots[a].decoder.is_audio_only() { if self.audio.has_audio() { let p = self.audio_position(); self.audio.seek(p); } return }
        // an image sequence wraps like QCView's frame advance (`updatePlayhead(cFrame)`, unforced): the cache's loop-seam rule
        // keeps it from being a seek — the wrapped window is already cached, and a seek's amnesty would wipe the failed ticks
        if self.slots[a].decoder.is_frame_addressed() { self.slots[a].decoder.scrub_to(src as i32); self.last_shown = None; return }
        self.seek_gate = Some((src as i32, self.slots[a].decoder.seeks_performed(), self.slots[a].decoder.published_seq(), Instant::now()));
        self.slots[a].decoder.seek_to_frame(src as i32);
        if self.user_wants_playback && !self.slots[a].decoder.is_playing() { self.slots[a].decoder.play(); }
        self.last_shown = None;
    }
    /// The active clip's SOURCE seconds under the playhead (QCView's `audioPosition`: playlist = sourceIn + (t − start)).
    fn audio_position(&self) -> f64 { self.audio_source_at(self.timer.position()).1 }
    fn audio_source_at(&self, timeline_sec: f64) -> (String, f64) {
        let tl = (timeline_sec * self.fps).round() as i64;
        match self.resolve(tl) { Some((clip, src)) => { let c = self.clip(clip); (c.map(|c| c.media_path.clone()).unwrap_or_default(), c.map(|c| src as f64 / c.source_rate.as_f64()).unwrap_or(0.0)) } None => (String::new(), timeline_sec) }
    }
    fn show(&mut self, h: FrameHandle, now: Instant) -> Option<&FrameHandle> {
        if h.frame_no >= 0 {
            if self.audio_hold_pending && self.audio.has_audio() && self.is_playing() { self.audio_hold_pending = false; let p = self.audio_position(); if let Some(t0) = self.trace_play { log::info!("trace: hold released in show() at master {p:.4}, timer {:.4}, frame {}, {:.1} ms after play()", self.timer.position(), h.frame_no, t0.elapsed().as_secs_f32() * 1000.0); } self.audio.release_hold(p); }
            let k = self.tl_frame_of(&self.slots[self.active], h.frame_no as i64);
            // a gap counts as dropped only while the clock runs it: a scrub / seek / shuttle jump is not a drop
            let continuous = self.timer.is_playing() && self.scrubbing.is_none() && self.fast.is_none() && self.seek_gate.is_none();
            if let Some(last) = self.last_shown { if continuous && k > last + 1 { self.stats.dropped += (k - last - 1) as u32; } *self.stats.cadence.entry(self.refreshes_on_current).or_insert(0) += 1; }
            if self.timer.is_playing() && self.fps > 0.0 { let late = ((self.timer.position() - k as f64 / self.fps) / self.timer.playback_speed().max(1e-6) * 1000.0) as f32; self.stats.lateness_ms.push(late); if late > self.refresh_ms { self.stats.late += 1; } }
            self.last_shown = Some(k);
        }
        let _ = now;
        self.stats.decode_ms.push(h.decode_ms);
        self.stats.shown += 1; self.refreshes_on_current = 1; self.first_landed = true;
        self.current = Some(h);
        self.current.as_ref()
    }
    /// A refresh that showed nothing new (cadence accounting).
    pub fn idle_refresh(&mut self) { if self.last_shown.is_none() { self.stats.black += 1; } else { self.refreshes_on_current += 1; } }
    pub fn decoder_state(&self) -> State { self.slots[self.active].decoder.state() }
    /// The hover thumbnail for a TIMELINE frame: the clip's GOP cache first (exact, ~1 ms), else the thumbnail cache's
    /// answer (the nearest cached through QCView's fallback while the exact one loads). Returns (entry, served by the peek).
    pub fn hover_thumbnail(&mut self, cache: &mut crate::thumbnail_cache::TimelineThumbnailCache, tl_frame: i32, max_size: u32) -> (crate::thumbnail_cache::ThumbEntry, bool) {
        let Some((clip, src)) = self.resolve(tl_frame as i64) else { return (Default::default(), false) };
        let Some(c) = self.clip(clip) else { return (Default::default(), false) };
        if matches!(c.media_kind, ClipMediaKind::Audio | ClipMediaKind::Generated) { return (Default::default(), false) }   // QCView `resolveHoverKey`: audio has no thumbnail
        if c.media_kind == ClipMediaKind::ImageSequence {
            // QCView `resolveHoverKey`'s encodeImageSeq: the key is the frame's own file at frame 0 (`?layer=` for an EXR part)
            let pattern = if c.sequence_pattern.is_empty() { c.media_path.clone() } else { c.sequence_pattern.clone() };
            let mut path = crate::image_sequence_cache::format_frame(&pattern, (c.sequence_start_frame + src) as i32);
            if !c.sequence_exr_layer.is_empty() { path = format!("{path}?layer={}", c.sequence_exr_layer); }
            if !cache.contains(&path, 0) {
                // ours (the GOP peek's twin): a frame the sequence cache holds becomes the thumbnail without a second decode
                if let Some(img) = self.slots.iter().find(|s| s.clip == clip).and_then(|s| s.decoder.as_sequence()).and_then(|d| d.cache().frame(src as i32)) {
                    if let Some(px) = crate::thumbnail_cache::image_thumb(&img, max_size) { cache.offer(crate::thumbnail_cache::ThumbKey { source_path: path.clone(), source_frame: 0 }, px); return (cache.get_thumbnail(&path, 0, true), true) }
                }
            }
            return (cache.get_thumbnail(&path, 0, true), false)
        }
        let mut path = crate::thumbnail_cache::range_key(&c.media_path, self.range_override);   // the clip's Range override, its own keys
        // (a remote sequence shown as its provider's display rendering has thumbnails of that rendering, under a key of their own -
        // the hover asked for the bare path, got the scene-linear ones, and showed them tagged as what the viewer had: row 625)
        if self.slots.iter().find(|s| s.clip == clip).and_then(|s| s.decoder.as_remote()).is_some_and(|r| r.display()) { path += crate::thumbnail_cache::VIEW_DISPLAY; }
        let key = crate::thumbnail_cache::ThumbKey { source_path: path.clone(), source_frame: src as i32 };
        if !cache.contains(&path, src as i32) {
            if let Some(sd) = self.slots.iter().find(|s| s.clip == clip).and_then(|s| s.scrub.as_ref()) { if let Some(px) = sd.peek_thumbnail(src as i32, max_size, self.range_override) { cache.offer(key, px); return (cache.get_thumbnail(&path, src as i32, true), true) } }
        }
        (cache.get_thumbnail(&path, src as i32, true), false)
    }
}

/// A playlist from `path@in-out,…` specs (the harness's `--cut`): trims in SOURCE frames, the master rate = the first clip's.
pub fn playlist_from_specs(specs: &[(String, Option<(i64, i64)>)]) -> Result<Timeline, Error> {
    let mut items = vec![]; let mut trims = vec![]; let mut master: Option<Rate> = None;
    for (path, trim) in specs {
        let m = qcv_meta::extract(path);
        if !m.loaded { return Err(Error::Open(format!("probe {path}"))) }
        let rate = Rate::from_f64(m.frame_rate); if master.is_none() { master = Some(rate); }
        items.push(MediaInfo { id: path.clone(), name: std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), path: path.clone(), kind: ClipMediaKind::Video, rate, duration: m.total_frames as i64, width: m.width as u32, height: m.height as u32, has_audio: m.audio_channels > 0, sequence_pattern: String::new(), sequence_start_frame: 1, sequence_end_frame: 1, sequence_exr_layer: String::new(), sequence_missing: vec![] });
        trims.push(InOutRange { in_point: trim.map(|t| t.0), out_point: trim.map(|t| t.1) });
    }
    let mut e = Editor::default();
    e.load_playlist("cut", &items, &trims, master.unwrap_or(Rate::new(24, 1)), 0, (0, 0), "");
    Ok(e.timeline)
}

#[cfg(test)]
mod scrub_tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    /// Records the shuttle calls (has audio, so the skim runs).
    struct Rec(Arc<Mutex<Vec<(String, f64)>>>, bool);
    impl AudioHooks for Rec {
        fn has_audio(&self) -> bool { true }
        fn begin_shuttle(&mut self, _p: &str, _s: f64, v: f64) { self.0.lock().unwrap().push(("begin".into(), v)); self.1 = true; }
        fn shuttle_target(&mut self, _p: &str, _s: f64, v: f64) { self.0.lock().unwrap().push(("target".into(), v)); }
        fn end_shuttle(&mut self) { self.0.lock().unwrap().push(("end".into(), 0.0)); self.1 = false; }
        fn shuttle_active(&self) -> bool { self.1 }
        fn open(&mut self, _p: &str) -> bool { true }
    }
    /// An MXF's start timecode lives on the container (its timecode component), not the stream: the session reads it there
    /// (QCView `readEmbeddedTimecode`), drop-frame `;` and all.
    #[test]
    fn an_mxf_timecode_reaches_the_session() {
        let p = std::env::temp_dir().join(format!("qcv-df-{}.mxf", std::process::id()));
        let ok = std::process::Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=1920x1080:rate=30000/1001", "-t", "1", "-c:v", "dnxhd", "-b:v", "145M", "-pix_fmt", "yuv422p", "-timecode", "01:00:00;00"]).arg(&p).status().map(|s| s.success()).unwrap_or(false);
        if !ok { eprintln!("ffmpeg missing: skipped"); return }
        let t = Transport::open(&Source::File(p.to_string_lossy().into_owned()), TransportOptions { scrub: None, ..Default::default() }).unwrap();
        assert_eq!(t.info().source_timecode.as_deref(), Some("01:00:00;00"));
        assert!(t.info().drop_frame);
        let _ = std::fs::remove_file(p);
    }
    /// QCView's single-media scrub: the skim audio begins silent, follows the drag's velocity, ends on release; the clock
    /// stays put until the release seeks it once (the playhead reads the scrub target meanwhile).
    #[test]
    fn a_drag_skims_audio_and_seeks_the_clock_once() {
        let p = std::env::temp_dir().join(format!("qcv-scrub-{}.mov", std::process::id()));
        let ok = std::process::Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=24", "-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", "4", "-c:v", "mjpeg", "-c:a", "pcm_s16le"]).arg(&p).status().map(|s| s.success()).unwrap_or(false);
        if !ok { eprintln!("ffmpeg missing: skipped"); return }
        let mut t = Transport::open(&Source::File(p.to_string_lossy().into_owned()), TransportOptions::default()).unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        t.set_audio(Box::new(Rec(log.clone(), false)));
        let clock0 = t.timer.position();
        t.begin_scrub();
        for f in [10, 14, 18, 22, 26] { t.scrub_to_frame(f); std::thread::sleep(std::time::Duration::from_millis(16)); }
        assert_eq!(t.current_frame(), 26, "the playhead reads the scrub target");
        assert_eq!(t.timer.position(), clock0, "the clock does not move during a single video's drag");
        t.end_scrub();
        assert!((t.timer.position() - 26.0 / 24.0).abs() < 1e-6, "the release seeks the clock once, to the target");
        let l = log.lock().unwrap();
        assert_eq!(l.first(), Some(&("begin".to_string(), 0.0)), "the shuttle starts at speed 0 (silent until the drag moves)");
        assert!(l.iter().filter(|(k, _)| k == "target").all(|(_, v)| *v >= 0.0) && l.iter().any(|(k, v)| k == "target" && *v > 1.0), "a forward drag (~10 fps of frames per 16 ms) skims forward faster than 1x: {l:?}");
        assert_eq!(l.last().map(|(k, _)| k.as_str()), Some("end"));
        let _ = std::fs::remove_file(p);
    }
    /// Records the normal pipeline's calls (an audio-only file: seek / play / pause / update).
    struct Pipe(Arc<Mutex<Vec<(String, f64)>>>, bool);
    impl AudioHooks for Pipe {
        fn has_audio(&self) -> bool { true }
        fn open(&mut self, _p: &str) -> bool { true }
        fn play(&mut self) { self.0.lock().unwrap().push(("play".into(), 0.0)); }
        fn pause(&mut self) { self.0.lock().unwrap().push(("pause".into(), 0.0)); }
        fn seek(&mut self, s: f64) { self.0.lock().unwrap().push(("seek".into(), s)); }
        fn set_hold(&mut self, _on: bool) { self.0.lock().unwrap().push(("hold".into(), 0.0)); }
        fn update(&mut self, s: f64) { self.0.lock().unwrap().push(("update".into(), s)); }
        fn begin_shuttle(&mut self, _p: &str, _s: f64, v: f64) { self.0.lock().unwrap().push(("begin".into(), v)); self.1 = true; }
        fn end_shuttle(&mut self) { self.0.lock().unwrap().push(("end".into(), 0.0)); self.1 = false; }
        fn shuttle_active(&self) -> bool { self.1 }
    }
    /// Canon row 277 (QCView's audio mode): an audio file opens as a 24-fps timeline with no picture; the wall clock runs
    /// the playhead and the audio follows it; a seek moves both at once; a drag moves the clock per move; play stops at the end.
    #[test]
    fn an_audio_file_plays_on_the_wall_clock_with_no_picture() {
        let p = std::env::temp_dir().join(format!("qcv-audio-{}.wav", std::process::id()));
        let ok = std::process::Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", "2", "-c:a", "pcm_s16le"]).arg(&p).status().map(|s| s.success()).unwrap_or(false);
        if !ok { eprintln!("ffmpeg missing: skipped"); return }
        let path = p.to_string_lossy().into_owned();
        assert!(matches!(Transport::open(&Source::File(path.clone()), TransportOptions::default()), Err(Error::NoVideo)), "the video open still refuses it");
        let mut t = Transport::open_audio(&path, TransportOptions { loop_enabled: false, ..Default::default() }).unwrap();
        assert!(t.is_audio_only() && t.rate() == Rate::new(24, 1) && t.frame_count() == 48, "2 s at the synthetic 24 fps: {} frames at {:?}", t.frame_count(), t.rate());
        assert_eq!((t.info().width, t.info().height), (0, 0));
        let log = Arc::new(Mutex::new(vec![]));
        t.set_audio(Box::new(Pipe(log.clone(), false)));
        let calls = |l: &Arc<Mutex<Vec<(String, f64)>>>| std::mem::take(&mut *l.lock().unwrap());
        // play: the audio starts with the clock — no hold (there is no first picture to release it)
        let t0 = Instant::now();
        t.play();
        let c = calls(&log);
        assert!(c.iter().any(|(k, _)| k == "play") && !c.iter().any(|(k, _)| k == "hold"), "{c:?}");
        assert!(t.tick(t0).is_none() && t.tick(t0 + Duration::from_millis(500)).is_none(), "no picture, ever");
        assert!((t.timer.position() - 0.5).abs() < 0.05, "the wall clock ran the playhead: {}", t.timer.position());
        assert!(calls(&log).iter().any(|(k, v)| k == "update" && (*v - 0.5).abs() < 0.05), "the audio is fed the clock's position");
        // a seek while playing moves the clock and the audio together, at once
        t.seek_to_frame(36);
        assert!(!t.seek_in_flight() && t.current_frame() == 36, "nothing to wait for: frame {}", t.current_frame());
        assert!(calls(&log).iter().any(|(k, v)| k == "seek" && (*v - 1.5).abs() < 1e-6));
        // loop off: play stops at the end
        t.tick(t0 + Duration::from_millis(600)); t.tick(t0 + Duration::from_millis(1700));
        assert!(!t.is_playing() && t.at_end(), "stopped at the end: playing {} at {}", t.is_playing(), t.timer.position());
        assert!(calls(&log).iter().any(|(k, _)| k == "pause"));
        // a drag: the clock follows every move and the skim audio runs; the release seeks the audio to the target
        t.begin_scrub();
        for f in [4, 8, 12] { t.scrub_to_frame(f); std::thread::sleep(Duration::from_millis(16)); }
        assert!((t.timer.position() - 12.0 / 24.0).abs() < 1e-6, "the clock moves with the drag: {}", t.timer.position());
        t.end_scrub();
        let c = calls(&log);
        assert!(c.iter().any(|(k, _)| k == "begin") && c.iter().any(|(k, _)| k == "end") && c.last() == Some(&("seek".to_string(), 0.5)), "{c:?}");
        let _ = std::fs::remove_file(p);
    }
    /// Black is a clip (canon row 673): two frames before a video and one after it, looped. Every frame of the timeline is
    /// shown as what it is, black stays black under a seek and a drag, the video is not opened a second time, and the sound
    /// is silent in black and the video's own in the video.
    #[test]
    fn black_before_and_after_a_video_plays_as_clips() {
        struct Ears(Arc<Mutex<Vec<String>>>, bool);
        impl AudioHooks for Ears { fn has_audio(&self) -> bool { self.1 } fn open(&mut self, p: &str) -> bool { self.0.lock().unwrap().push(p.into()); self.1 = true; true } fn close(&mut self) { self.0.lock().unwrap().push("closed".into()); self.1 = false; } }
        let v = std::env::temp_dir().join(format!("qcv-black-{}.mov", std::process::id()));
        // white frames: nothing of them may be seen as black, nor black as them
        let ok = std::process::Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i", "color=white:s=160x90:r=24", "-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", "0.5", "-c:v", "mjpeg", "-c:a", "pcm_s16le"]).arg(&v).status().map(|s| s.success()).unwrap_or(false);
        if !ok { eprintln!("ffmpeg missing: skipped"); return }
        let path = v.to_string_lossy().into_owned(); let r = Rate::new(24, 1); let mut tl = playlist_from_specs(&[(path.clone(), None)]).unwrap();
        tl.tracks[0].clips.insert(0, Clip::black(2, r, 160, 90)); tl.tracks[0].clips.push(Clip::black(1, r, 160, 90)); let id = tl.tracks[0].id.clone(); tl.recompute_contiguous_start_times(&id); assert_eq!(tl.duration, 15);
        let is_black = |h: &FrameHandle| match &h.frame.pixels { min_present::Pixels::Planar { planes, .. } => planes[0].bytes()[0] < 30, _ => false };
        let mut t = Transport::open_playlist(tl, TransportOptions { scrub: None, loop_enabled: true, ..Default::default() }).unwrap();
        let heard = Arc::new(Mutex::new(vec![])); t.set_audio(Box::new(Ears(heard.clone(), false))); assert!(heard.lock().unwrap().is_empty(), "black opens no sound");
        let run = |t: &mut Transport, mut done: Box<dyn FnMut(&Transport, i32, bool) -> bool>| { let t0 = Instant::now(); while t0.elapsed() < Duration::from_secs(8) { let got = t.tick(Instant::now()).map(|h| (h.frame_no, is_black(h))); if let Some((n, b)) = got { let n = t.tl_frame_of(&t.slots[t.active], n as i64) as i32; if done(t, n, b) { return true } } else { std::thread::sleep(Duration::from_millis(1)); } } false };
        assert!(run(&mut t, Box::new(|_, n, b| { assert!(n == 0 && b); true })), "the first picture is black");
        // seeks, each landing on its own picture
        for f in [1, 2, 13, 14, 0, 14, 7] { t.seek_to_frame(f); assert!(run(&mut t, Box::new(move |t, n, b| { if t.seek_in_flight() || n != f { return false } assert_eq!(b, !(2..14).contains(&f), "frame {f}"); true })), "a seek to {f} lands"); }
        // a drag over all of it
        t.begin_scrub(); for f in [0, 5, 14, 1] { t.scrub_to_frame(f); assert!(run(&mut t, Box::new(move |_, n, b| n == f && b == !(2..14).contains(&f))), "a drag to {f}"); } t.end_scrub();
        t.seek_to_frame(0); assert!(run(&mut t, Box::new(|t, n, _| n == 0 && !t.seek_in_flight())));
        let opened = t.stats.swaps_opened; let seen = Arc::new(Mutex::new(std::collections::BTreeSet::new())); let s2 = seen.clone(); heard.lock().unwrap().clear();
        t.play(); assert!(run(&mut t, Box::new(move |t, n, b| { assert_eq!(b, !(2..14).contains(&n), "frame {n}"); s2.lock().unwrap().insert(n); t.stats.loops >= 3 })), "three passes: {} loops", t.stats.loops);
        assert_eq!(seen.lock().unwrap().iter().copied().collect::<Vec<_>>(), (0..15).collect::<Vec<_>>(), "every frame was shown");
        assert_eq!(t.stats.swaps_opened, opened, "the video stays open through the black"); assert_eq!(t.slots.iter().filter(|s| !s.decoder.is_made()).count(), 1);
        let h = heard.lock().unwrap(); assert!(h.len() >= 4 && h.iter().all(|p| *p == path || p == "closed") && h.windows(2).all(|w| w[0] != w[1] || w[0] == "closed"), "{h:?}");
        let _ = std::fs::remove_file(v);
    }
    /// The audio follows the ACTIVE clip (QCView reopens it at every `playlistAdvanceToClip`); the port had opened the first
    /// clip's file once and played it under every clip. An audio file is a clip like any other (canon row 278).
    #[test]
    fn a_playlists_audio_follows_the_active_clip() {
        // the hook notes each file it opens, and under which routing (`routed`)
        struct Opens(Arc<Mutex<Vec<String>>>, crate::audio::RoutingMode, Arc<Mutex<Vec<crate::audio::RoutingMode>>>);
        impl AudioHooks for Opens { fn has_audio(&self) -> bool { true } fn open(&mut self, p: &str) -> bool { self.0.lock().unwrap().push(p.to_string()); self.2.lock().unwrap().push(self.1); true }
            fn set_routing_mode(&mut self, m: crate::audio::RoutingMode) { self.1 = m; } fn routing_mode(&self) -> crate::audio::RoutingMode { self.1 } }
        let dir = std::env::temp_dir();
        let (v, a) = (dir.join(format!("qcv-plv-{}.mov", std::process::id())), dir.join(format!("qcv-pla-{}.wav", std::process::id())));
        let ff = |args: &[&str], out: &std::path::Path| std::process::Command::new("ffmpeg").args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]).args(args).arg(out).status().map(|s| s.success()).unwrap_or(false);
        if !ff(&["-f", "lavfi", "-i", "testsrc2=size=160x90:rate=24", "-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", "1", "-c:v", "mjpeg", "-c:a", "pcm_s16le"], &v) || !ff(&["-f", "lavfi", "-i", "sine=sample_rate=48000", "-t", "2", "-c:a", "pcm_s16le"], &a) { eprintln!("ffmpeg missing: skipped"); return }
        let (vp, ap) = (v.to_string_lossy().into_owned(), a.to_string_lossy().into_owned());
        // video (24 frames) then the audio file (2 s = 48 frames at 24 fps): the editor takes an audio clip
        let mut ed = Editor::default();
        let info = |path: &str, kind, frames| MediaInfo { id: String::new(), name: path.to_string(), path: path.to_string(), kind, rate: Rate::new(24, 1), duration: frames, width: 0, height: 0, has_audio: true, sequence_pattern: String::new(), sequence_start_frame: 1, sequence_end_frame: 1, sequence_exr_layer: String::new(), sequence_missing: vec![] };
        ed.load_playlist("t", &[info(&vp, ClipMediaKind::Video, 24), info(&ap, ClipMediaKind::Audio, 48)], &[], Rate::new(24, 1), 0, (0, 0), "");
        assert_eq!(ed.timeline.duration, 72, "the audio clip is in the timeline");
        let mut t = Transport::open_playlist(ed.timeline.clone(), TransportOptions { scrub: None, ..Default::default() }).unwrap();
        let log = Arc::new(Mutex::new(vec![]));
        let routed = Arc::new(Mutex::new(vec![]));
        // each clip keeps its own file's routing: the audio file is set to 7/8, the video's is left alone
        t.set_clip_routing([(ap.clone(), crate::audio::RoutingMode::Stereo7_8)].into_iter().collect());
        t.set_audio(Box::new(Opens(log.clone(), crate::audio::RoutingMode::Auto, routed.clone())));
        assert_eq!(*log.lock().unwrap(), vec![vp.clone()], "the first clip's file at the open");
        t.seek_to_frame(40);   // into the audio clip
        let t0 = Instant::now();
        while t.active_clip_index() != 1 && t0.elapsed() < Duration::from_secs(5) { t.tick(Instant::now()); std::thread::sleep(Duration::from_millis(5)); }
        assert_eq!(t.active_clip_index(), 1);
        assert!(t.is_audio_only() && t.tick(Instant::now()).is_none() && t.current().is_none(), "an audio clip shows nothing");
        assert_eq!(log.lock().unwrap().last(), Some(&ap), "the audio player opened the audio clip's file");
        assert_eq!(*routed.lock().unwrap(), vec![crate::audio::RoutingMode::Auto, crate::audio::RoutingMode::Stereo7_8], "each clip was opened under its own routing");
        assert!(!t.seek_in_flight() || { t.tick(Instant::now()); !t.seek_in_flight() }, "no landing is awaited on an audio clip");
        let _ = std::fs::remove_file(v); let _ = std::fs::remove_file(a);
    }
}
