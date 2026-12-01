//! A remote sequence (canon row 624): a clip QCView cannot decode itself, pulled frame by frame from a PROVIDER -
//! another program, found through its description file (`min_framelink::described`) - into shared memory this
//! process owns. Behind the same calls the transport makes of a [`crate::sequence_decoder::SequenceDecoder`]:
//! frames by number, a window around a playhead that follows the wall clock, the last good picture held on a miss.
//!
//! The shared slots ARE the cache. A few frames are in flight at a time and the next most wanted is chosen each time
//! one comes back, so a jump waits for at most those few and nothing has to be cancelled. One provider process
//! serves every clip of its kind; a provider that ends takes its clips to `Errored`, and the next open starts it anew.
use crate::{ffmpeg::SessionInfo, frame_handle::FrameHandle, frame_index::FrameIndex, video_decoder::State, Error};
use min_framelink::described::Described;
use min_framelink::host::Provider;
use min_framelink::msg::*;
use min_present::engine::Uploader;
use min_present::{Chroma, ColorMeta, Frame, GpuPlanes, Matrix, Pixels, Plane, PlanarLayout, Primaries, Range, Transfer};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, Ordering::*};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use min_framelink::shm::Block;

/// Frames asked of the provider and not yet answered.
const IN_FLIGHT: usize = 4;
/// The window's bound in bytes, whatever the read-ahead setting says.
const BUDGET: u64 = 4 << 30;
/// A provider that does not answer an open within this is taken for hung.
const PATIENCE: Duration = Duration::from_secs(20);

/// The providers described on this machine, read once.
pub fn providers() -> &'static [Described] {
    static ALL: OnceLock<Vec<Described>> = OnceLock::new();
    ALL.get_or_init(min_framelink::described::installed)
}
/// The extensions some provider opens (lower case, no dot). Empty where none is installed: nothing changes then.
pub fn extensions() -> Vec<String> { let mut all: Vec<String> = providers().iter().flat_map(|p| p.extensions.iter().cloned()).collect(); all.sort(); all.dedup(); all }
pub fn provider_for(path: &str) -> Option<&'static Described> {
    let ext = Path::new(path).extension()?.to_string_lossy().to_ascii_lowercase();
    providers().iter().find(|p| p.extensions.iter().any(|e| *e == ext))
}
/// Whether a provider opens this path.
pub fn reads(path: &str) -> bool { provider_for(path).is_some() }

/// A clip's facts as its provider stated them, with the provider's name: remembered from the clip's last open, else
/// asked now - the clip is opened and closed again, no frame is made. None where no provider reads the path or answers.
pub fn facts(path: &str) -> Option<(String, ClipFacts)> {
    if let Some(k) = KNOWN.lock().unwrap().iter().find(|k| k.0 == path) { return Some((k.1.clone(), k.2.clone())) }
    let described = provider_for(path)?;
    let hub = Hub::of(described).ok()?;
    let Some(ToHost::Clip(c)) = ask_open(&hub, path, false) else { return None };
    let clip = c.clip;
    hub.ask(|id| ToProvider::Close { id, clip }, Box::new(|_| {}));
    remember(path, &described.name, &c);
    Some((described.name.clone(), c))
}
/// A clip opened: scene-linear in Rec.2020, or - `display` - as its provider's own rendering for a standard screen.
fn ask_open(hub: &Hub, path: &str, display: bool) -> Option<ToHost> {
    hub.call(|id| ToProvider::Open { id, path: path.to_string(), gamut: (!display).then(|| "rec2020".into()), encoding: display.then(|| "display".into()) }, PATIENCE)
}
/// Whether the next clip is opened as its provider's display rendering, where the provider offers one (the viewer's
/// word before an open, so that a clip's first frame is not made twice; `set_display` afterwards).
pub fn open_as_display(display: bool) { NEXT_DISPLAY.store(display, Release) }
static NEXT_DISPLAY: AtomicBool = AtomicBool::new(false);
static KNOWN: Mutex<Vec<(String, String, ClipFacts)>> = Mutex::new(Vec::new());
fn remember(path: &str, provider: &str, c: &ClipFacts) { let mut k = KNOWN.lock().unwrap(); k.retain(|e| e.0 != path); k.push((path.to_string(), provider.to_string(), c.clone())); }

/// A block of `slots` frames of `size` made and handed to the provider: the block, its number, its slot count.
fn attach(hub: &Hub, size: &Size, slots: u32, who: &str) -> Result<(Arc<Block>, u32), Error> {
    let number = hub.blocks.fetch_add(1, AcqRel) + 1;
    let name = format!("/qcv-{}-{number}", std::process::id());
    let bytes = (size.bytes.div_ceil(hub.page.max(1)) * hub.page.max(1)) as usize;
    let block = Arc::new(Block::create(&name, slots, bytes).map_err(|e| Error::Open(format!("{slots} frames of shared memory: {e}")))?);
    let attached = hub.call(|id| ToProvider::Attach { id, block: number, name: name.clone(), slots, slot_bytes: bytes as u64, purpose: Purpose::Frames, gpu: None }, PATIENCE);
    block.unlink();
    if !matches!(attached, Some(ToHost::Attached { .. })) { return Err(Error::Open(match attached { Some(ToHost::Error { message, .. }) => message, _ => format!("{who} did not take the shared memory") })) }
    Ok((block, number))
}
/// Whether a clip's frames are asked into a block on the GPU where its provider writes one and the presenter's card
/// can be had (canon row 633): QCView's setting, on by default since the owner's walk of 2026-11-28. Wherever such a
/// block is refused or cannot be made, the clip runs through a memory block as before. `QCV_GPU_BLOCKS=0` forbids them
/// whatever was said; a program that never says (a harness, a test) gets them with `QCV_GPU_BLOCKS=1`.
pub fn gpu_blocks(on: bool) { GPU_BLOCKS.store(if on { 1 } else { 0 }, Release) }
fn gpu_blocks_wanted() -> bool { let env = std::env::var("QCV_GPU_BLOCKS").ok(); match GPU_BLOCKS.load(Acquire) { _ if env.as_deref() == Some("0") => false, 2 => env.as_deref() == Some("1"), n => n == 1 } }
static GPU_BLOCKS: AtomicU32 = AtomicU32::new(2);
/// At most this part of the card's memory budget for one clip's window.
#[cfg_attr(not(windows), allow(dead_code))]
const CARD_SHARE: u64 = 4;

#[cfg(windows)]
type Card = min_present::card_block::CardBlock;
/// (Where there are no such blocks the type stands in and is never made.)
#[cfg(not(windows))]
pub struct Card;
#[cfg(not(windows))]
impl Card { fn show(&self, _: u32, _: u32, _: u32, _: bool, _: impl FnOnce() + Send + 'static) -> Arc<min_present::GpuPlanes> { unreachable!("no blocks on the GPU on this system") } }

/// A block on the presenter's card for frames of `size`, made here and handed to the provider: the block, its number,
/// its slots. None - with the reason in the log - wherever it cannot be had.
#[cfg(windows)]
fn card_block(hub: &Hub, up: &Uploader, size: &Size, ahead: i32, behind: i32) -> Option<(Arc<Card>, u32, u32)> {
    let slot_bytes = gpu_row_bytes(size.width) * size.height as u64;
    let Some((budget, used)) = Card::budget(up) else { log::info!("remote sequence: no block on the GPU: the presenter's card says nothing of its memory"); return None };
    let room = (budget / CARD_SHARE).min(budget.saturating_sub(used));
    let slots = ((ahead + behind + 1).max(8) as u64).min(room / slot_bytes.max(1)) as u32;
    if slots < 4 { log::info!("remote sequence: no block on the GPU: {} MB a frame, {} MB of the card to be had", slot_bytes >> 20, room >> 20); return None }
    let number = hub.blocks.fetch_add(1, AcqRel) + 1;
    let name = format!("/qcv-{}-{number}", std::process::id());
    let card = match Card::create(up, &name, slots, slot_bytes) { Ok(c) => c, Err(e) => { log::info!("remote sequence: no block on the GPU: {e}"); return None } };
    let place = GpuPlace { api: "d3d12".into(), adapter: card.adapter.clone() };
    match hub.call(|id| ToProvider::Attach { id, block: number, name: name.clone(), slots, slot_bytes, purpose: Purpose::GpuFrames, gpu: Some(place) }, PATIENCE) {
        Some(ToHost::Attached { .. }) => { log::info!("remote sequence: {slots} frames of {} MB on the GPU ({} x {})", slot_bytes >> 20, size.width, size.height); Some((Arc::new(card), number, slots)) }
        Some(ToHost::Error { message, .. }) => { log::info!("remote sequence: the provider did not take a block on the GPU ({message}): memory"); None }
        _ => { log::info!("remote sequence: no answer to a block on the GPU: memory"); None }
    }
}
#[cfg(not(windows))]
fn card_block(_: &Hub, _: &Uploader, _: &Size, _: i32, _: i32) -> Option<(Arc<Card>, u32, u32)> { None }

/// The slots a clip's frames go to: on the presenter's card where the provider writes such blocks, the presenter's
/// device is known and the trial is on - else in memory. (Block in memory, block on the card, its number, its slots.)
fn place(hub: &Hub, size: &Size, ahead: i32, behind: i32, who: &str, up: Option<&Uploader>) -> Result<(Option<Arc<Block>>, Option<Arc<Card>>, u32, u32), Error> {
    if let Some(up) = up.filter(|_| gpu_blocks_wanted() && hub.gpu.iter().any(|g| g == "d3d12")) && let Some((card, number, slots)) = card_block(hub, up, size, ahead, behind) { return Ok((None, Some(card), number, slots)) }
    let slots = slots_for(size, ahead, behind);
    let (block, number) = attach(hub, size, slots, who)?;
    Ok((Some(block), None, number, slots))
}

/// The window's slots at a size: the read-ahead setting's, bounded by [`BUDGET`].
fn slots_for(size: &Size, ahead: i32, behind: i32) -> u32 { ((ahead + behind + 1).max(8) as u64).min(BUDGET / size.bytes.max(1)).max(8) as u32 }
/// The smallest size that covers a picture `width` pixels wide on screen (0: not known yet - a full-HD picture).
fn size_for(sizes: &[Size], width: u32) -> Size {
    let width = if width == 0 { 1920 } else { width };
    sizes.iter().filter(|s| s.width >= width).min_by_key(|s| s.width).or_else(|| sizes.iter().max_by_key(|s| s.width)).cloned().unwrap()
}

type Reply = Box<dyn FnOnce(ToHost) + Send>;
/// One running provider: requests go out with a number, and each answer finds its asker by it.
struct Hub { provider: Provider, waiting: Mutex<HashMap<u64, Reply>>, alive: AtomicBool, page: u64, blocks: AtomicU32,
    /// the kinds of block on the GPU the provider said it writes
    gpu: Vec<String>,
    /// the provider changes a setting when asked
    sets: bool,
    /// who is told when the user changes a clip's settings in the provider, by the clip's number
    changed: Mutex<HashMap<u32, Box<dyn Fn() + Send>>> }

fn id_of(m: &ToHost) -> Option<u64> {
    match m { ToHost::Clip(c) => Some(c.id), ToHost::Attached { id, .. } | ToHost::Detached { id, .. } | ToHost::FrameDone { id, .. } | ToHost::SoundDone { id, .. } | ToHost::Closed { id, .. } | ToHost::Controls { id, .. } | ToHost::SettingsShown { id, .. } => Some(*id),
        ToHost::Error { id, .. } => *id, ToHost::Hello { .. } | ToHost::SettingsChanged { .. } => None }
}

impl Hub {
    fn of(d: &Described) -> Result<Arc<Hub>, Error> {
        static HUBS: Mutex<Vec<(PathBuf, Arc<Hub>)>> = Mutex::new(Vec::new());
        let mut hubs = HUBS.lock().unwrap();
        hubs.retain(|(_, h)| h.alive.load(Acquire));
        if let Some((_, h)) = hubs.iter().find(|(exe, _)| *exe == d.executable) { return Ok(h.clone()) }
        let (provider, answers) = Provider::start(&d.executable, &d.args, "QCView").map_err(|e| Error::Open(format!("{}: {e}", d.name)))?;
        let (page, gpu, sets) = match answers.recv_timeout(PATIENCE) { Ok((_, Some(ToHost::Hello { version: VERSION, page, gpu, sets, .. }))) => (page, gpu, sets), Ok((_, Some(ToHost::Error { message, .. }))) => return Err(Error::Open(format!("{}: {message}", d.name))), _ => return Err(Error::Open(format!("{} did not answer", d.name))) };
        let hub = Arc::new(Hub { provider, waiting: Mutex::new(HashMap::new()), alive: AtomicBool::new(true), page, gpu, sets, blocks: AtomicU32::new(0), changed: Mutex::new(HashMap::new()) });
        let h = hub.clone();
        std::thread::Builder::new().name("qcv-remote-in".into()).spawn(move || {
            for (_, m) in answers {
                let Some(m) = m else { break };
                if let ToHost::SettingsChanged { clip } = &m { if let Some(tell) = h.changed.lock().unwrap().get(clip) { tell() } continue }
                // (the list is let go before the answer is handed on: who takes an answer may ask the next thing)
                let reply = id_of(&m).and_then(|id| h.waiting.lock().unwrap().remove(&id));
                if let Some(reply) = reply { reply(m) }
            }
            // the provider is gone: nobody waits for an answer any more
            h.alive.store(false, Release);
            h.waiting.lock().unwrap().clear();
            h.changed.lock().unwrap().clear();
        }).map_err(|e| Error::Open(e.to_string()))?;
        hubs.push((d.executable.clone(), hub.clone()));
        Ok(hub)
    }
    /// Send what `make` builds for a fresh number; `reply` is called with its answer, on the hub's thread.
    fn ask(&self, make: impl FnOnce(u64) -> ToProvider, reply: Reply) -> bool {
        let id = self.provider.id();
        self.waiting.lock().unwrap().insert(id, reply);
        if self.alive.load(Acquire) && self.provider.send(&make(id)).is_ok() { return true }
        self.waiting.lock().unwrap().remove(&id);
        false
    }
    /// Ask and wait for the answer; None when the provider is gone or silent.
    fn call(&self, make: impl FnOnce(u64) -> ToProvider, patience: Duration) -> Option<ToHost> {
        let (tx, rx) = channel();
        if !self.ask(make, Box::new(move |m| { let _ = tx.send(m); })) { return None }
        let until = Instant::now() + patience;
        loop { match rx.recv_timeout(Duration::from_millis(100)) { Ok(m) => return Some(m), Err(RecvTimeoutError::Timeout) if self.alive.load(Acquire) && Instant::now() < until => continue, Err(_) => return None } }
    }
}

/// A slot's bytes read in place by the presenter. While one of these lives its slot is not given to another frame.
struct SlotBytes { block: Arc<Block>, slot: u32, len: usize, _pin: Arc<()> }
unsafe impl Send for SlotBytes {}
unsafe impl Sync for SlotBytes {}
impl AsRef<[u8]> for SlotBytes { fn as_ref(&self) -> &[u8] { unsafe { std::slice::from_raw_parts(self.block.slot(self.slot), self.len) } } }

/// (an answer: the message, its frame, its slot, and the block generation it was asked in)
enum Ev { Answer(ToHost, i32, u32, u32), Wake }
#[derive(Default)]
struct Window {
    playhead: i32,
    /// frame -> (slot, width, height)
    made: HashMap<i32, (u32, u32, u32)>,
    failed: Vec<i32>,
    block: Option<Arc<Block>>,
    /// ... or the slots are on the presenter's card (then `block` is None)
    card: Option<Arc<Card>>,
    pins: Vec<Arc<()>>,
    /// the frames in `made` are the provider's display rendering
    display: bool,
}
struct Shared { window: Mutex<Window>, wake: Mutex<Sender<Ev>>, stop: AtomicBool, dead: AtomicBool, why: Mutex<String>,
    /// the picture's width on screen in pixels, as the viewer said last (0: not said)
    view: AtomicU32,
    /// the scale the user chose for this clip (0: none - the size follows the picture on screen)
    pick: AtomicU32,
    /// the frames were thrown away (another size): the one on screen is to be handed out again
    redo: AtomicBool,
    /// the size frames are asked at now, as (width, height)
    size: Mutex<(u32, u32)>,
    /// the display rendering is wanted / is what the frames are now
    want_display: AtomicBool, display: AtomicBool,
    /// the clip's number at its provider now; its settings were changed there (the frames are to be made anew); how often
    clip: AtomicU32, stale: AtomicBool, settings: AtomicU32,
    /// the clip's settings as its provider listed them last, the count of `settings` they were asked at, and how
    /// often a list has come
    controls: Mutex<(Vec<ControlFacts>, Option<u32>)>, controls_came: AtomicU32,
    /// a change is with the provider (one at a time), and the latest asked meanwhile for each setting (a slider being
    /// drawn asks many: only the last of them is worth sending)
    setting: Mutex<(bool, Vec<(Option<String>, Option<f64>)>)> }

pub struct RemoteDecoder {
    pub info: SessionInfo, index: Arc<FrameIndex>, fps: f64, frames: i32,
    shared: Arc<Shared>, worker: Option<std::thread::JoinHandle<()>>,
    playing: AtomicBool, seeks: AtomicU32, published: AtomicU64, current: AtomicI32,
    /// a user seek's target, still to land
    want: Mutex<Option<i32>>,
    /// the frame `fetch_due` handed out last (each frame comes back once)
    last: AtomicI32,
    shown: Mutex<Option<FrameParts>>,
    /// The provider's name, and the clip's facts as it stated them (the Inspector's).
    pub provider: String, pub facts: ClipFacts, hub: Arc<Hub>,
}
#[derive(Clone)]
struct FrameParts { f: i32, px: Px, w: u32, h: u32, display: bool }
/// A frame's samples: a slot of a memory block read in place, or a texture the slot on the card was copied to.
#[derive(Clone)]
enum Px { Memory(Arc<SlotBytes>), Gpu(Arc<GpuPlanes>) }

/// Scene-linear Rec.2020, or the display rendering: Rec.709 values shown as they are (tagged sRGB, which the presenter
/// shows as stored).
/// The pixel aspect a provider states for the clip (an anamorphic squeeze); square when it says none, or nonsense.
fn sar(facts: &ClipFacts) -> (u32, u32) { match facts.pixel_aspect { Some((n, d)) if n > 0 && d > 0 && n <= 8 * d && d <= 8 * n => (n, d), _ => (1, 1) } }
fn meta(display: bool, sar: (u32, u32)) -> ColorMeta {
    ColorMeta { matrix: Matrix::Identity, range: Range::Full, transfer: if display { Transfer::Srgb } else { Transfer::Linear }, primaries: if display { Primaries::Bt709 } else { Primaries::Bt2020 }, bit_depth: 16, chroma: Chroma::Rgb, range_forced: false, rotation: 0, sar: (sar.0 as _, sar.1 as _), mastering: None, raw: None }
}

impl RemoteDecoder {
    /// `ahead` / `behind`: the read-ahead setting's window, in frames (bounded here by [`BUDGET`]).
    /// `up`: the presenter's device, where frames may go to a block on its card (None: memory).
    pub fn open(path: &str, ahead: i32, behind: i32, up: Option<Uploader>) -> Result<RemoteDecoder, Error> {
        let described = provider_for(path).ok_or_else(|| Error::Open("no provider for this kind of file is installed".into()))?;
        let hub = Hub::of(described)?;
        // as the display rendering when the viewer said so and the provider offers one (it refuses, or answers scene-linear, when not)
        let first = if NEXT_DISPLAY.load(Acquire) { match ask_open(&hub, path, true) { Some(ToHost::Clip(c)) if c.picture.encoding == "display" => Some(c), Some(ToHost::Clip(c)) => { let clip = c.clip; hub.ask(|id| ToProvider::Close { id, clip }, Box::new(|_| {})); None } _ => None } } else { None };
        let facts = match first { Some(c) => c, None => match ask_open(&hub, path, false) {
            Some(ToHost::Clip(c)) => c, Some(ToHost::Error { message, .. }) => return Err(Error::Open(message)), _ => return Err(Error::Open(format!("{} did not answer", described.name))) } };
        let display = facts.picture.encoding == "display";
        if facts.frames == 0 || facts.picture.sizes.is_empty() { return Err(Error::Open("the clip has no frames".into())) }
        remember(path, &described.name, &facts);
        // the smallest size that still covers a full-HD picture, until a viewer says what it shows (`set_view`)
        let size = size_for(&facts.picture.sizes, 0);
        let (block, card, number, slots) = place(&hub, &size, ahead, behind, &described.name, up.as_ref())?;

        let (frames, rate) = (facts.frames.min(i32::MAX as u64) as i32, (facts.rate.0.max(1) as i32, facts.rate.1.max(1) as i32));
        let fps = rate.0 as f64 / rate.1 as f64;
        let info = SessionInfo { width: facts.width, height: facts.height, frame_count: frames, codec_name: described.name.clone(), codec_short: "remote".into(), pix_fmt: "rgbaf16le".into(), hw_accel: String::new(),
            source_timecode: (!facts.timecode.is_empty()).then(|| facts.timecode.clone()), drop_frame: facts.drop_frame, time_base: (rate.1, rate.0), frame_rate: rate, intra_only: true, meta: meta(display, sar(&facts)), duration_secs: frames as f64 / fps, tags: Default::default() };
        let index = Arc::new(FrameIndex::new(rate.1, rate.0, rate.0, rate.1, frames, true));
        let (tx, rx) = channel();
        let shared = Arc::new(Shared { window: Mutex::new(Window { block, card, pins: (0..slots).map(|_| Arc::new(())).collect(), display, ..Default::default() }), wake: Mutex::new(tx.clone()), stop: AtomicBool::new(false), dead: AtomicBool::new(false), why: Mutex::new(String::new()), view: AtomicU32::new(0), pick: AtomicU32::new(0), redo: AtomicBool::new(false), size: Mutex::new((size.width, size.height)), want_display: AtomicBool::new(display), display: AtomicBool::new(display), clip: AtomicU32::new(facts.clip), stale: AtomicBool::new(false), settings: AtomicU32::new(0), controls: Mutex::new((vec![], None)), controls_came: AtomicU32::new(0), setting: Mutex::new((false, vec![])) });
        let job = Worker { hub, clip: facts.clip, block: number, scale: size.scale, frames, slots, behind: behind.clamp(0, slots as i32 / 4), shared: shared.clone(), tx, rx, flying: HashMap::new(), free: (0..slots).rev().collect(),
            sizes: facts.picture.sizes.clone(), window: (ahead, behind), generation: 0, block_since: 0, fresh: true, changed_at: Instant::now(), turning: None, who: described.name.clone(), path: path.to_string(), display, up };
        job.listen();
        let hub = job.hub.clone();
        let worker = std::thread::Builder::new().name("qcv-remote".into()).spawn(move || job.run()).map_err(|e| Error::Open(e.to_string()))?;
        Ok(RemoteDecoder { info, index, fps, frames, shared, worker: Some(worker), playing: AtomicBool::new(false), seeks: AtomicU32::new(0), published: AtomicU64::new(0), current: AtomicI32::new(-1),
            want: Mutex::new(Some(0)), last: AtomicI32::new(-1), shown: Mutex::new(None), provider: described.name.clone(), facts, hub })
    }
    pub fn frame_index(&self) -> &Arc<FrameIndex> { &self.index }
    pub fn play(&self) { self.playing.store(true, Release) }
    pub fn pause(&self) { self.playing.store(false, Release) }
    pub fn is_playing(&self) -> bool { self.playing.load(Acquire) }
    pub fn state(&self) -> State { if self.shared.dead.load(Acquire) { State::Errored } else { State::Decoding } }
    pub fn seeks_performed(&self) -> u32 { self.seeks.load(Acquire) }
    pub fn published_seq(&self) -> u64 { self.published.load(Acquire) }
    pub fn current_frame(&self) -> i32 { self.current.load(Acquire) }
    /// Why the source stopped (the provider ended, or did not answer); empty while it runs.
    pub fn last_error(&self) -> String { self.shared.why.lock().unwrap().clone() }
    pub fn failed_count(&self) -> usize { self.shared.window.lock().unwrap().failed.len() }
    /// Frames ready before and after the playhead without a gap, as fractions of the clip (the scrubber's band).
    pub fn buffered(&self) -> (i32, i32) {
        let w = self.shared.window.lock().unwrap();
        ((1..=w.playhead).take_while(|d| w.made.contains_key(&(w.playhead - d))).count() as i32, (1..self.frames - w.playhead).take_while(|d| w.made.contains_key(&(w.playhead + d))).count() as i32)
    }

    /// The picture is `width` pixels wide on screen: frames are asked at the smallest size that covers it. A change is
    /// taken up once it has held for a moment (a window being dragged to a new size asks for nothing on the way).
    pub fn set_view(&self, width: u32) { self.shared.view.store(width, Release) }
    /// The decode size the user chose for this clip: a scale the clip offers (see `scales`), or 0 for the automatic one.
    pub fn set_scale_pick(&self, scale: u32) { if self.shared.pick.swap(scale, AcqRel) != scale { let _ = self.shared.wake.lock().unwrap().send(Ev::Wake); } }
    /// The scale the provider would start this clip at (0: it names none, or one the clip does not offer).
    pub fn suggested_scale(&self) -> u32 { let s = self.facts.picture.suggested_scale; if self.facts.picture.sizes.iter().any(|z| z.scale == s) { s } else { 0 } }
    /// The scales this clip can be decoded at, largest picture first.
    pub fn scales(&self) -> Vec<u32> { let mut v: Vec<u32> = self.facts.picture.sizes.iter().map(|s| s.scale).collect(); v.sort_unstable(); v.dedup(); v }
    /// Whether the provider offers its own rendering for a standard screen beside scene-linear light.
    pub fn offers_display(&self) -> bool { self.facts.picture.encodings.iter().any(|e| e == "display") }
    /// Frames as the provider's display rendering (Rec.709, shown as they are) or as scene-linear Rec.2020: the clip is
    /// opened anew in the other encoding, the picture on screen holds until its frame has come again.
    pub fn set_display(&self, display: bool) { if self.offers_display() && self.shared.want_display.swap(display, AcqRel) != display { let _ = self.shared.wake.lock().unwrap().send(Ev::Wake); } }
    /// The provider shows its own panel of this clip's settings (they are the provider's: nothing here sets one). A
    /// change there comes back by itself: the frames are made anew and `settings_changes` counts up.
    pub fn show_settings(&self) { let clip = self.shared.clip.load(Acquire); self.hub.ask(|id| ToProvider::ShowSettings { id, clip }, Box::new(|m| if let ToHost::Error { message, .. } = m { log::warn!("remote sequence: the settings were not shown: {message}") })); }
    /// How many blocks this clip's provider has been handed so far, by every clip of it (for tests: a change of
    /// settings makes none).
    pub fn blocks_handed(&self) -> u32 { self.hub.blocks.load(Acquire) }
    /// Whether the provider changes a setting when asked (else its own panel is the only place).
    pub fn sets(&self) -> bool { self.hub.sets }
    /// The clip's settings as its provider lists them: what each is, what the clip was shot with, what frames are made
    /// with now. The list is asked for at the first call and again after every change; until the answer is here the
    /// one before stands (none at first) - `controls_came` counts the answers.
    pub fn controls(&self) -> Vec<ControlFacts> {
        let now = self.shared.settings.load(Acquire);
        let mut c = self.shared.controls.lock().unwrap();
        if c.1 != Some(now) { c.1 = Some(now); let clip = self.shared.clip.load(Acquire); self.hub.ask(|id| ToProvider::Controls { id, clip }, Self::take_controls(&self.shared)); }
        c.0.clone()
    }
    pub fn controls_came(&self) -> u32 { self.shared.controls_came.load(Acquire) }
    fn take_controls(shared: &Arc<Shared>) -> Reply {
        let sh = shared.clone();
        Box::new(move |m| match m {
            ToHost::Controls { controls, .. } => { sh.controls.lock().unwrap().0 = controls; sh.controls_came.fetch_add(1, AcqRel); }
            ToHost::Error { message, .. } => { log::warn!("remote sequence: a setting was not changed: {message}"); sh.controls_came.fetch_add(1, AcqRel); }
            _ => {}
        })
    }
    /// Ask the provider to change one setting of the clip (`value` None: back to what the clip was shot with;
    /// `setting` None: all of them back). The settings stay the provider's: its answer is the list as it stands, and
    /// the frames are made anew when it says the settings changed.
    pub fn set_setting(&self, setting: Option<&str>, value: Option<f64>) {
        if !self.hub.sets { return }
        let setting = setting.map(str::to_string);
        // (the clip's worker sends them, one at a time and in step with the frames: see `Worker::next_setting`)
        { let mut q = self.shared.setting.lock().unwrap(); if setting.is_none() { q.1.clear() } q.1.retain(|(s, _)| *s != setting); q.1.push((setting, value)); }
        let _ = self.shared.wake.lock().unwrap().send(Ev::Wake);
    }
    /// How often the clip's settings were changed in its provider since the open (thumbnails made before are stale).
    pub fn settings_changes(&self) -> u32 { self.shared.settings.load(Acquire) }
    /// One frame at the clip's full size, as the frames are now (encoding, settings), copied out - for a still. None
    /// when the frames are at full size already, or the provider does not make it.
    pub fn still(&self, frame: i32) -> Option<Frame> {
        let full = self.facts.picture.sizes.iter().max_by_key(|s| s.width)?.clone();
        if full.width <= self.decode_size().0 || !self.hub.alive.load(Acquire) { return None }
        let (block, number) = attach(&self.hub, &full, 1, &self.provider).ok()?;
        let (clip, scale, f, display) = (self.shared.clip.load(Acquire), full.scale, frame.clamp(0, self.frames - 1) as u64, self.display());
        let made = self.hub.call(|id| ToProvider::Frame { id, clip, frame: f, scale, generation: 0, block: number, slot: 0 }, PATIENCE);
        let out = if let Some(ToHost::FrameDone { result: FrameResult::Made, width, height, .. }) = made {
            let (w, h) = (width as usize, height as usize);
            let (row, pitch) = (w * 8, (w * 8).div_ceil(256) * 256);
            let (src, mut rows) = (unsafe { std::slice::from_raw_parts(block.slot(0), row * h) }, vec![0u8; pitch * h]);
            for y in 0..h { rows[y * pitch..y * pitch + row].copy_from_slice(&src[y * row..(y + 1) * row]) }
            Some(Frame { width, height, pixels: Pixels::Planar { planes: vec![Plane::owned(rows, width, height, pitch as u32)], layout: PlanarLayout::RgbaF16 { premultiplied: true } }, meta: meta(display, sar(&self.facts)) })
        } else { None };
        // (no answer from a provider still running: the memory is kept rather than pulled from under it)
        if self.hub.call(|id| ToProvider::Detach { id, block: number }, Duration::from_secs(5)).is_none() && self.hub.alive.load(Acquire) { std::mem::forget(block) }
        out
    }
    /// What the frames are now.
    pub fn display(&self) -> bool { self.shared.display.load(Acquire) }
    /// The size frames are asked at now.
    pub fn decode_size(&self) -> (u32, u32) { *self.shared.size.lock().unwrap() }

    fn move_to(&self, f: i32) {
        let f = f.clamp(0, self.frames - 1);
        let mut w = self.shared.window.lock().unwrap();
        if w.playhead != f { w.playhead = f; drop(w); let _ = self.shared.wake.lock().unwrap().send(Ev::Wake); }
    }
    pub fn seek_to_frame(&self, f: i32) {
        self.move_to(f);
        *self.want.lock().unwrap() = Some(f.clamp(0, self.frames - 1));
        self.last.store(-1, Release);
        self.seeks.fetch_add(1, AcqRel);
    }
    /// A drag move: the playhead follows.
    pub fn scrub_to(&self, f: i32) { self.move_to(f); self.last.store(-1, Release); }

    fn parts(&self, f: i32) -> Option<FrameParts> {
        let w = self.shared.window.lock().unwrap();
        let &(slot, width, height) = w.made.get(&f)?;
        let pin = w.pins[slot as usize].clone();
        // on the card: the slot is copied there into a texture to show, and stays unwritten until the card has done it
        if let Some(card) = &w.card { return Some(FrameParts { f, px: Px::Gpu(card.show(slot, width, height, true, move || drop(pin))), w: width, h: height, display: w.display }) }
        let block = w.block.clone()?;
        Some(FrameParts { f, px: Px::Memory(Arc::new(SlotBytes { block, slot, len: width as usize * height as usize * 8, _pin: pin })), w: width, h: height, display: w.display })
    }
    fn handle(&self, p: &FrameParts) -> FrameHandle {
        // rows of a multiple of 256 bytes are read in place; any other width is copied once into padded rows
        let row = p.w as usize * 8;
        let pixels = match &p.px {
            Px::Gpu(planes) => Pixels::Gpu(planes.clone()),
            Px::Memory(bytes) => {
                let plane = if row % 256 == 0 { Plane { data: bytes.clone(), width: p.w, height: p.h, pitch: row as u32 } } else {
                    let pitch = row.div_ceil(256) * 256;
                    let (src, mut padded) = ((**bytes).as_ref(), vec![0u8; pitch * p.h as usize]);
                    for y in 0..p.h as usize { padded[y * pitch..y * pitch + row].copy_from_slice(&src[y * row..(y + 1) * row]) }
                    Plane::owned(padded, p.w, p.h, pitch as u32)
                };
                Pixels::Planar { planes: vec![plane], layout: PlanarLayout::RgbaF16 { premultiplied: true } }
            }
        };
        let frame = Frame { width: p.w, height: p.h, pixels, meta: meta(p.display, sar(&self.facts)) };
        FrameHandle { frame, pts: p.f as i64, pts_us: if self.fps > 0.0 { (p.f as f64 / self.fps * 1e6) as i64 } else { 0 }, frame_no: p.f, keyframe: true, decode_ms: 0.0 }
    }
    fn landed(&self, p: FrameParts) -> Option<FrameHandle> {
        self.current.store(p.f, Release);
        self.published.fetch_add(1, AcqRel);
        let h = self.handle(&p);
        *self.shown.lock().unwrap() = Some(p);
        Some(h)
    }
    /// The seek target once it is there. A target that failed lands without a picture: the old one holds.
    pub fn fetch_front(&self) -> Option<FrameHandle> {
        let mut want = self.want.lock().unwrap();
        let f = (*want)?;
        if let Some(p) = self.parts(f) { *want = None; return self.landed(p) }
        if self.shared.dead.load(Acquire) || self.shared.window.lock().unwrap().failed.contains(&f) { *want = None; self.current.store(f, Release); self.published.fetch_add(1, AcqRel); }
        None
    }
    /// The playhead is at `f` (`i32::MAX` = wherever a gesture left it): the frame, once, when it is there.
    pub fn fetch_due(&self, f: i32) -> (Option<FrameHandle>, u32) {
        if self.want.lock().unwrap().is_some() { return (self.fetch_front(), 0) }
        let f = if f == i32::MAX { self.shared.window.lock().unwrap().playhead } else { self.move_to(f); f.clamp(0, self.frames - 1) };
        if self.shared.redo.swap(false, AcqRel) { self.last.store(-1, Release) }
        if self.last.load(Acquire) == f { return (None, 0) }
        let Some(p) = self.parts(f) else { return (None, 0) };
        self.last.store(f, Release);
        (self.landed(p), 0)
    }
    /// The frame shown last.
    pub fn fetch_latest(&self) -> Option<FrameHandle> { self.shown.lock().unwrap().clone().map(|p| self.handle(&p)) }
}
impl Drop for RemoteDecoder {
    fn drop(&mut self) {
        self.shared.stop.store(true, Release);
        let _ = self.shared.wake.lock().unwrap().send(Ev::Wake);
        if let Some(w) = self.worker.take() { let _ = w.join(); }
    }
}

struct Worker { hub: Arc<Hub>, clip: u32, block: u32, scale: u32, frames: i32, slots: u32, behind: i32, shared: Arc<Shared>, tx: Sender<Ev>, rx: Receiver<Ev>, flying: HashMap<i32, u32>, free: Vec<u32>,
    sizes: Vec<Size>, /// the read-ahead setting's (ahead, behind)
    window: (i32, i32), /// counts the blocks this clip has had: an answer for an earlier one is not ours any more
    generation: u32, /** the generation the block in use was made at */ block_since: u32, /** a frame has come since the settings last changed; when they did */ fresh: bool, changed_at: Instant, /// a size the viewer asks for, and since when
    turning: Option<(u32, Instant)>, who: String, path: String, /** the presenter's device, for blocks on its card */ up: Option<Uploader>, /// the clip is open as its display rendering
    display: bool }
/// How long a new size on screen has to hold before frames are asked at it.
const SETTLE: Duration = Duration::from_millis(400);
impl Worker {
    /// Told when the clip's settings change at its provider.
    fn listen(&self) {
        let shared = self.shared.clone();
        self.hub.changed.lock().unwrap().insert(self.clip, Box::new(move || { shared.stale.store(true, Release); shared.settings.fetch_add(1, AcqRel); let _ = shared.wake.lock().unwrap().send(Ev::Wake); }));
    }
    fn die(&self, why: &str) { *self.shared.why.lock().unwrap() = why.to_string(); self.shared.dead.store(true, Release); }
    fn run(mut self) {
        loop {
            if self.shared.stop.load(Acquire) { break }
            if !self.hub.alive.load(Acquire) { self.die("The provider ended."); break }
            self.follow_view();
            self.feed();
            let patience = if self.shared.setting.lock().unwrap().1.is_empty() { 200 } else { 30 };
            match self.rx.recv_timeout(Duration::from_millis(patience)) {
                Ok(Ev::Answer(m, frame, slot, generation)) => self.answered(m, frame, slot, generation),
                Ok(Ev::Wake) | Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
            while let Ok(e) = self.rx.try_recv() { if let Ev::Answer(m, frame, slot, generation) = e { self.answered(m, frame, slot, generation) } }
            self.next_setting();
        }
        // The clip and the block are given back. A provider that is alive answers `detached` once nothing of ours is
        // under way; only then (or once it is gone) may the memory be let go - and it stays mapped for as long as a
        // frame still on screen reads it.
        let (block, card) = { let mut w = self.shared.window.lock().unwrap(); (w.block.take(), w.card.take()) };
        self.hub.changed.lock().unwrap().remove(&self.clip);
        if self.hub.alive.load(Acquire) {
            let detached = self.hub.call(|id| ToProvider::Detach { id, block: self.block }, Duration::from_secs(5));
            let _ = self.hub.call(|id| ToProvider::Close { id, clip: self.clip }, Duration::from_secs(5));
            // no answer from a provider still running: it may yet write - the mapping is kept rather than pulled from under it
            if detached.is_none() && self.hub.alive.load(Acquire) { if let Some(b) = block { std::mem::forget(b) } if let Some(c) = card { std::mem::forget(c) } }
        }
    }
    /// The viewer shows the picture at another size, and has for a moment: a block of slots of that size takes the
    /// place of this one. The frames made so far go with the old block, which lives on for as long as the frame on
    /// screen reads it and the provider has not said it is done with it.
    fn follow_view(&mut self) {
        let (view, display) = (self.shared.view.load(Acquire), self.shared.want_display.load(Acquire));
        let pick = self.shared.pick.load(Acquire);
        // (a size the user chose stands, whatever the picture measures on screen; one the clip does not offer is no choice)
        let chosen = if pick == 0 { None } else { self.sizes.iter().find(|s| s.scale == pick).cloned() };
        let Some(want) = chosen.or_else(|| if view == 0 { self.sizes.iter().find(|s| s.scale == self.scale).cloned() } else { Some(size_for(&self.sizes, view)) }) else { return };
        // (its settings changed at the provider: the frames made so far are thrown away, at once)
        let stale = self.shared.stale.swap(false, AcqRel);
        // Its settings changed, the size and the encoding did not: the block STAYS and the frames in it are made anew.
        // (A new block for every change was hundreds of megabytes of the card made and freed at every step of a
        // slider, many times a second - a card gave up under it, 2026-12-01.) The slots of the frames thrown away
        // are free again, those the presenter still reads last; a frame still under way gives its slot back when
        // its answer comes (`answered`), and is not shown.
        if stale && display == self.display && want.scale == self.scale {
            self.turning = None;
            let mut w = self.shared.window.lock().unwrap();
            let mut back: Vec<u32> = w.made.drain().map(|(_, (slot, ..))| slot).collect();
            back.sort_by_key(|s| Arc::strong_count(&w.pins[*s as usize]) == 1);   // (read ones first: `free` is taken from its end)
            w.failed.clear();
            drop(w);
            self.free.splice(0..0, back);
            self.flying.clear();
            self.generation += 1;
            (self.fresh, self.changed_at) = (false, Instant::now());
            self.shared.redo.store(true, Release);
            return
        }
        if display == self.display && !stale {
            if want.scale == self.scale { self.turning = None; return }
            match self.turning { Some((scale, since)) if scale == want.scale => if since.elapsed() < SETTLE { return }, _ => { self.turning = Some((want.scale, Instant::now())); return } }
        }
        self.turning = None;
        // another encoding (taken up at once): the clip is opened anew in it, and the frames of the old one go with the old block
        let mut clip = self.clip;
        if display != self.display { match ask_open(&self.hub, &self.path, display) {
            Some(ToHost::Clip(c)) if (c.picture.encoding == "display") == display => clip = c.clip,
            other => { if let Some(ToHost::Clip(c)) = other { let clip = c.clip; self.hub.ask(|id| ToProvider::Close { id, clip }, Box::new(|_| {})); } log::warn!("remote sequence: the clip did not open in the other encoding"); self.shared.want_display.store(self.display, Release); return }
        } }
        let (block, card, number, slots) = match place(&self.hub, &want, self.window.0, self.window.1, &self.who, self.up.as_ref()) { Ok(b) => b, Err(e) => {
            log::warn!("remote sequence: no block at {} x {}: {e}", want.width, want.height); self.shared.view.store(0, Release); self.shared.want_display.store(self.display, Release);
            if clip != self.clip { self.hub.ask(|id| ToProvider::Close { id, clip }, Box::new(|_| {})); }
            return } };
        let old = { let mut w = self.shared.window.lock().unwrap(); w.made.clear(); w.failed.clear(); w.pins = (0..slots).map(|_| Arc::new(())).collect(); w.display = display; (std::mem::replace(&mut w.block, block), std::mem::replace(&mut w.card, card)) };
        if clip != self.clip {
            let gone = std::mem::replace(&mut self.clip, clip); self.hub.changed.lock().unwrap().remove(&gone); self.listen(); self.shared.clip.store(clip, Release);
            self.hub.ask(|id| ToProvider::Close { id, clip: gone }, Box::new(|_| {})); self.display = display; self.shared.display.store(display, Release);
        }
        let was = std::mem::replace(&mut self.block, number);
        (self.scale, self.slots, self.behind, self.generation) = (want.scale, slots, self.window.1.clamp(0, slots as i32 / 4), self.generation + 1);
        self.block_since = self.generation;
        self.free = (0..slots).rev().collect(); self.flying.clear();
        *self.shared.size.lock().unwrap() = (want.width, want.height);
        self.shared.redo.store(true, Release);
        self.hub.ask(|id| ToProvider::Detach { id, block: was }, Box::new(move |_| drop(old)));
    }
    /// The next change of a setting the user asked for goes to the provider when the one before has been answered
    /// AND a frame made with it has come (or a quarter of a second has passed): a slider being drawn asks for far
    /// more changes than frames can follow, and each one throws the frames under way away - sent as they come, the
    /// picture would stand still until the hand lets go.
    fn next_setting(&mut self) {
        if !self.fresh && self.changed_at.elapsed() < Duration::from_millis(250) { return }
        let next = { let mut q = self.shared.setting.lock().unwrap(); if q.0 || q.1.is_empty() { return } q.0 = true; q.1.remove(0) };
        let (clip, sh) = (self.clip, self.shared.clone());
        let took = RemoteDecoder::take_controls(&self.shared);
        let sent = self.hub.ask(|id| ToProvider::Set { id, clip, setting: next.0, value: next.1 }, Box::new(move |m| { took(m); sh.setting.lock().unwrap().0 = false; let _ = sh.wake.lock().unwrap().send(Ev::Wake); }));
        if !sent { let mut q = self.shared.setting.lock().unwrap(); q.0 = false; q.1.clear(); }
        (self.fresh, self.changed_at) = (false, Instant::now());
    }
    fn answered(&mut self, m: ToHost, frame: i32, slot: u32, generation: u32) {
        // (an answer of before: the frame is not wanted any more; its slot is free again where the block is still this one)
        if generation != self.generation { if generation >= self.block_since { self.free.insert(0, slot) } return }
        self.flying.remove(&frame);
        let mut w = self.shared.window.lock().unwrap();
        match m {
            ToHost::FrameDone { result: FrameResult::Made, width, height, .. } => { w.made.insert(frame, (slot, width, height)); self.fresh = true; }
            ToHost::FrameDone { result: FrameResult::Failed, message, .. } => { log::warn!("remote sequence: frame {frame}: {message}"); if !w.failed.contains(&frame) { w.failed.push(frame) } self.free.push(slot) }
            _ => self.free.push(slot),
        }
    }
    /// Ask for the frames wanted most, as far as flight and slots allow: the playhead's, then on from it (round the
    /// clip's end), and what lies just behind is kept.
    fn feed(&mut self) {
        if self.flying.len() >= IN_FLIGHT { return }
        let mut w = self.shared.window.lock().unwrap();
        let (c, n) = (w.playhead, self.frames);
        let ahead = (self.slots as i32 - IN_FLIGHT as i32 - self.behind).max(1).min(n);
        let wanted: Vec<i32> = (0..ahead).map(|d| (c + d) % n).collect();
        let kept = |f: i32| wanted.contains(&f) || (f < c && c - f <= self.behind);
        for &frame in &wanted {
            if self.flying.len() >= IN_FLIGHT { break }
            if w.made.contains_key(&frame) || self.flying.contains_key(&frame) || w.failed.contains(&frame) { continue }
            let slot = match self.free.pop() { Some(s) => s, None => {
                // give up the frame farthest from the playhead that is neither wanted nor still read by the presenter
                let far = |f: i32| if f >= c { f - c } else { (c - f) * 3 };
                let victim = w.made.iter().filter(|(f, (slot, ..))| !kept(**f) && Arc::strong_count(&w.pins[*slot as usize]) == 1).max_by_key(|(f, _)| far(**f)).map(|(f, _)| *f);
                let Some(victim) = victim else { break };
                w.made.remove(&victim).unwrap().0
            } };
            let tx = self.tx.clone();
            let (clip, scale, block, generation) = (self.clip, self.scale, self.block, self.generation);
            if !self.hub.ask(|id| ToProvider::Frame { id, clip, frame: frame as u64, scale, generation: 0, block, slot }, Box::new(move |m| { let _ = tx.send(Ev::Answer(m, frame, slot, generation)); })) { self.free.push(slot); break }
            self.flying.insert(frame, slot);
        }
    }
}

/// A remote sequence's thumbnails: its provider makes the frame at a small size into one slot of its own, and the
/// samples go on as the linear light they are (the colour stage reads them as it reads the clip's picture).
pub struct RemoteThumbLoader { hub: Arc<Hub>, clip: u32, block: Arc<Block>, number: u32, scale: u32, frames: u64, display: bool }
unsafe impl Send for RemoteThumbLoader {}
impl RemoteThumbLoader {
    /// `display`: the provider's display rendering (as the viewer shows the clip then), handed on as code values.
    pub fn open(path: &str, display: bool) -> Option<RemoteThumbLoader> {
        let described = provider_for(path)?;
        let hub = Hub::of(described).ok()?;
        let Some(ToHost::Clip(c)) = ask_open(&hub, path, display) else { return None };
        let display = c.picture.encoding == "display";
        if c.frames == 0 || c.picture.sizes.is_empty() { return None }
        let size = size_for(&c.picture.sizes, 480);
        match attach(&hub, &size, 1, &described.name) {
            Ok((block, number)) => Some(RemoteThumbLoader { hub, clip: c.clip, block, number, scale: size.scale, frames: c.frames, display }),
            Err(_) => { let clip = c.clip; hub.ask(|id| ToProvider::Close { id, clip }, Box::new(|_| {})); None }
        }
    }
}
impl crate::thumbnail_cache::ThumbLoader for RemoteThumbLoader {
    fn load_thumbnail(&mut self, source_frame: i32, max_size: u32) -> Option<crate::thumbnail_cache::ThumbPixels> {
        let frame = (source_frame.max(0) as u64).min(self.frames - 1);
        let (clip, scale, block) = (self.clip, self.scale, self.number);
        let Some(ToHost::FrameDone { result: FrameResult::Made, width, height, .. }) = self.hub.call(|id| ToProvider::Frame { id, clip, frame, scale, generation: 0, block, slot: 0 }, PATIENCE) else { return None };
        let (w, h) = (width as usize, height as usize);
        if w == 0 || h == 0 { return None }
        let src = unsafe { std::slice::from_raw_parts(self.block.slot(0), w * h * 8) };
        // reduced to fit the longest side by taking the nearest sample (as the video thumbnails are)
        let k = if max_size == 0 { 1.0 } else { (max_size as f64 / w.max(h) as f64).min(1.0) };
        let (tw, th) = (((w as f64 * k).round() as usize).max(1), ((h as f64 * k).round() as usize).max(1));
        let mut out = Vec::with_capacity(tw * th * 3);
        for y in 0..th { let sy = (y * h / th).min(h - 1); for x in 0..tw { let i = (sy * w + (x * w / tw).min(w - 1)) * 8; for c in 0..3 {
            let bits = u16::from_le_bytes([src[i + c * 2], src[i + c * 2 + 1]]);
            out.push(if self.display { let v = half::f16::from_bits(bits).to_f32(); ((if v.is_nan() { 0.0 } else { v.clamp(0.0, 1.0) }) * 65535.0 + 0.5) as u16 } else { bits })
        } } }
        let samples = if self.display { crate::thumbnail_cache::ThumbSamples::Code16(out) } else { crate::thumbnail_cache::ThumbSamples::Half(out) };
        Some(crate::thumbnail_cache::ThumbPixels { width: tw as u32, height: th as u32, samples, wide: !self.display })
    }
}
impl Drop for RemoteThumbLoader {
    fn drop(&mut self) {
        if !self.hub.alive.load(Acquire) { return }
        let (block, clip) = (self.number, self.clip);
        let detached = self.hub.call(|id| ToProvider::Detach { id, block }, Duration::from_secs(5));
        self.hub.ask(|id| ToProvider::Close { id, clip }, Box::new(|_| {}));
        // (as the decoder: no answer from a provider still running - the memory is kept rather than pulled from under it)
        if detached.is_none() && self.hub.alive.load(Acquire) { std::mem::forget(self.block.clone()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::thumbnail_cache::{ThumbLoader, ThumbSamples};
    fn wait(patience: u64, mut f: impl FnMut() -> bool) -> bool { let t = Instant::now(); while t.elapsed() < Duration::from_secs(patience) { if f() { return true } std::thread::sleep(Duration::from_millis(5)) } false }
    /// With a provider described on this machine and a clip it reads named in `QCV_REMOTE_CLIP` (fixtures never
    /// travel): its facts without frames, a thumbnail, the decode size following the viewer, and the provider killed.
    #[test]
    fn a_provider_serves_facts_thumbnails_and_sizes_and_may_die() {
        let Ok(clip) = std::env::var("QCV_REMOTE_CLIP") else { eprintln!("QCV_REMOTE_CLIP not set: skipped"); return };
        let t = Instant::now();
        let (name, c) = facts(&clip).expect("the clip's facts");
        eprintln!("facts from {name}: {} x {}, {} frames, sizes {:?} ({:.0} ms)", c.width, c.height, c.frames, c.picture.sizes.iter().map(|s| s.width).collect::<Vec<_>>(), t.elapsed().as_secs_f64() * 1e3);
        assert!(c.frames > 0 && c.width > 0);
        assert!(facts(&clip).is_some(), "the facts are remembered");

        let t = Instant::now();
        let mut thumbs = RemoteThumbLoader::open(&clip, false).expect("a thumbnail loader");
        let px = thumbs.load_thumbnail((c.frames / 2) as i32, 320).expect("a thumbnail");
        eprintln!("thumbnail {} x {} ({:.0} ms with the open)", px.width, px.height, t.elapsed().as_secs_f64() * 1e3);
        assert!(px.width.max(px.height) == 320);
        let ThumbSamples::Half(v) = &px.samples else { panic!("linear samples") };
        assert_eq!(v.len(), (px.width * px.height * 3) as usize);
        assert!(v.iter().any(|b| half::f16::from_bits(*b).to_f32() > 0.01), "the thumbnail has a picture");
        let t = Instant::now();
        for f in 0..8 { thumbs.load_thumbnail(f, 320).expect("a thumbnail"); }
        eprintln!("8 more thumbnails: {:.1} ms each", t.elapsed().as_secs_f64() * 1e3 / 8.0);

        let d = RemoteDecoder::open(&clip, 24, 4, None).expect("the clip opens beside its thumbnail loader");
        assert!(wait(20, || d.fetch_front().is_some()), "the first frame lands");
        let first = d.decode_size();
        let small = c.picture.sizes.iter().map(|s| s.width).min().unwrap();
        if small < first.0 {
            d.set_view(small.min(600));
            let t = Instant::now();
            assert!(wait(20, || d.decode_size().0 < first.0), "frames are asked at the smaller size");
            assert!(wait(20, || d.fetch_due(i32::MAX).0.is_some_and(|h| h.frame.width == d.decode_size().0)), "the frame on screen comes again at the new size");
            eprintln!("size {} -> {} wide, the frame again after {:.0} ms (of which {} ms are the wait for the view to settle)", first.0, d.decode_size().0, t.elapsed().as_secs_f64() * 1e3, SETTLE.as_millis());
            d.set_view(first.0);
            assert!(wait(20, || d.decode_size() == first && d.fetch_due(i32::MAX).0.is_some()), "and back");
        }
        drop(thumbs);
        if d.offers_display() {
            let t = Instant::now();
            d.set_display(true);
            assert!(wait(20, || d.fetch_due(i32::MAX).0.is_some_and(|h| h.frame.meta.transfer == Transfer::Srgb)), "the frame on screen comes again as the display rendering");
            eprintln!("scene-linear -> display: the frame again after {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
            assert!(d.display());
            let mut shown = RemoteThumbLoader::open(&clip, true).expect("a thumbnail loader for the display rendering");
            assert!(matches!(shown.load_thumbnail(0, 320).expect("a thumbnail").samples, ThumbSamples::Code16(_)));
            drop(shown);
            d.set_display(false);
            assert!(wait(20, || d.fetch_due(i32::MAX).0.is_some_and(|h| h.frame.meta.transfer == Transfer::Linear)), "and back");
        }
        // a still at full size, and a scrub: the pointer dragged to places far apart, each waited for
        let t = Instant::now();
        if d.decode_size().0 < c.width {
            let still = d.still(0).expect("a still at full size");
            eprintln!("still {} x {} after {:.0} ms", still.width, still.height, t.elapsed().as_secs_f64() * 1e3);
            assert_eq!((still.width, still.height), (c.width, c.height));
        } else { assert!(d.still(0).is_none(), "the frames are at full size already: no other still") }
        if c.frames > 1 {   // (a clip of one frame has nowhere to scrub to)
            let mut waits: Vec<f64> = (0..24).map(|n| { let f = ((n * 37 + 11) % c.frames as i32).max(1); let t = Instant::now(); d.scrub_to(f); assert!(wait(20, || d.fetch_due(i32::MAX).0.is_some_and(|h| h.frame_no == f)), "the scrubbed frame comes"); t.elapsed().as_secs_f64() * 1e3 }).collect();
            waits.sort_by(|a, b| a.total_cmp(b));
            eprintln!("scrub: 24 moves to far frames at {} wide, the frame after {:.0} ms in the middle, {:.0} ms at worst", d.decode_size().0, waits[12], waits[23]);
        }
        d.seek_to_frame(0); assert!(wait(20, || d.fetch_front().is_some()));
        // its settings changed in the provider's own panel (a run with `QCV_REMOTE_SETTINGS` set, and a provider that
        // changes one by itself when its panel comes up - no person is there): the frame on screen comes anew
        if std::env::var_os("QCV_REMOTE_SETTINGS").is_some() {
            let before = d.fetch_latest().map(|h| match &h.frame.pixels { Pixels::Planar { planes, .. } => planes[0].data.as_ref().as_ref()[..4096].to_vec(), _ => vec![] }).unwrap();
            let t = Instant::now();
            d.show_settings();
            assert!(wait(20, || d.settings_changes() > 0), "the change is told");
            let told = t.elapsed();
            assert!(wait(20, || d.fetch_due(i32::MAX).0.is_some()), "the frame on screen comes again");
            let after = d.fetch_latest().map(|h| match &h.frame.pixels { Pixels::Planar { planes, .. } => planes[0].data.as_ref().as_ref()[..4096].to_vec(), _ => vec![] }).unwrap();
            eprintln!("settings: told after {:.0} ms (the panel coming up), the frame again {:.0} ms later, its samples {}", told.as_secs_f64() * 1e3, (t.elapsed() - told).as_secs_f64() * 1e3, if before != after { "differ" } else { "ARE THE SAME" });
            assert!(before != after, "the frame is made with the new settings");
        }
        // the clip left and entered again, as a bin's rows are clicked through: each open lands its first frame, and
        // leaving does not wait on the provider for long
        for round in 0..4 {
            let t = Instant::now();
            let again = RemoteDecoder::open(&clip, 24, 4, None).expect("the clip opens again");
            assert!(wait(20, || again.fetch_front().is_some()), "its first frame lands");
            let first = t.elapsed();
            if round % 2 == 1 { again.play(); again.seek_to_frame((c.frames / 2) as i32); let _ = wait(1, || again.fetch_front().is_some()); }   // (left in the middle of work)
            let t = Instant::now();
            drop(again);
            eprintln!("round {round}: first frame after {:.0} ms, left in {:.0} ms", first.as_secs_f64() * 1e3, t.elapsed().as_secs_f64() * 1e3);
            assert!(t.elapsed() < Duration::from_secs(1), "leaving the clip is quick");
        }
        d.play();
        /* frame 0 was handed out above, and each frame is handed out once */ for f in 1..(c.frames.min(12) as i32) { assert!(wait(20, || d.fetch_due(f).0.is_some()), "frame {f} plays") }
        let (behind, ahead) = d.buffered();
        eprintln!("buffered {behind} behind, {ahead} ahead");

        // the provider is killed under the clip
        let pid = Hub::of(provider_for(&clip).unwrap()).unwrap().provider.pid();
        let _ = if cfg!(windows) { std::process::Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).output().map(|_| ()) } else { std::process::Command::new("kill").args(["-9", &pid.to_string()]).status().map(|_| ()) };
        let t = Instant::now();
        assert!(wait(5, || d.state() == State::Errored), "the clip says its provider ended");
        eprintln!("killed: the clip is in error after {:.0} ms: {}", t.elapsed().as_secs_f64() * 1e3, d.last_error());
        assert!(d.fetch_latest().is_some(), "the last picture holds");
        drop(d);
        assert!(RemoteDecoder::open(&clip, 24, 4, None).is_ok(), "the next open starts the provider anew");
    }
    /// Windows, with a provider that writes blocks on the GPU and `QCV_REMOTE_CARD` set beside `QCV_REMOTE_CLIP`: the
    /// clip's frames through a block on the presenter's card are the picture its frames through memory are, and they
    /// come as textures; frames are counted each way.
    /// A provider that says it sets: its list is read, a change asked for comes back as the provider made it, and the
    /// frames are made anew. (QCV_REMOTE_SETS: with a provider whose settings may be changed for the test.)
    #[test]
    fn a_setting_changed_through_the_link() {
        let (Ok(clip), true) = (std::env::var("QCV_REMOTE_CLIP"), std::env::var_os("QCV_REMOTE_SETS").is_some()) else { eprintln!("QCV_REMOTE_CLIP and QCV_REMOTE_SETS not set: skipped"); return };
        let d = RemoteDecoder::open(&clip, 24, 4, None).expect("the clip");
        assert!(d.sets(), "the provider says it sets");
        d.controls();
        assert!(wait(10, || d.controls_came() >= 1), "the list comes");
        let list = d.controls();
        eprintln!("settings: {}", list.iter().map(|c| format!("{} ({}) {} [as shot {}]", c.id, c.kind, c.value, c.as_shot)).collect::<Vec<_>>().join(", "));
        let Some(range) = list.iter().find(|c| c.kind == "range" && c.max > c.min) else { eprintln!("no range among them: nothing more to try"); return };
        let (before, came) = (d.settings_changes(), d.controls_came());
        let want = if range.value < (range.min + range.max) / 2.0 { range.max } else { range.min };
        d.set_setting(Some(&range.id), Some(want + 1e9 * (want - range.value).signum()));   // (beyond the range: the provider clamps)
        assert!(wait(10, || d.controls_came() > came && d.settings_changes() > before), "the answer and the change come");
        let now = d.controls().into_iter().find(|c| c.id == range.id).unwrap();
        assert!((now.value - want).abs() < 1e-6, "{} is {} after asking beyond {want}", now.id, now.value);
        d.seek_to_frame(0);
        assert!(wait(30, || d.fetch_front().is_some()), "a frame with the new setting");
        let came = d.controls_came();
        d.set_setting(None, None);
        assert!(wait(10, || d.controls_came() > came), "the answer to all as shot");
        assert!(wait(10, || d.controls().iter().all(|c| c.value == c.as_shot)), "everything is as shot again");
    }
    /// A slider drawn while the clip plays: many changes a second. No block is made for them, the frames keep
    /// coming, and at the end the picture is the last setting's. (QCV_REMOTE_CARD on Windows: through a block on
    /// the card, where a new block for every change once brought a card down.)
    #[test]
    fn settings_changed_many_times_while_playing() {
        let (Ok(clip), true) = (std::env::var("QCV_REMOTE_CLIP"), std::env::var_os("QCV_REMOTE_SETS").is_some()) else { eprintln!("QCV_REMOTE_CLIP and QCV_REMOTE_SETS not set: skipped"); return };
        let on_card = cfg!(windows) && std::env::var_os("QCV_REMOTE_CARD").is_some();
        let engine = on_card.then(|| min_present::engine::Engine::headless(wgpu::TextureFormat::Rgba16Float).expect("a headless engine"));
        if on_card { gpu_blocks(true) }
        let d = RemoteDecoder::open(&clip, 24, 4, engine.as_ref().map(|e| e.uploader())).expect("the clip");
        d.controls();
        assert!(wait(10, || d.controls_came() >= 1), "the list comes");
        let Some(range) = d.controls().into_iter().find(|c| c.kind == "range" && c.max > c.min) else { eprintln!("no range among its settings: nothing to draw"); return };
        d.seek_to_frame(0);
        assert!(wait(30, || d.fetch_front().is_some()), "the first frame");
        let (blocks, changes) = (d.blocks_handed(), d.settings_changes());
        d.play();
        let (t, mut shown, mut frame) = (Instant::now(), 0, 1);
        for step in 0..120 {
            let v = range.min + (range.max - range.min) * (0.2 + 0.6 * ((step % 20) as f64 / 19.0));
            d.set_setting(Some(&range.id), Some(v));
            let until = Instant::now() + Duration::from_millis(25);
            while Instant::now() < until { if d.fetch_due(frame).0.is_some() { shown += 1; frame = (frame + 1) % d.frames; } std::thread::sleep(Duration::from_millis(2)); }
        }
        let secs = t.elapsed().as_secs_f64();
        assert!(wait(10, || d.fetch_due(frame).0.is_some()), "frames still come after the last change");
        eprintln!("120 changes asked in {secs:.1} s while playing{}: {} taken up by the provider, {shown} frames shown, {} blocks made for them", if on_card { " through the card" } else { "" }, d.settings_changes() - changes, d.blocks_handed() - blocks);
        assert_eq!(d.blocks_handed(), blocks, "a change of settings makes no block");
        assert!(d.settings_changes() > changes, "the provider took changes up");
        assert!(d.last_error().is_empty(), "the clip is well: {}", d.last_error());
        d.set_setting(None, None);
        assert!(wait(10, || d.controls().iter().all(|c| c.value == c.as_shot)), "everything is as shot again");
        if on_card { gpu_blocks(false) }
    }
    #[cfg(windows)]
    #[test]
    fn frames_from_a_block_on_the_card() {
        let (Ok(clip), true) = (std::env::var("QCV_REMOTE_CLIP"), std::env::var_os("QCV_REMOTE_CARD").is_some()) else { eprintln!("QCV_REMOTE_CLIP and QCV_REMOTE_CARD not set: skipped"); return };
        let mut engine = min_present::engine::Engine::headless(wgpu::TextureFormat::Rgba16Float).expect("a headless engine");
        let up = engine.uploader();
        let mut look = |d: &RemoteDecoder, f: i32| -> (Vec<f32>, bool) {
            d.seek_to_frame(f);
            let mut got = None;
            assert!(wait(30, || { got = d.fetch_front(); got.is_some() }), "frame {f} lands");
            let h = got.unwrap();
            let on_card = matches!(h.frame.pixels, Pixels::Gpu(_));
            engine.show(&h.frame).expect("the frame shown");
            (engine.capture(false).expect("the picture").0, on_card)
        };
        // through memory, then through the card: the same decoder size (full HD's cover), the same frames
        gpu_blocks(false);
        let memory = RemoteDecoder::open(&clip, 24, 4, Some(up.clone())).expect("the clip through memory");
        let frames = memory.frames;
        let picks: Vec<i32> = [0, frames / 2, frames - 1].into_iter().collect();
        let through_memory: Vec<Vec<f32>> = picks.iter().map(|f| { let (px, on_card) = look(&memory, *f); assert!(!on_card); px }).collect();
        let rate = |d: &RemoteDecoder| -> f64 { d.seek_to_frame(0); assert!(wait(30, || d.fetch_front().is_some())); d.play(); let n = frames.min(90); let t = Instant::now(); for f in 1..n { assert!(wait(30, || d.fetch_due(f).0.is_some()), "frame {f} plays") } (n - 1) as f64 / t.elapsed().as_secs_f64() };
        let memory_rate = rate(&memory);
        let size = memory.decode_size();
        drop(memory);
        gpu_blocks(true);
        let card = RemoteDecoder::open(&clip, 24, 4, Some(up.clone())).expect("the clip through the card");
        assert_eq!(card.decode_size(), size);
        for (f, want) in picks.iter().zip(&through_memory) {
            let (px, on_card) = look(&card, *f);
            assert!(on_card, "the frame comes as a texture from a block on the card (was the block refused? see the log)");
            let far = px.iter().zip(want).filter(|(a, b)| (**a - **b).abs() > 0.01 * a.abs().max(b.abs()).max(0.01)).count();
            eprintln!("frame {f} at {} x {}: {far} of {} values more than 1 % from the memory path's", size.0, size.1, px.len());
            assert!((far as f64) < px.len() as f64 * 0.001, "the picture through the card is the picture through memory");
        }
        let card_rate = rate(&card);
        eprintln!("played as fast as they come at {} x {}: {card_rate:.0} frames a second through the card, {memory_rate:.0} through memory", size.0, size.1);
        // at full size, where the card is for
        let full = card.facts.picture.sizes.iter().map(|s| s.width).max().unwrap();
        if full > size.0 {
            card.set_view(full);
            let came = wait(30, || card.decode_size().0 == full && card.fetch_due(i32::MAX).0.is_some());
            assert!(came, "the clip at full size through the card (decoding at {:?}, last error: {})", card.decode_size(), card.last_error());
            let full_rate = rate(&card);
            eprintln!("at full size ({} x {}): {full_rate:.0} frames a second through the card", card.decode_size().0, card.decode_size().1);
        }
        // two clips at once, each with a block of its own on the card (a dual view's two sides): both come as textures,
        // both play, and the card's budget is shared by what the system says is left
        let other = RemoteDecoder::open(&std::env::var("QCV_REMOTE_CLIP_B").unwrap_or(clip.clone()), 24, 4, Some(up.clone())).expect("a second clip through the card");
        let (_, a_on_card) = look(&card, 1);
        let (_, b_on_card) = look(&other, 2.min(other.frames - 1));
        assert!(a_on_card && b_on_card, "both clips come from blocks on the card");
        card.seek_to_frame(0); other.seek_to_frame(0);
        assert!(wait(30, || card.fetch_front().is_some()) && wait(30, || other.fetch_front().is_some()));
        card.play(); other.play();
        let n = card.frames.min(other.frames).min(60);
        let t = Instant::now();
        for f in 1..n { assert!(wait(30, || card.fetch_due(f).0.is_some()), "side A frame {f}"); assert!(wait(30, || other.fetch_due(f).0.is_some()), "side B frame {f}") }
        eprintln!("two clips at once at {} x {} and {} x {}: {:.0} frames a second each", card.decode_size().0, card.decode_size().1, other.decode_size().0, other.decode_size().1, (n - 1) as f64 / t.elapsed().as_secs_f64());
        drop(other);
        drop(card);
        gpu_blocks(false);
    }
}
