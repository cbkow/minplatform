//! The sound: silence, the program's samples, silence, cut to the sample. Kept uncompressed it is the same samples, bit for
//! bit. Sound that ends before the picture is followed by silence.
use crate::{av::{self, ok, Codec, Frame, Packet, Reader, Res}, input::{Facts, Sound}, job::Sender};
use ffmpeg_sys_next as ff;
use mt_task::{sound::{Channel, Plan, MIX_LEVEL}, task::{Lengths, Trim}, Rate};
use ff::AVSampleFormat as S;

/// One track of the output. Each of its channels is a sum of source channels.
pub struct Out { pub codec: Codec, rate: i32, from: Vec<Vec<(Channel, f32)>>, /// one source channel each, at full level: the bits are passed on
    plain: bool, aac: bool, pending: Vec<Vec<f32>>, next: i64, gain: f32, /// packets that wait to be handed on
    made: Vec<Packet> }

/// `kbps`: the bitrate of sound that is compressed, all its channels; none = 160 for each.
pub fn outputs(plan: &Plan, f: &Facts, kbps: Option<u32>) -> Res<Vec<Out>> {
    let whole = |c: Channel| vec![(c, 1.0)];
    Ok(match plan {
        Plan::None => vec![],
        Plan::Tracks { aac } => (0..f.tracks.len()).map(|t| out(f, (0..f.tracks[t].channels.len()).map(|c| whole(Channel { track: t, channel: c })).collect(), Some(t), *aac, kbps)).collect::<Res<_>>()?,
        Plan::Stereo { left, right, aac } => vec![out(f, vec![whole(*left), whole(*right)], None, *aac, kbps)?],
        Plan::Mix { from: [l, r, c, ls, rs], aac } => vec![out(f, vec![vec![(*l, 1.0), (*c, MIX_LEVEL), (*ls, MIX_LEVEL)], vec![(*r, 1.0), (*c, MIX_LEVEL), (*rs, MIX_LEVEL)]], None, *aac, kbps)?],
        Plan::Pick { .. } => return Err("This file does not say which two channels are its stereo. Pick them first.".into()),
        Plan::No(why) => return Err((*why).into()),
    })
}
fn out(f: &Facts, from: Vec<Vec<(Channel, f32)>>, layout_of: Option<usize>, aac: bool, kbps: Option<u32>) -> Res<Out> {
    let used: Vec<&Sound> = from.iter().flatten().map(|(c, _)| &f.sounds[c.track]).collect(); let rate = used[0].rate;
    if used.iter().any(|s| s.rate != rate) { return Err("The channels to be joined have different sample rates.".into()) }
    let plain = from.iter().all(|c| c.len() == 1); let (bits, float) = (used.iter().map(|s| s.bits).max().unwrap(), plain && used.iter().all(|s| s.float));
    let (name, fmt) = if aac { ("aac", S::AV_SAMPLE_FMT_FLTP) } else if float { ("pcm_f32le", S::AV_SAMPLE_FMT_FLT) } else if !plain || (17..=24).contains(&bits) { ("pcm_s24le", S::AV_SAMPLE_FMT_S32) } else if bits <= 16 { ("pcm_s16le", S::AV_SAMPLE_FMT_S16) } else { ("pcm_s32le", S::AV_SAMPLE_FMT_S32) };
    let mut codec = Codec::encoder(name)?; let r = codec.raw(); r.sample_rate = rate; r.sample_fmt = fmt; r.time_base = ff::AVRational { num: 1, den: rate };
    unsafe {
        ff::av_channel_layout_default(&mut r.ch_layout, from.len() as i32);
        // the file's own channel names; AAC has names of its own for every count it takes
        if let (Some(t), false) = (layout_of, aac) { let p = Reader::layout(f, t)?; ok(ff::av_channel_layout_copy(&mut r.ch_layout, &p.0), "No memory for the sound")?; }
    }
    if aac { r.bit_rate = kbps.map_or(160_000 * from.len() as i64, |k| k as i64 * 1000); r.flags |= ff::AV_CODEC_FLAG_GLOBAL_HEADER as i32; }
    codec.open().map_err(|_| format!("The sound ({} channels at {rate} Hz) cannot be put into this kind of file.", from.len()))?;
    Ok(Out { pending: vec![vec![]; if aac { from.len() } else { 0 }], codec, rate, from, plain, aac, next: 0, gain: 1.0, made: vec![] })
}
/// A layout of our own copy, freed with it.
struct Layout(ff::AVChannelLayout);
impl Drop for Layout { fn drop(&mut self) { unsafe { ff::av_channel_layout_uninit(&mut self.0) } } }
impl Reader { fn layout(f: &Facts, track: usize) -> Res<Layout> { unsafe {
    let r = Reader::open(&f.path)?; let mut l = Layout(std::mem::zeroed()); let from = &(*(*r.stream(f.sounds[track].stream)).codecpar).ch_layout;
    if from.order == ff::AVChannelOrder::AV_CHANNEL_ORDER_UNSPEC { ff::av_channel_layout_default(&mut l.0, from.nb_channels); } else { ok(ff::av_channel_layout_copy(&mut l.0, from), "No memory for the sound")?; }
    Ok(l)
} } }

/// A source track's samples on the output's clock, interleaved: the 32 bits of an integer, or of a float when the file has floats.
struct Line { track: usize, codec: Codec, base: ff::AVRational, channels: usize, rate: i32, float: bool, data: Vec<i32>, start: i64, end: i64, a: i64, head: i64, stop: i64, begun: bool }
impl Line {
    fn silence(&mut self, to: i64) { if to > self.end { self.data.resize(self.data.len() + (to - self.end) as usize * self.channels, 0); self.end = to; } }
    fn take(&mut self, f: &mut Frame, zero: f64) -> Res<()> {
        let r = f.raw(); let n = r.nb_samples as i64; if n == 0 { return Ok(()) }
        if r.sample_rate != self.rate || r.ch_layout.nb_channels as usize != self.channels { return Err("The sound changes its format inside the file.".into()) }
        let mut at = if r.best_effort_timestamp == ff::AV_NOPTS_VALUE { self.end } else { ((r.best_effort_timestamp as f64 * unsafe { ff::av_q2d(self.base) } - zero) * self.rate as f64).round() as i64 - self.a + self.head };
        // containers that round their times: a hair's difference is no gap
        if self.begun && (at - self.end).abs() <= self.rate as i64 / 500 { at = self.end; }
        let (from, to) = (at.max(self.head).max(self.end), (at + n).min(self.stop)); if to <= from { return Ok(()) }
        self.silence(from); let fmt = r.format; let planar = unsafe { ff::av_sample_fmt_is_planar(std::mem::transmute::<i32, S>(fmt)) } != 0;
        self.data.reserve((to - from) as usize * self.channels);
        for i in (from - at) as usize..(to - at) as usize { for c in 0..self.channels { let v = unsafe { if planar { sample(*r.extended_data.add(c), i, fmt, self.float) } else { sample(r.data[0], i * self.channels + c, fmt, self.float) } }; self.data.push(v?); } }
        self.end = to; self.begun = true; Ok(())
    }
    fn get(&self, at: i64, channel: usize) -> i32 { self.data[(at - self.start) as usize * self.channels + channel] }
    fn drop_to(&mut self, at: i64) { self.data.drain(..(at - self.start) as usize * self.channels); self.start = at; }
}
fn to_i32(v: f64) -> i32 { (v * 2147483648.0).round().clamp(-2147483648.0, 2147483647.0) as i32 }
unsafe fn sample(p: *const u8, i: usize, fmt: i32, float: bool) -> Res<i32> { unsafe {
    use S::*; let f = std::mem::transmute::<i32, S>(fmt);
    let v = match f {
        AV_SAMPLE_FMT_U8 | AV_SAMPLE_FMT_U8P => (*p.add(i) as i32 - 128) << 24,
        AV_SAMPLE_FMT_S16 | AV_SAMPLE_FMT_S16P => (*(p as *const i16).add(i) as i32) << 16,
        AV_SAMPLE_FMT_S32 | AV_SAMPLE_FMT_S32P => *(p as *const i32).add(i),
        AV_SAMPLE_FMT_FLT | AV_SAMPLE_FMT_FLTP => { let v = *(p as *const f32).add(i); return Ok(if float { v.to_bits() as i32 } else { to_i32(v as f64) }) }
        AV_SAMPLE_FMT_DBL | AV_SAMPLE_FMT_DBLP => { let v = *(p as *const f64).add(i); return Ok(if float { (v as f32).to_bits() as i32 } else { to_i32(v) }) }
        _ => return Err("The sound's format is not known.".into()),
    };
    Ok(v)
} }
fn as_float(v: i32, float: bool) -> f32 { if float { f32::from_bits(v as u32) } else { v as f32 / 2147483648.0 } }

/// A frame's first sample.
fn sample_at(frame: i64, rate: Rate, hz: i32) -> i64 { let (n, d) = (frame as i128 * rate.den as i128 * hz as i128, rate.num as i128); ((2 * n + d).div_euclid(2 * d)) as i64 }

pub struct Work<'a> { pub path: &'a str, pub facts: &'a Facts, pub trim: Trim, pub lengths: Lengths }
impl Work<'_> {
    pub fn run(&self, outs: &mut [Out], out: &Sender) -> Res<()> {
        if outs.is_empty() { return Ok(()) }
        // a mixdown is heard through once, so that its level can be lowered as a whole if it would clip
        if outs.iter().any(|o| !o.plain) {
            let mut peak = vec![0f32; outs.len()];
            self.pass(outs, &mut |outs, lines, i, a, b| { for at in a..b { for c in &outs[i].from { peak[i] = peak[i].max(mix(c, lines, at).abs()); } } Ok(()) }, &mut |_, _| Ok(()))?;
            for (o, p) in outs.iter_mut().zip(&peak) { if !o.plain && *p > 0.999 { o.gain = 0.999 / p; log::info!("the mixdown is lowered by {:.1} dB", 20.0 * (p / 0.999).log10()); } }
        }
        let ready = std::cell::RefCell::new(Vec::<(usize, Packet)>::new());
        self.pass(outs, &mut |outs, lines, i, a, b| { let o = &mut outs[i]; o.feed(lines, a, b)?; ready.borrow_mut().extend(o.made.drain(..).map(|p| (i, p))); Ok(()) }, &mut |_, seconds| out.sound(std::mem::take(&mut *ready.borrow_mut()), seconds))?;
        for (i, o) in outs.iter_mut().enumerate() { o.end()?; ready.borrow_mut().extend(o.made.drain(..).map(|p| (i, p))); }
        out.sound(ready.take(), self.lengths.total() as f64 * self.facts.source.rate.frame_seconds())
    }
    /// Through the output's whole length, a tenth of a second at a time.
    #[allow(clippy::type_complexity)]
    fn pass(&self, outs: &mut [Out], each: &mut dyn FnMut(&mut [Out], &[Line], usize, i64, i64) -> Res<()>, step: &mut dyn FnMut(i64, f64) -> Res<()>) -> Res<()> {
        let (f, l) = (self.facts, self.lengths); let rate = f.source.rate; let zero = f.start as f64 * unsafe { ff::av_q2d(f.base) };
        let mut reader = Reader::open(self.path)?; let mut used: Vec<usize> = outs.iter().flat_map(|o| o.from.iter().flatten().map(|(c, _)| c.track)).collect(); used.sort_unstable(); used.dedup();
        reader.only(&used.iter().map(|&t| f.sounds[t].stream).collect::<Vec<_>>());
        let mut lines = used.iter().map(|&t| { let s = &f.sounds[t]; let head = sample_at(l.head, rate, s.rate);
            Ok(Line { track: t, codec: Codec::decoder(reader.stream(s.stream))?, base: unsafe { (*reader.stream(s.stream)).time_base }, channels: f.tracks[t].channels.len(), rate: s.rate, float: s.float, data: vec![], start: 0, end: 0, a: sample_at(self.trim.first, rate, s.rate), head, stop: sample_at(l.head + l.program, rate, s.rate), begun: false }) }).collect::<Res<Vec<_>>>()?;
        if self.trim.first > 0 {
            // half a second early: a compressed format needs a run-up
            let s = (zero + self.trim.first as f64 * rate.frame_seconds() - 0.5).max(0.0); let st = f.sounds[used[0]].stream; let b = lines[0].base; reader.seek(st, (s * b.den as f64 / b.num as f64) as i64)?;
        }
        let total = l.total() as f64 * rate.frame_seconds(); let (mut ended, mut k) = (false, 0i64);
        loop {
            let (t0, t1) = (k as f64 / 10.0, (k + 1) as f64 / 10.0); let last = t1 >= total;
            let upto = |hz: i32| if last { sample_at(l.total(), rate, hz) } else { ((k + 1) * hz as i64) / 10 };
            for i in 0..lines.len() {
                let to = upto(lines[i].rate); let h = lines[i].head; lines[i].silence(to.min(h));
                while !ended && lines[i].end < to.min(lines[i].stop) { match reader.next()? {
                    Some(mut p) => { let s = p.raw().stream_index as usize; if let Some(n) = lines.iter_mut().find(|n| f.sounds[n.track].stream == s) { decode(n, Some(&p), zero)?; } }
                    None => { ended = true; for n in lines.iter_mut() { decode(n, None, zero)?; } }
                } }
                lines[i].silence(to);
            }
            for i in 0..outs.len() { let hz = outs[i].rate; each(outs, &lines, i, k * hz as i64 / 10, upto(hz))?; }
            for n in lines.iter_mut() { let to = upto(n.rate); n.drop_to(to); }
            step(k, t0)?; if last { return Ok(()) } k += 1;
        }
    }
}
fn decode(n: &mut Line, p: Option<&Packet>, zero: f64) -> Res<()> {
    let r = unsafe { ff::avcodec_send_packet(n.codec.0, p.map_or(std::ptr::null(), |p| p.0)) }; if r < 0 && r != ff::AVERROR_EOF { return Err(format!("The sound is damaged: {}.", av::text(r))) }
    loop { let mut f = Frame::new(); match unsafe { ff::avcodec_receive_frame(n.codec.0, f.0) } { r if r == av::AGAIN || r == ff::AVERROR_EOF => return Ok(()), r => ok(r, "The sound is damaged")? }; n.take(&mut f, zero)?; }
}
fn line<'a>(lines: &'a [Line], track: usize) -> &'a Line { lines.iter().find(|l| l.track == track).expect("every used track has a line") }
fn mix(c: &[(Channel, f32)], lines: &[Line], at: i64) -> f32 { c.iter().map(|(c, g)| { let l = line(lines, c.track); as_float(l.get(at, c.channel), l.float) * g }).sum() }

impl Out {
    fn feed(&mut self, lines: &[Line], a: i64, b: i64) -> Res<()> {
        if b <= a { return Ok(()) }
        if self.aac { for (c, p) in self.from.iter().zip(&mut self.pending) { for at in a..b { p.push(mix(c, lines, at) * self.gain); } } return self.full(false) }
        let n = (b - a) as usize; let mut f = self.frame(n)?; let ch = self.from.len(); let fmt = self.codec.raw().sample_fmt; let d = f.raw().data[0];
        for (c, from) in self.from.iter().enumerate() {
            let l = line(lines, from[0].0.track);
            for i in 0..n {
                let at = a + i as i64; let k = i * ch + c;
                let v = if self.plain { l.get(at, from[0].0.channel) } else { to_i32((mix(from, lines, at) * self.gain) as f64) };
                unsafe { match fmt { S::AV_SAMPLE_FMT_S16 => *(d as *mut i16).add(k) = (v >> 16) as i16, S::AV_SAMPLE_FMT_FLT => *(d as *mut i32).add(k) = v, _ => *(d as *mut i32).add(k) = if self.plain && l.float { to_i32(as_float(v, true) as f64) } else { v } } }
            }
        }
        f.raw().pts = self.next; self.next += n as i64; self.send(Some(&f))
    }
    /// The encoder is emptied after every frame: AAC takes no second one before that.
    fn send(&mut self, f: Option<&Frame>) -> Res<()> { self.codec.send(f)?; while let Some(p) = self.codec.packet()? { self.made.push(p); } Ok(()) }
    fn frame(&mut self, n: usize) -> Res<Frame> { let mut f = Frame::new(); let c = self.codec.raw(); let r = f.raw(); r.nb_samples = n as i32; r.format = c.sample_fmt as i32; r.sample_rate = c.sample_rate; ok(unsafe { ff::av_channel_layout_copy(&mut r.ch_layout, &c.ch_layout) }, "No memory for the sound")?; ok(unsafe { ff::av_frame_get_buffer(f.0, 0) }, "No memory for the sound")?; Ok(f) }
    /// AAC takes its samples in frames of a fixed length; the last one may be shorter.
    fn full(&mut self, rest: bool) -> Res<()> {
        let size = self.codec.raw().frame_size as usize;
        while self.pending[0].len() >= size || (rest && !self.pending[0].is_empty()) {
            let n = size.min(self.pending[0].len()); let mut f = self.frame(n)?;
            for (c, p) in self.pending.iter_mut().enumerate() { unsafe { std::ptr::copy_nonoverlapping(p.as_ptr(), *f.raw().extended_data.add(c) as *mut f32, n) }; p.drain(..n); }
            f.raw().pts = self.next; self.next += n as i64; self.send(Some(&f))?;
        }
        Ok(())
    }
    fn end(&mut self) -> Res<()> { if self.aac { self.full(true)?; } self.send(None) }
    pub fn describe(&self, st: *mut ff::AVStream) -> Res<()> { unsafe { let s = &mut *st; ok(ff::avcodec_parameters_from_context(s.codecpar, self.codec.0), "The sound could not be set up")?; s.time_base = ff::AVRational { num: 1, den: self.rate }; Ok(()) } }
    pub fn rate(&self) -> i32 { self.rate }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn samples_never_drift() {
        let r = Rate::new(30000, 1001); assert_eq!(sample_at(30000, r, 48000), 1001 * 48000); assert_eq!(sample_at(1, r, 48000), 1602); assert_eq!(sample_at(5, r, 48000), 8008); assert_eq!(sample_at(24, Rate::new(24000, 1001), 48000), 48048);
    }
}
