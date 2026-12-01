//! A provider that reads no file: whatever path it is asked to open is a clip of a moving pattern, 1920 x 1080, 240
//! frames at 24 a second, without sound. It is the link's other end in about a hundred lines - something to read
//! beside `PROTOCOL.md`, and what a host is tried against where no real provider is at hand (canon row 630).
//!
//! On Windows it also writes blocks on the GPU (canon row 633), with Direct3D itself - from memory, since its frames
//! are made there: the kind of block is not tied to how a provider decodes.
//!
//! `pattern_provider describe <file>` writes its description (it "opens" the extension `pattern`); with no argument
//! it speaks the link on its standard input and output.
use min_framelink::msg::*;
use min_framelink::shm::Block;
use std::collections::HashMap;
use std::io::{BufRead, Write};

const W: u32 = 1920;
const H: u32 = 1080;
const FRAMES: u64 = 240;
const PAGE: u64 = 16384;

/// The bits of a 16-bit half float for a value between 0 and 65504.
fn half(v: f32) -> u16 {
    let b = v.max(0.0).to_bits();
    let (e, m) = (((b >> 23) & 0xff) as i32 - 127 + 15, (b >> 13) & 0x3ff);
    if v <= 0.0 || e <= 0 { 0 } else if e >= 31 { 0x7bff } else { ((e as u16) << 10) | m as u16 }
}
/// A ramp from left to right in red, from top to bottom in green, and a bright bar that crosses the picture once
/// over the clip (above 1 where the clip is scene-linear: a host that shows more than standard white shows it).
/// (`pitch`: the bytes from one row's start to the next.)
/// The pattern's settings (one of each kind, so that a host's controls can be tried): `gain` multiplies the ramp,
/// `tint` warms or cools it, `bar` switches the bright bar. One set for the whole provider.
#[derive(Clone, Copy)]
struct Look { gain: f64, tint: f64, bar: f64 }
const AS_SHOT: Look = Look { gain: 1.0, tint: 0.0, bar: 1.0 };
fn controls(l: Look) -> Vec<ControlFacts> {
    let c = |id: &str, label: &str, kind: &str, as_shot: f64, value: f64| ControlFacts { id: id.into(), label: label.into(), kind: kind.into(), options: vec![], min: 0.0, max: 0.0, step: 0.0, as_shot, value };
    vec![ControlFacts { min: 0.25, max: 4.0, step: 0.05, ..c("gain", "Gain", "range", AS_SHOT.gain, l.gain) },
        ControlFacts { options: vec![(0.0, "Neutral".into()), (1.0, "Warm".into()), (2.0, "Cool".into())], ..c("tint", "Tint", "choice", AS_SHOT.tint, l.tint) },
        c("bar", "Bar", "switch", AS_SHOT.bar, l.bar)]
}
fn draw(to: &mut [u8], w: u32, h: u32, pitch: usize, frame: u64, display: bool, look: Look) {
    let bar = (frame as f32 + 0.5) / FRAMES as f32;
    for y in 0..h { for x in 0..w {
        let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
        let lit = look.bar != 0.0 && (u - bar).abs() < 0.01;
        let px = if lit { [if display { 1.0 } else { 4.0 }; 3] } else { let (g, t) = (look.gain as f32, [[1.0, 1.0, 1.0], [1.15, 1.0, 0.8], [0.8, 1.0, 1.15]][(look.tint as usize).min(2)]); [u * 0.8 * g * t[0], v * 0.8 * g * t[1], 0.18 * g * t[2]] };
        let at = y as usize * pitch + x as usize * 8;
        for (c, value) in px.into_iter().chain([1.0]).enumerate() { to[at + c * 2..at + c * 2 + 2].copy_from_slice(&half(value).to_le_bytes()) }
    } }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("describe") {
        let to = args.get(2).expect("describe <file>");
        let me = min_framelink::described::Described { version: 1, name: "Pattern".into(), executable: std::env::current_exe()?, args: vec![], extensions: vec!["pattern".into()] };
        return std::fs::write(to, serde_json::to_string_pretty(&me).unwrap());
    }
    let (input, output) = (std::io::stdin(), std::io::stdout());
    let say = |m: &ToHost| -> std::io::Result<()> { let mut o = output.lock(); serde_json::to_writer(&mut o, m)?; o.write_all(b"\n")?; o.flush() };
    let (mut blocks, mut clips, mut next): (HashMap<u32, Block>, HashMap<u32, bool>, u32) = (HashMap::new(), HashMap::new(), 1);
    #[cfg(windows)]
    let mut on_gpu: HashMap<u32, (min_framelink::d3d12::GpuBlock, min_framelink::d3d12::Mover)> = HashMap::new();
    let mut look = AS_SHOT;
    for line in input.lock().lines() {
        let line = line?;
        let m: ToProvider = match serde_json::from_str(&line) { Ok(m) => m, Err(e) => { say(&ToHost::Error { id: None, message: e.to_string(), fatal: false })?; continue } };
        let refuse = |id: u64, why: &str| say(&ToHost::Error { id: Some(id), message: why.into(), fatal: false });
        match m {
            ToProvider::Hello { version, .. } if version == VERSION => say(&ToHost::Hello { version: VERSION, provider: "pattern".into(), decoders: vec!["pattern".into()], page: PAGE, gpu: if cfg!(windows) { vec!["d3d12".into()] } else { vec![] }, sets: true })?,
            ToProvider::Hello { version, .. } => { say(&ToHost::Error { id: None, message: format!("version {version} is not spoken here"), fatal: true })?; break }
            ToProvider::Open { id, encoding, gamut, .. } => {
                let display = match encoding.as_deref() { None | Some(ENCODING) => false, Some("display") => true, Some(e) => { refuse(id, &format!("no encoding named {e}"))?; continue } };
                let sizes = [1u32, 2, 4, 8].into_iter().map(|s| { let (w, h) = (W.div_ceil(s), H.div_ceil(s)); Size { scale: s, width: w, height: h, bytes: (w as u64 * h as u64 * 8).div_ceil(PAGE) * PAGE } }).collect();
                let (clip, gamut) = (next, if display { "rec709".to_string() } else { gamut.unwrap_or_else(|| "rec2020".into()) });
                next += 1; clips.insert(clip, display);
                say(&ToHost::Clip(ClipFacts { id, clip, width: W, height: H, rate: (24, 1), frames: FRAMES, timecode: "01:00:00:00".into(), timecode_base_frame: 24, drop_frame: false, sound: None, camera: String::new(), metadata: vec![("Pattern".into(), "a ramp and a bar".into())],
                    // (PATTERN_PIXEL_ASPECT=2/1: a clip that says it was shot through an anamorphic lens)
                    pixel_aspect: std::env::var("PATTERN_PIXEL_ASPECT").ok().and_then(|v| { let (n, d) = v.split_once('/')?; Some((n.trim().parse().ok()?, d.trim().parse().ok()?)) }),
                    picture: Picture { format: FORMAT.into(), encoding: if display { "display" } else { ENCODING }.into(), gamut, gamuts: GAMUTS.iter().map(|g| g.to_string()).collect(), encodings: vec![ENCODING.into(), "display".into()], sizes,
                        // (PATTERN_SUGGESTED_SCALE=4: a source that would rather be decoded small)
                        suggested_scale: std::env::var("PATTERN_SUGGESTED_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(0) } }))?
            }
            // a block on the GPU: opened by its name on the adapter the host says it is on
            #[cfg(windows)]
            ToProvider::Attach { id, block, name, slots, slot_bytes, purpose: Purpose::GpuFrames, gpu } => {
                let opened = match gpu { Some(g) if g.api == "d3d12" => min_framelink::d3d12::card(Some(&g.adapter)).and_then(|c| Ok((min_framelink::d3d12::GpuBlock::open(&c.device, &name, slots, slot_bytes)?, min_framelink::d3d12::Mover::new(&c.device)?))), _ => Err(std::io::Error::other("a block on the GPU of a kind not written here")) };
                match opened { Ok(b) => { on_gpu.insert(block, b); say(&ToHost::Attached { id, block })? } Err(e) => refuse(id, &e.to_string())? }
            }
            #[cfg(not(windows))]
            ToProvider::Attach { id, purpose: Purpose::GpuFrames, .. } => refuse(id, "no blocks on the GPU on this system")?,
            ToProvider::Attach { id, block, name, slots, slot_bytes, .. } => match Block::open(&name, slots, slot_bytes as usize) { Ok(b) => { blocks.insert(block, b); say(&ToHost::Attached { id, block })? } Err(e) => refuse(id, &e.to_string())? },
            ToProvider::Detach { id, block } => { blocks.remove(&block); #[cfg(windows)] on_gpu.remove(&block); say(&ToHost::Detached { id, block })? }
            ToProvider::Frame { id, clip, frame, scale, block, slot, .. } => {
                let (w, h) = (W.div_ceil(scale.max(1)), H.div_ceil(scale.max(1)));
                #[cfg(windows)]
                if let (Some(&display), Some((b, mover))) = (clips.get(&clip), on_gpu.get_mut(&block)) {
                    let pitch = gpu_row_bytes(w) as usize;
                    let fits = slot < b.slots() && b.slot_bytes() >= (pitch * h as usize) as u64 && frame < FRAMES && [1, 2, 4, 8].contains(&scale);
                    let mut rows = vec![0u8; pitch * h as usize];
                    let made = fits && { draw(&mut rows, w, h, pitch, frame, display, look); mover.write(b, b.offset(slot), &rows).is_ok() };
                    say(&if made { ToHost::FrameDone { id, result: FrameResult::Made, width: w, height: h, message: String::new() } } else { ToHost::FrameDone { id, result: FrameResult::Failed, width: 0, height: 0, message: "no such slot, frame or size in that block".into() } })?;
                    continue
                }
                let made = match (clips.get(&clip), blocks.get(&block)) {
                    (Some(&display), Some(b)) if slot < b.slots() && b.slot_bytes() >= (w * h * 8) as usize && frame < FRAMES && [1, 2, 4, 8].contains(&scale) => { draw(unsafe { std::slice::from_raw_parts_mut(b.slot(slot), (w * h * 8) as usize) }, w, h, (w * 8) as usize, frame, display, look); true }
                    _ => false,
                };
                say(&if made { ToHost::FrameDone { id, result: FrameResult::Made, width: w, height: h, message: String::new() } } else { ToHost::FrameDone { id, result: FrameResult::Failed, width: 0, height: 0, message: "no such clip, block, slot, frame or size".into() } })?
            }
            ToProvider::Jump { .. } => {}   // (every frame is made as it is asked: nothing waits to be dropped)
            ToProvider::Sound { id, .. } => refuse(id, "the pattern has no sound")?,
            ToProvider::Controls { id, clip } => say(&ToHost::Controls { id, clip, controls: controls(look) })?,
            ToProvider::Set { id, clip, setting, value } => {
                if !clips.contains_key(&clip) { refuse(id, &format!("no clip {clip}"))?; continue }
                match (setting.as_deref(), value) {
                    (None, _) => look = AS_SHOT,
                    (Some("gain"), v) => look.gain = v.map(|v| ((v / 0.05).round() * 0.05).clamp(0.25, 4.0)).unwrap_or(AS_SHOT.gain),
                    (Some("tint"), v) => match v { None => look.tint = AS_SHOT.tint, Some(v) if [0.0, 1.0, 2.0].contains(&v) => look.tint = v, Some(v) => { refuse(id, &format!("tint has no choice {v}"))?; continue } },
                    (Some("bar"), v) => look.bar = v.map(|v| if v != 0.0 { 1.0 } else { 0.0 }).unwrap_or(AS_SHOT.bar),
                    (Some(other), _) => { refuse(id, &format!("no setting named {other}"))?; continue }
                }
                say(&ToHost::Controls { id, clip, controls: controls(look) })?;
                let mut all: Vec<u32> = clips.keys().copied().collect(); all.sort();
                for clip in all { say(&ToHost::SettingsChanged { clip })? }
            }
            ToProvider::ShowSettings { id, .. } => refuse(id, "the pattern has no settings to show")?,
            ToProvider::Close { id, clip } => { clips.remove(&clip); say(&ToHost::Closed { id, clip })? }
            ToProvider::Bye => break,
        }
    }
    Ok(())
}
