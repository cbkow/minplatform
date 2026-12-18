//! The picture: black, the program's frames, black. The frames are copied as they are, or decoded and encoded.
use crate::{card::{Card, Setup}, av::{self, c, ok, Codec, Frame, Packet, Reader, Res}, input::{Facts, Tags}, job::{Sender, Share}};
use ffmpeg_sys_next as ff;
use mt_task::{delivery::{Aim, Codec as Kind, Container, Delivery, ProRes, Speed}, Rate, task::{Lengths, Trim}, way::{Picked, Way}};
use std::ptr;
use ff::AVPixelFormat as P;

/// The encoder for a delivery, open, with the pixel format it takes.
pub struct Encoder { pub codec: Codec, pub format: P, /// the graphics card's frames, where its encoder takes only those
    up: Option<Up>, /// FFmpeg's ProRes, a frame at a time at the finest step that fits
    ladder: Option<Ladder> }
/// Frames on the graphics card for an encoder there (Direct3D 12).
pub struct Up(*mut ff::AVBufferRef);
unsafe impl Send for Up {}
impl Drop for Up { fn drop(&mut self) { unsafe { ff::av_buffer_unref(&mut self.0) } } }
/// FFmpeg's ProRes encoder made to spend its bits as Apple's does. Its own way of holding a size shares the bits out slice
/// by slice and was 8 dB below Apple's at the same size (2026-12-17: 42.8 against 50.8 dB on light noise); at a FIXED step
/// it is Apple's equal. So each frame is encoded at the finest step whose frame is no larger than Apple's largest for the
/// type - measured there, in bits a pixel - beginning at the step of the frame before. A plain picture takes one encode at
/// the finest step, a hard one two: its step, and the finer one that proves too large.
struct Ladder { jobs: Option<crossbeam_channel::Sender<(u64, Frame)>>, done: crossbeam_channel::Receiver<(u64, Res<Packet>)>, workers: Vec<std::thread::JoinHandle<()>>, sent: u64, next: u64, held: std::collections::BTreeMap<u64, Packet>, room: usize, closing: bool }
/// Apple's largest frame, in bits a pixel (measured on noise, 1080p and UHD alike; 1280 x 720 and below get a fifth more).
fn largest(profile: ProRes, (w, h): (u32, u32)) -> usize { let b = match profile { ProRes::Proxy => 0.755, ProRes::Lt => 1.694, ProRes::Standard => 2.18, ProRes::Hq => 3.647, ProRes::P4444 => 5.46, ProRes::P4444Xq => 8.177 }; let n = w as f64 * h as f64; (n * b * if n <= 1280.0 * 720.0 { 1.2 } else { 1.0 } / 8.0) as usize }
/// One frame at the finest step that fits `most`, beginning at the step another frame ended on. Every frame of ProRes stands
/// alone, so each of the threads has encoders of its own, one for a step, opened when it is first needed.
fn climb(more: &mut std::collections::HashMap<u8, Codec>, open_at: &dyn Fn(u8) -> Res<Codec>, last: &std::sync::atomic::AtomicU8, most: usize, f: &Frame) -> Res<Packet> {
    use std::sync::atomic::Ordering::Relaxed; let (mut q, mut failed, mut best): (u8, u8, Option<(u8, Packet)>) = (last.load(Relaxed).max(1), 0, None);
    loop {
        if !more.contains_key(&q) { more.insert(q, open_at(q)?); } let c = more.get_mut(&q).expect("put there");
        c.send(Some(f))?; let mut p = c.packet()?.ok_or("The encoder gave no frame.")?; let n = p.raw().size as usize;
        if n <= most {
            // how much larger the next finer step is, at the least: no use trying it when this one is that close
            let grows = match q { 2 => 0.35, 3 => 0.22, 4 => 0.16, 5 => 0.11, q => 0.6 / q as f64 };
            best = Some((q, p)); if q == 1 || failed == q - 1 || n as f64 * (1.0 + grows) > most as f64 { break } q -= 1;
        } else {
            failed = failed.max(q); if best.is_some() { break } if q >= 64 { best = Some((q, p)); break }
            q = (if n > most * 3 / 2 { (q as f64 * n as f64 / most as f64).ceil() as u8 } else { q + 1 }).clamp(q + 1, 64);
        }
    }
    let (q, p) = best.expect("the loop ends with one"); last.store(q, Relaxed); Ok(p)
}
impl Ladder {
    fn new(format: P, d: &Delivery, size: (u32, u32), rate: Rate, tags: Tags, most: usize) -> Ladder {
        let n = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 16); let (jobs, work) = crossbeam_channel::bounded::<(u64, Frame)>(n * 2); let (tell, done) = crossbeam_channel::unbounded(); let last = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(1));
        let workers = (0..n).map(|_| { let (work, tell, last, d) = (work.clone(), tell.clone(), last.clone(), d.clone()); std::thread::spawn(move || {
            let mut more = std::collections::HashMap::new(); let open_at = |q: u8| open("prores_ks", format, &d, size, rate, tags, None, Some(q)).map(|o| o.0);
            for (i, f) in work { if tell.send((i, climb(&mut more, &open_at, &last, most, &f))).is_err() { return } } }) }).collect();
        Ladder { jobs: Some(jobs), done, workers, sent: 0, next: 0, held: Default::default(), room: n * 3, closing: false }
    }
    fn take(&mut self) -> Res<()> { let (i, r) = self.done.recv().map_err(|_| "The encoder's threads ended unexpectedly.".to_string())?; self.held.insert(i, r?); Ok(()) }
    fn send(&mut self, f: &Frame) -> Res<()> {
        let c = Frame(unsafe { ff::av_frame_clone(f.0) }); if c.0.is_null() { return Err("No memory for a picture.".into()) }
        self.jobs.as_ref().ok_or("The encoder has ended.")?.send((self.sent, c)).map_err(|_| "The encoder's threads ended unexpectedly.".to_string())?; self.sent += 1;
        while (self.sent - self.next) as usize > self.room + self.held.len() { self.take()?; } Ok(())
    }
    /// The next frame in order, if it is done; once `closing`, it is waited for.
    fn packet(&mut self) -> Res<Option<Packet>> {
        loop {
            if let Some(p) = self.held.remove(&self.next) { self.next += 1; return Ok(Some(p)) } if self.next == self.sent { return Ok(None) }
            if self.closing { self.take()?; } else { match self.done.try_recv() { Ok((i, r)) => { self.held.insert(i, r?); } Err(_) => return Ok(None) } }
        }
    }
}
impl Drop for Ladder { fn drop(&mut self) { self.jobs = None; while self.done.recv().is_ok() {} for w in self.workers.drain(..) { let _ = w.join(); } } }
impl Encoder {
    /// The next packet the encoder has finished.
    pub fn packet(&mut self) -> Res<Option<Packet>> { match &mut self.ladder { Some(l) => l.packet(), None => self.codec.packet() } }
    /// No more frames: what is still being made is waited for by `packet`.
    pub fn finish(&mut self) -> Res<()> { match &mut self.ladder { Some(l) => { l.closing = true; Ok(()) } None => self.codec.send(None) } }
    /// A frame for the encoder; one in memory is handed to the graphics card first where the encoder is there.
    pub fn send(&mut self, f: &Frame) -> Res<()> {
        if let Some(l) = &mut self.ladder { return l.send(f) }
        let Some(u) = &self.up else { return self.codec.send(Some(f)) };
        unsafe { let h = Frame::new(); ok(ff::av_hwframe_get_buffer(u.0, h.0, 0), "The graphics card gave no room for a picture")?; ok(ff::av_hwframe_transfer_data(h.0, f.0, 0), "The picture could not be handed to the graphics card")?; ok(ff::av_frame_copy_props(h.0, f.0), "The picture could not be handed to the graphics card")?; self.codec.send(Some(&h)) }
    }
}
/// The computer's own encoder for H.264 or HEVC, if this build knows one for this system.
fn own(hevc: bool) -> Option<(&'static str, P)> { let f = if hevc { P::AV_PIX_FMT_P010LE } else { P::AV_PIX_FMT_NV12 }; if cfg!(target_os = "macos") { Some((if hevc { "hevc_videotoolbox" } else { "h264_videotoolbox" }, f)) } else if cfg!(windows) { Some((if hevc { "hevc_d3d12va" } else { "h264_d3d12va" }, f)) } else { None } }
fn is_own(name: &str) -> bool { name.ends_with("_videotoolbox") && name != "prores_videotoolbox" || name.ends_with("_d3d12va") }
/// Which of H.264 and HEVC this computer encodes itself: each is started once, on nothing.
pub fn faster() -> (bool, bool) {
    let t = Tags { primaries: ff::AVColorPrimaries::AVCOL_PRI_BT709, transfer: ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709, matrix: ff::AVColorSpace::AVCOL_SPC_BT709, range: ff::AVColorRange::AVCOL_RANGE_MPEG, chroma: ff::AVChromaLocation::AVCHROMA_LOC_LEFT };
    let can = |hevc: bool| { let d = Delivery { faster: true, ..Delivery::new("try", if hevc { Kind::Hevc { aim: FIRST, speed: Speed::Medium } } else { Kind::H264 { aim: FIRST, speed: Speed::Medium } }) }; encoder(&d, (1920, 1080), Rate::new(25, 1), t, false).is_ok_and(|e| is_own(&e.codec.name())) }; (can(false), can(true))
}

fn speed(s: Speed) -> &'static str { match s { Speed::Faster => "faster", Speed::Fast => "fast", Speed::Medium => "medium", Speed::Slow => "slow", Speed::Slower => "slower" } }

/// One of two passes over the same program: the first writes down how hard each frame is, the second spends its bits by that.
pub struct Pass { pub second: bool, pub notes: std::path::PathBuf }
pub fn encoder(d: &Delivery, size: (u32, u32), rate: Rate, tags: Tags, alpha: bool) -> Res<Encoder> { encoder_of(d, size, rate, tags, alpha, None) }
pub fn encoder_of(d: &Delivery, (width, height): (u32, u32), rate: Rate, tags: Tags, alpha: bool, pass: Option<&Pass>) -> Res<Encoder> {
    let mut last = String::new(); let named = match d.pixels() { Some(p) => { let f = unsafe { ff::av_get_pix_fmt(c(&p).as_ptr()) }; if f == P::AV_PIX_FMT_NONE { return Err(format!("\u{201c}{p}\u{201d} is not a pixel format.")) } Some(f) } None => None };
    let tries: Vec<(&str, P)> = match &d.encode {
        // the computer's own first where it was asked for; the other when it will not start
        Kind::H264 { .. } => own(false).filter(|_| d.is_faster() && named.is_none()).into_iter().chain([("libx264", named.unwrap_or(P::AV_PIX_FMT_YUV420P))]).collect(),
        Kind::Hevc { .. } if alpha && d.is_hevc_alpha() => { if !cfg!(target_os = "macos") { return Err("HEVC with alpha can only be made on a Mac for now. ProRes 4444 keeps alpha here.".into()) } vec![("hevc_videotoolbox", P::AV_PIX_FMT_AYUV)] }
        Kind::Hevc { .. } => own(true).filter(|_| d.is_faster() && named.is_none()).into_iter().chain([("libx265", named.unwrap_or(P::AV_PIX_FMT_YUV420P10LE))]).collect(),
        Kind::Other { encoder, .. } => vec![(encoder.as_str(), named.unwrap_or(P::AV_PIX_FMT_YUV420P))],
        Kind::Command { .. } => return Err("A command has no encoder of ours.".into()),
        Kind::Prores { profile } => {
            let four = matches!(profile, ProRes::P4444 | ProRes::P4444Xq);
            let ks = ("prores_ks", if !four { P::AV_PIX_FMT_YUV422P10LE } else if alpha { P::AV_PIX_FMT_YUVA444P10LE } else { P::AV_PIX_FMT_YUV444P10LE });
            // Apple's own where there is one; the other when it will not start
            if cfg!(target_os = "macos") && std::env::var_os("MT_PRORES_KS").is_none() { vec![("prores_videotoolbox", if !four { P::AV_PIX_FMT_P210LE } else if alpha { P::AV_PIX_FMT_AYUV64LE } else { P::AV_PIX_FMT_P416LE }), ks] } else { vec![ks] }
        }
    };
    for (name, format) in tries {
        // FFmpeg's ProRes by our own choice of step, unless the person set its options, or there is alpha (Apple's frames with alpha have no such limit)
        let stepped = match &d.encode { Kind::Prores { profile } if name == "prores_ks" && d.options.is_empty() && !alpha => Some(*profile), _ => None };
        match open(name, format, d, (width, height), rate, tags, pass, stepped.map(|_| 1)) { Ok((codec, up)) => return Ok(Encoder { codec, format, up, ladder: stepped.map(|p| Ladder::new(format, d, (width, height), rate, tags, largest(p, (width, height)))) }), Err(e) => { log::info!("{name}: {e}"); last = e; } }
    }
    Err(last)
}
/// The look a file under a size begins with: if that fits, it stays.
pub const FIRST: Aim = Aim::Quality(18);
/// Would these settings start an encoder? Asked while they are typed: nothing is encoded. Its name, or why not.
pub fn try_encoder(d: &Delivery) -> Res<String> {
    d.check()?; if let Kind::Command { .. } = d.encode { return crate::command::program().map(|_| "FFmpeg".into()).ok_or("FFmpeg's program was not found beside the application.".into()) }
    let size = match d.size { mt_task::delivery::Size::Fixed { width, height } => (width, height), _ => (1920, 1080) }; let t = Tags { primaries: ff::AVColorPrimaries::AVCOL_PRI_BT709, transfer: ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709, matrix: ff::AVColorSpace::AVCOL_SPC_BT709, range: ff::AVColorRange::AVCOL_RANGE_MPEG, chroma: ff::AVChromaLocation::AVCHROMA_LOC_LEFT };
    encoder(d, size, Rate::new(25, 1), t, false).map(|e| e.codec.name())
}
fn open(name: &str, format: P, d: &Delivery, (width, height): (u32, u32), rate: Rate, t: Tags, pass: Option<&Pass>, step: Option<u8>) -> Res<(Codec, Option<Up>)> {
    let mut e = Codec::encoder(name)?; if unsafe { (*(*e.0).codec).type_ } != ff::AVMediaType::AVMEDIA_TYPE_VIDEO { return Err(format!("{name} does not encode pictures.")) } let r = e.raw();
    r.width = width as i32; r.height = height as i32; r.pix_fmt = format; r.sample_aspect_ratio = ff::AVRational { num: 1, den: 1 };
    r.time_base = ff::AVRational { num: rate.den as i32, den: rate.num as i32 }; r.framerate = ff::AVRational { num: rate.num as i32, den: rate.den as i32 };
    r.color_primaries = t.primaries; r.color_trc = t.transfer; r.colorspace = t.matrix; r.color_range = t.range; r.chroma_sample_location = t.chroma;
    r.flags |= ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32; r.thread_count = 0;
    // a size is reached by `job::within`; asked for alone (a try), it is a quality
    let plain = if d.at_most().is_some() { Some(d.aimed(FIRST)) } else { None }; let d = plain.as_ref().unwrap_or(d);
    let apple = is_own(name); let mut up = None; let notes = match pass.filter(|_| !apple) { None => None, Some(p) => { let n = p.notes.to_string_lossy().into_owned(); e.raw().flags |= if p.second { ff::AV_CODEC_FLAG_PASS2 } else { ff::AV_CODEC_FLAG_PASS1 } as i32; if name == "libx264" { e.set("stats", &n)?; e.set("fastfirstpass", "0")?; None } else { Some(format!("pass={}:slow-firstpass=1:stats='{n}'", if p.second { 2 } else { 1 })) } } };
    let aimed = |e: &mut Codec, aim: &Aim, s: Speed| -> Res<()> { e.set("preset", speed(s))?; match aim { Aim::Size(_) => Ok(()), Aim::Quality(q) => e.set("crf", &q.to_string()), Aim::Bitrate { average, .. } if pass.is_some() => { e.raw().bit_rate = *average as i64 * 1000; Ok(()) } Aim::Bitrate { average, max } => { let r = e.raw(); r.bit_rate = *average as i64 * 1000; r.rc_max_rate = *max as i64 * 1000; r.rc_buffer_size = (*max as i64 * 2000).min(i32::MAX as i64) as i32; Ok(()) } } };
    match &d.encode {
        // Direct3D 12: the encoder takes frames that are on the graphics card, and no B-frames (with them it did not start here)
        Kind::H264 { aim, .. } | Kind::Hevc { aim, .. } if name.ends_with("_d3d12va") => unsafe {
            let mut dev = ptr::null_mut(); ok(ff::av_hwdevice_ctx_create(&mut dev, ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D12VA, ptr::null(), ptr::null_mut(), 0), "The graphics card's encoder did not start")?;
            let mut fr = ff::av_hwframe_ctx_alloc(dev); ff::av_buffer_unref(&mut dev); if fr.is_null() { return Err("The graphics card gave no room for pictures.".into()) }
            let c = (*fr).data as *mut ff::AVHWFramesContext; (*c).format = P::AV_PIX_FMT_D3D12; (*c).sw_format = format; (*c).width = width as i32; (*c).height = height as i32;
            if let Err(w) = ok(ff::av_hwframe_ctx_init(fr), "The graphics card's encoder did not start") { ff::av_buffer_unref(&mut fr); return Err(w) }
            let r = e.raw(); r.hw_frames_ctx = ff::av_buffer_ref(fr); r.pix_fmt = P::AV_PIX_FMT_D3D12; r.max_b_frames = 0; r.gop_size = (rate.as_f64().round() as i32 * 2).max(12); up = Some(Up(fr));
            match aim { Aim::Size(_) => {} Aim::Quality(q) => { e.set("rc_mode", "CQP")?; e.set("qp", &card_quality(*q, matches!(d.encode, Kind::Hevc { .. })).to_string())?; } Aim::Bitrate { average, max } => { e.set("rc_mode", "VBR")?; let r = e.raw(); r.bit_rate = *average as i64 * 1000; r.rc_max_rate = *max as i64 * 1000; r.rc_buffer_size = (*max as i64 * 2000).min(i32::MAX as i64) as i32; } }
            if matches!(d.encode, Kind::Hevc { .. }) && matches!(d.container(), Container::Mov | Container::Mp4) { e.raw().codec_tag = u32::from_le_bytes(*b"hvc1"); }
        },
        // Apple's, for speed: on the media hardware or not at all
        Kind::H264 { aim, .. } | Kind::Hevc { aim, .. } if name.ends_with("_videotoolbox") && !d.is_hevc_alpha() => {
            if name == "h264_videotoolbox" { e.set("profile", "high")?; } else if matches!(d.container(), Container::Mov | Container::Mp4) { e.raw().codec_tag = u32::from_le_bytes(*b"hvc1"); }
            match aim { Aim::Size(_) => {} Aim::Quality(q) => { let r = e.raw(); r.flags |= ff::AV_CODEC_FLAG_QSCALE as i32; r.global_quality = ((if name == "h264_videotoolbox" { apple_quality(*q) } else { apple_quality(*q) - 16.0 }).max(5.0) * ff::FF_QP2LAMBDA as f64) as i32; } Aim::Bitrate { average, max } => { let r = e.raw(); r.bit_rate = *average as i64 * 1000; r.rc_max_rate = *max as i64 * 1000; } }
        }
        Kind::H264 { aim, speed: s } => aimed(&mut e, aim, *s)?,
        // x265 writes alpha too, but Apple's decoders read it wrong; Apple's own encoder is right, with the colours multiplied
        // by the alpha (`premultiply`), which is how it labels the file
        Kind::Hevc { aim, .. } if name == "hevc_videotoolbox" => { e.set("alpha_quality", "1")?; e.set("allow_sw", "1")?; e.raw().codec_tag = u32::from_le_bytes(*b"hvc1"); match aim { Aim::Size(_) => {} Aim::Quality(q) => { let r = e.raw(); r.flags |= ff::AV_CODEC_FLAG_QSCALE as i32; r.global_quality = (apple_quality(*q) * ff::FF_QP2LAMBDA as f64) as i32; } Aim::Bitrate { average, max } => { let r = e.raw(); r.bit_rate = *average as i64 * 1000; r.rc_max_rate = *max as i64 * 1000; } } }
        Kind::Hevc { aim, speed: s } => { aimed(&mut e, aim, *s)?; if !d.options.contains("x265-params") { e.set("x265-params", &format!("log-level=error{}", notes.as_ref().map_or(String::new(), |n| format!(":{n}"))))?; } if matches!(d.container(), Container::Mov | Container::Mp4) { e.raw().codec_tag = u32::from_le_bytes(*b"hvc1"); } }
        Kind::Prores { profile } => {
            let n = match profile { ProRes::Proxy => "proxy", ProRes::Lt => "lt", ProRes::Standard => "standard", ProRes::Hq => "hq", ProRes::P4444 => "4444", ProRes::P4444Xq => if name == "prores_ks" { "4444xq" } else { "xq" } };
            e.set("profile", n)?; if name == "prores_ks" { e.set("vendor", "apl0")?; } else { e.set("allow_sw", "1")?; }
            // one frame in, one frame out: the frame is judged by its size before the next is given
            if let Some(q) = step { let r = e.raw(); r.flags |= ff::AV_CODEC_FLAG_QSCALE as i32; r.global_quality = q as i32 * ff::FF_QP2LAMBDA as i32; r.thread_count = 1; }
        }
        _ => {}
    }
    // the person's own come last: they win
    for (k, v) in mt_task::options::parse(&d.options)? { if k == "pix_fmt" { continue } if k == "tag" || k == "vtag" { let b: [u8; 4] = v.as_bytes().try_into().map_err(|_| "A tag has four letters.".to_string())?; e.raw().codec_tag = u32::from_le_bytes(b); continue } if let Some(n) = notes.as_ref().filter(|_| k == "x265-params") { e.option(&k, &format!("{v}:{n}"))?; continue } e.option(&k, &v)?; }
    e.open().map_err(|w| if d.options.is_empty() { w } else { format!("{w} Look at the encoder's options.") })?; Ok((e, up))
}

/// x264's and x265's numbers as the graphics card's fixed step, for about the same size and look: H.264 one more, 10-bit
/// HEVC sixteen more (measured on an RTX 4090 with two drawn clips, 2026-12-17; another card may differ).
fn card_quality(crf: u8, hevc: bool) -> u8 { (crf as i32 + if hevc { 16 } else { 1 }).clamp(1, 51) as u8 }
/// (Its 10-bit HEVC without alpha takes 16 less for x265's look and size, its H.264 the same number: measured on two drawn clips, 2026-12-17.)
/// x265's numbers on Apple's scale, where more is better: about the same look on drawn and on noisy pictures (measured 2026-12-17).
fn apple_quality(crf: u8) -> f64 { (118.0 - 2.15 * crf as f64).clamp(5.0, 100.0).round() }
/// Colours times alpha, in an 8-bit 4:4:4 picture of legal range.
fn premultiply(f: &mut Frame) { let r = f.raw(); let (w, h) = (r.width as usize, r.height as usize); unsafe { for y in 0..h { let row = |i: usize| std::slice::from_raw_parts_mut(r.data[i].add(y * r.linesize[i] as usize), w); let (l, u, v, a) = (row(0), row(1), row(2), row(3)); for x in 0..w { let k = a[x] as i32; if k == 255 { continue } let m = |c: u8, zero: i32| { let d = (c as i32 - zero) * k; (zero + (d + if d < 0 { -127 } else { 127 }) / 255) as u8 }; l[x] = m(l[x], 16); u[x] = m(u[x], 128); v[x] = m(v[x], 128); } } } }

/// Black as the format has it: luma at its lowest legal value, colour in the middle, alpha solid.
pub fn black(format: P, w: i32, h: i32, t: Tags) -> Res<Frame> { unsafe {
    let mut f = Frame::picture(format, w, h)?; let d = &*ff::av_pix_fmt_desc_get(format); let full = t.range == ff::AVColorRange::AVCOL_RANGE_JPEG;
    let alpha = d.flags & ff::AV_PIX_FMT_FLAG_ALPHA as u64 != 0; let rgb = d.flags & ff::AV_PIX_FMT_FLAG_RGB as u64 != 0; let n = d.nb_components as usize;
    for i in 0..n {
        let c = &d.comp[i]; let bits = c.depth as u32; let is_alpha = alpha && i == n - 1; let chroma = !rgb && !is_alpha && (i == 1 || i == 2);
        let v: u32 = if is_alpha { (1 << bits) - 1 } else if chroma { 1 << (bits - 1) } else if full || rgb { 0 } else { 16 << (bits - 8) };
        let (cw, ch) = if i == 1 || i == 2 { (-((-w) >> d.log2_chroma_w), -((-h) >> d.log2_chroma_h)) } else { (w, h) };
        let base = f.raw().data[c.plane as usize]; let line = f.raw().linesize[c.plane as usize] as isize;
        for y in 0..ch as isize { let row = base.offset(y * line + c.offset as isize); for x in 0..cw as isize { let at = row.offset(x * c.step as isize); if bits > 8 { (at as *mut u16).write_unaligned(((v << c.shift) as u16).to_le()) } else { *at = v as u8 } } }
    }
    paint_tags(&mut f, t); Ok(f)
} }
pub fn paint_tags(f: &mut Frame, t: Tags) { let r = f.raw(); r.color_primaries = t.primaries; r.color_trc = t.transfer; r.colorspace = t.matrix; r.color_range = t.range; r.chroma_location = t.chroma; r.sample_aspect_ratio = ff::AVRational { num: 1, den: 1 }; }

/// From the decoder's layout to the encoder's: depth and chroma only, at the same size.
struct Convert { ctx: *mut ff::SwsContext, from: P, to: P }
impl Convert {
    fn run(&mut self, f: Frame, t: Tags) -> Res<Frame> { unsafe {
        let mut f = f; let (w, h) = (f.raw().width, f.raw().height); let from = std::mem::transmute::<i32, P>(f.raw().format);
        if from == self.to { return Ok(f) }
        if self.ctx.is_null() || self.from != from { ff::sws_freeContext(self.ctx); self.from = from; self.ctx = ff::sws_getContext(w, h, from, w, h, self.to, (ff::SwsFlags::SWS_BICUBIC as u32 | ff::SwsFlags::SWS_ACCURATE_RND as u32 | ff::SwsFlags::SWS_FULL_CHR_H_INT as u32) as i32, ptr::null_mut(), ptr::null_mut(), ptr::null()); }
        if self.ctx.is_null() { return Err("The picture's format cannot be converted.".into()) }
        let mut o = Frame::picture(self.to, w, h)?; let (src, ls) = (f.raw().data, f.raw().linesize); let (dst, ld) = (o.raw().data, o.raw().linesize);
        ok(ff::sws_scale(self.ctx, src.as_ptr() as *const *const u8, ls.as_ptr(), 0, h, dst.as_ptr() as *const *mut u8, ld.as_ptr()), "The picture could not be converted")?;
        paint_tags(&mut o, t); Ok(o)
    } }
}
impl Drop for Convert { fn drop(&mut self) { unsafe { ff::sws_freeContext(self.ctx) } } }

/// Is this a whole ProRes frame: its name, its header, and for each of its pictures a table of slices that fits inside it?
/// A copy decodes nothing; this much is read of every frame it takes. Damage inside a slice is not seen.
fn whole_prores(b: &[u8]) -> bool {
    let u16_at = |i: usize| b.get(i..i + 2).map(|v| u16::from_be_bytes([v[0], v[1]]) as usize); let u32_at = |i: usize| b.get(i..i + 4).map(|v| u32::from_be_bytes([v[0], v[1], v[2], v[3]]) as usize);
    let look = || -> Option<bool> {
        let size = u32_at(0)?; if b.get(4..8)? != b"icpf" || size > b.len() { return Some(false) } let head = u16_at(8)?; if head < 20 { return Some(false) }
        let pictures = if (b.get(20)? >> 2) & 3 == 0 { 1 } else { 2 }; let mut p = 8 + head;
        for _ in 0..pictures {
            let (ph, ps, n) = ((*b.get(p)? >> 3) as usize, u32_at(p + 1)?, u16_at(p + 5)?); if ph < 8 || n == 0 || p + ps > size { return Some(false) }
            let mut sum = ph + 2 * n; for i in 0..n { let s = u16_at(p + ph + 2 * i)?; if s == 0 { return Some(false) } sum += s; } if sum > ps { return Some(false) } p += ps;
        }
        Some(true)
    };
    look().unwrap_or(false)
}

pub struct Work<'a> { pub path: &'a str, pub facts: &'a Facts, pub trim: Trim, pub lengths: Lengths, pub picked: &'a Picked, /// the output's
    pub tags: Tags, pub dither: bool, pub color: Option<&'a mt_task::task::Look> }

impl Work<'_> {
    /// Every packet of the output's picture, in the order it is written.
    pub fn run(&self, enc: Option<Encoder>, out: &Sender, share: &Share) -> Res<()> {
        let mut reader = Reader::open(self.path)?; reader.only(&[self.facts.video]);
        if self.trim.first > 0 { reader.seek(self.facts.video, self.facts.time(self.trim.first))?; }
        match self.picked.way { Way::Copy => self.copy(reader, enc, out, share), _ => self.encode(reader, enc.ok_or("No encoder.")?, out, share) }
    }
    fn missing(&self, n: i64) -> String { format!("Frame {n} of the file is missing or damaged.") }

    fn copy(&self, mut reader: Reader, enc: Option<Encoder>, out: &Sender, share: &Share) -> Res<()> {
        let l = self.lengths; let mut at = 0i64;
        let mut put = |mut p: Packet| -> Res<()> { let r = p.raw(); r.pts = at; r.dts = at; r.duration = 1; r.flags |= ff::AV_PKT_FLAG_KEY as i32; at += 1; share.count(); out.picture(p, at - 1) };
        // every frame of this format stands alone: one black frame is encoded, and repeated
        let black = match enc { Some(e) if l.head + l.tail > 0 => Some(self.one_black(e)?), _ => None };
        for _ in 0..l.head { put(black.as_ref().ok_or("No black.")?.again())?; }
        let mut want = self.trim.first;
        while want < self.trim.end {
            let Some(mut p) = reader.next()? else { return Err(self.missing(want)) };
            let r = p.raw(); if r.stream_index != self.facts.video as i32 || r.flags & ff::AV_PKT_FLAG_DISCARD != 0 { continue }
            let n = self.facts.number(if r.pts != ff::AV_NOPTS_VALUE { r.pts } else { r.dts }); if n < self.trim.first { continue }
            if n != want || r.size == 0 || r.flags & ff::AV_PKT_FLAG_CORRUPT as i32 != 0 { return Err(self.missing(want)) }
            if !whole_prores(unsafe { std::slice::from_raw_parts(r.data, r.size as usize) }) { return Err(self.missing(want)) }
            unsafe { ff::av_packet_free_side_data(p.0) }; put(p)?; want += 1;
        }
        for _ in 0..l.tail { put(black.as_ref().ok_or("No black.")?.again())?; }
        Ok(())
    }
    fn one_black(&self, mut e: Encoder) -> Res<Packet> {
        let mut f = black(e.format, self.picked.width as i32, self.picked.height as i32, self.tags)?; f.raw().pts = 0;
        e.send(&f)?; e.finish()?; e.packet()?.ok_or("The encoder made no black frame.".into())
    }

    fn encode(&self, mut reader: Reader, mut e: Encoder, out: &Sender, share: &Share) -> Res<()> {
        let l = self.lengths; let mut at = 0i64;
        let mut put = |e: &mut Encoder, f: &mut Frame| -> Res<()> { let r = f.raw(); r.pts = at; r.duration = 1;
            // program and black each begin with a whole picture, so that nothing of the one is left in the other
            r.pict_type = if at == l.head || at == l.head + l.program { ff::AVPictureType::AV_PICTURE_TYPE_I } else { ff::AVPictureType::AV_PICTURE_TYPE_NONE }; r.flags &= !(ff::AV_FRAME_FLAG_KEY as i32); at += 1; e.send(f)?; share.count(); Self::drain(e, out) };
        let mut dark = if l.head + l.tail > 0 { Some(black(e.format, self.picked.width as i32, self.picked.height as i32, self.tags)?) } else { None };
        for _ in 0..l.head { put(&mut e, dark.as_mut().unwrap())?; }
        let dec = Codec::decoder(reader.stream(self.facts.video))?;
        let mut conv = Convert { ctx: ptr::null_mut(), from: P::AV_PIX_FMT_NONE, to: e.format };
        let mut card: Option<Card> = None; let seen = self.facts.source.picture;
        let (mut want, mut ended) = (self.trim.first, false);
        while want < self.trim.end {
            let mut f = Frame::new();
            match unsafe { ff::avcodec_receive_frame(dec.0, f.0) } {
                r if r == av::AGAIN => {
                    if ended { return Err(self.missing(want)) }
                    match reader.next()? {
                        Some(mut p) => { if p.raw().stream_index == self.facts.video as i32 { let r = unsafe { ff::avcodec_send_packet(dec.0, p.0) }; if r < 0 { log::warn!("{}: {}", self.path, av::text(r)); } } }
                        None => { ended = true; unsafe { ff::avcodec_send_packet(dec.0, ptr::null()) }; }
                    }
                    continue
                }
                r if r == ff::AVERROR_EOF => return Err(self.missing(want)),
                // the frame itself is found missing below, if it is one of ours
                r if r < 0 => { log::warn!("{}: {}", self.path, av::text(r)); continue }
                _ => {}
            }
            let r = f.raw(); let n = self.facts.number(r.best_effort_timestamp); if n < self.trim.first { continue }
            if n != want || r.decode_error_flags != 0 || r.flags & ff::AV_FRAME_FLAG_CORRUPT as i32 != 0 || (r.width as u32, r.height as u32) != (seen.width, seen.height) { return Err(self.missing(want)) }
            want += 1;
            let f = if self.picked.way == Way::Card {
                if card.is_none() { let format = unsafe { std::mem::transmute::<i32, P>(f.raw().format) }; card = Some(Card::new(format, &Setup { picture: seen, tags: self.facts.tags, picked: self.picked, encoder: e.format, dither: self.dither && self.picked.to_8_bits, color: self.color })?); }
                match card.as_mut().unwrap().push(&mut f)? { Some(mut f) => { if e.format == P::AV_PIX_FMT_AYUV { premultiply(&mut f); } f } None => continue }
            } else { paint_tags(&mut f, self.tags); f };
            put(&mut e, &mut conv.run(f, self.tags)?)?;
        }
        if let Some(mut c) = card { while let Some(mut f) = c.pull()? { if e.format == P::AV_PIX_FMT_AYUV { premultiply(&mut f); } put(&mut e, &mut conv.run(f, self.tags)?)?; } }
        for _ in 0..l.tail { put(&mut e, dark.as_mut().unwrap())?; }
        e.finish()?; Self::drain(&mut e, out)
    }
    fn drain(e: &mut Encoder, out: &Sender) -> Res<()> { while let Some(mut p) = e.packet()? { let d = p.raw().dts; out.picture(p, d)?; } Ok(()) }
}

/// The output's picture stream: the source's own description for a copy, else the encoder's.
pub fn describe(st: *mut ff::AVStream, f: &Facts, path: &str, way: Way, enc: Option<&Encoder>, timecode: Option<&str>) -> Res<()> { unsafe {
    let rate = f.source.rate; let s = &mut *st;
    if way == Way::Copy { let r = Reader::open(path)?; ok(ff::avcodec_parameters_copy(s.codecpar, (*r.stream(f.video)).codecpar), "The output could not be set up")?; }
    else { let e = enc.ok_or("No encoder.")?; ok(ff::avcodec_parameters_from_context(s.codecpar, e.codec.0), "The output could not be set up")?; }
    s.time_base = ff::AVRational { num: rate.den as i32, den: rate.num as i32 }; s.avg_frame_rate = ff::AVRational { num: rate.num as i32, den: rate.den as i32 }; s.r_frame_rate = s.avg_frame_rate; s.sample_aspect_ratio = ff::AVRational { num: 1, den: 1 };
    if let Some(t) = timecode { ff::av_dict_set(&mut s.metadata, c"timecode".as_ptr(), c(t).as_ptr(), 0); }
    Ok(())
} }
