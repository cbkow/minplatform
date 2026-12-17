//! What a file is: the facts `mt-task` decides by, and what the engine needs to find its frames and samples.
use crate::av::{string, Reader, Res};
use ffmpeg_sys_next as ff;
use mt_task::{shape::Picture, sound::{Label, Track}, way::{Scan, Source}, Rate};

/// The colour tags, as the file has them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tags { pub primaries: ff::AVColorPrimaries, pub transfer: ff::AVColorTransferCharacteristic, pub matrix: ff::AVColorSpace, pub range: ff::AVColorRange, pub chroma: ff::AVChromaLocation }
#[derive(Clone, Debug)]
pub struct Sound { pub stream: usize, pub rate: i32, pub bits: u32, pub float: bool }
#[derive(Clone, Debug)]
pub struct Facts {
    pub source: Source, pub tracks: Vec<Track>, pub sounds: Vec<Sound>, pub tags: Tags,
    /// the first frame's, as `01:00:00:00` (`;` before the frames: drop-frame)
    pub timecode: Option<String>,
    pub(crate) path: String,
    pub(crate) video: usize, /// the first frame's time and the time base, in the file's units
    pub(crate) start: i64, pub(crate) base: ff::AVRational,
}
impl Facts {
    /// A time in the file → the frame's number.
    pub(crate) fn number(&self, ts: i64) -> i64 { let r = self.source.rate; unsafe { ff::av_rescale_q(ts - self.start, self.base, ff::AVRational { num: r.den as i32, den: r.num as i32 }) } }
    pub(crate) fn time(&self, frame: i64) -> i64 { let r = self.source.rate; self.start + unsafe { ff::av_rescale_q(frame, ff::AVRational { num: r.den as i32, den: r.num as i32 }, self.base) } }
}

pub fn probe(path: &str) -> Res<Facts> { let r = Reader::open(path)?; facts(&r, path) }

pub(crate) fn facts(r: &Reader, path: &str) -> Res<Facts> { unsafe {
    let video = *r.of_kind(ff::AVMediaType::AVMEDIA_TYPE_VIDEO).iter().find(|&&i| (*r.stream(i)).disposition & ff::AV_DISPOSITION_ATTACHED_PIC as i32 == 0).ok_or("This file has no picture.")?;
    let st = r.stream(video); let par = &*(*st).codecpar;
    let desc = ff::av_pix_fmt_desc_get(std::mem::transmute::<i32, ff::AVPixelFormat>(par.format)); if desc.is_null() { return Err("The picture's format is not known.".into()) }
    let flags = (*desc).flags; let g = ff::av_guess_frame_rate(r.0, st, std::ptr::null_mut());
    let rate = Rate::from_rational(g.num, g.den).ok_or("The file does not say its frame rate.")?;
    let start = if (*st).start_time == ff::AV_NOPTS_VALUE { 0 } else { (*st).start_time };
    let (frames, steady) = count(r, video, rate, path)?;
    let sar = ff::av_guess_sample_aspect_ratio(r.0, st, std::ptr::null_mut());
    let codec = ff::avcodec_descriptor_get(par.codec_id);
    let picture = Picture { width: par.width as u32, height: par.height as u32, pixel_aspect: if sar.num > 0 && sar.den > 0 { sar.num as f64 / sar.den as f64 } else { 1.0 }, turns: (qcv_meta::rotation_from_stream(st).rem_euclid(360) / 90) as u8 };
    use ff::AVFieldOrder as O;
    let source = Source {
        picture, rate, frames, steady, fourcc: par.codec_tag.to_le_bytes().iter().map(|b| if (32..127).contains(b) { *b as char } else { '.' }).collect(),
        bits: (*desc).comp[0].depth as u32, rgb: flags & ff::AV_PIX_FMT_FLAG_RGB as u64 != 0, alpha: flags & ff::AV_PIX_FMT_FLAG_ALPHA as u64 != 0, full_range: par.color_range == ff::AVColorRange::AVCOL_RANGE_JPEG,
        all_key_frames: !codec.is_null() && (*codec).props & ff::AV_CODEC_PROP_INTRA_ONLY as i32 != 0,
        scan: match par.field_order { O::AV_FIELD_PROGRESSIVE => Scan::Progressive, O::AV_FIELD_TT | O::AV_FIELD_TB => Scan::TopFirst, O::AV_FIELD_BB | O::AV_FIELD_BT => Scan::BottomFirst, _ => Scan::Unknown },
    };
    let (mut tracks, mut sounds) = (vec![], vec![]);
    for i in r.of_kind(ff::AVMediaType::AVMEDIA_TYPE_AUDIO) {
        let p = &*(*r.stream(i)).codecpar; if p.sample_rate <= 0 || p.ch_layout.nb_channels <= 0 { continue }
        let d = ff::avcodec_descriptor_get(p.codec_id); let name = string(ff::avcodec_get_name(p.codec_id)); let pcm = name.starts_with("pcm_");
        tracks.push(Track { channels: labels(&p.ch_layout), pcm });
        let lossless = pcm || (!d.is_null() && (*d).props & ff::AV_CODEC_PROP_LOSSY as i32 == 0);
        let float = pcm && name.starts_with("pcm_f");
        let bits = if !lossless { 24 } else if p.bits_per_raw_sample > 0 { p.bits_per_raw_sample as u32 } else if p.bits_per_coded_sample > 0 { p.bits_per_coded_sample as u32 } else { 24 };
        sounds.push(Sound { stream: i, rate: p.sample_rate, bits, float });
    }
    // single channels are read as "center" when the file says nothing about them
    let single = |t: &Track| t.channels.len() == 1;
    if tracks.iter().filter(|t| single(t)).all(|t| t.channels[0] == Label::Center) { for t in tracks.iter_mut().filter(|t| single(t)) { t.channels[0] = Label::Unknown; } }
    let tag = |d: *mut ff::AVDictionary| { let e = ff::av_dict_get(d, c"timecode".as_ptr(), std::ptr::null(), 0); (!e.is_null()).then(|| string((*e).value)).filter(|v| !v.is_empty()) };
    let timecode = tag((*st).metadata).or_else(|| tag((*r.0).metadata)).or_else(|| (0..r.count()).find_map(|i| tag((*r.stream(i)).metadata)));
    Ok(Facts { source, tracks, sounds, tags: Tags { primaries: par.color_primaries, transfer: par.color_trc, matrix: par.color_space, range: par.color_range, chroma: par.chroma_location }, timecode, path: path.into(), video, start, base: (*st).time_base })
} }

fn labels(l: &ff::AVChannelLayout) -> Vec<Label> {
    let mut v = vec![Label::Unknown; l.nb_channels as usize];
    use ff::AVChannel as A;
    for (ch, label) in [(A::AV_CHAN_FRONT_LEFT, Label::Left), (A::AV_CHAN_FRONT_RIGHT, Label::Right), (A::AV_CHAN_FRONT_CENTER, Label::Center), (A::AV_CHAN_LOW_FREQUENCY, Label::Lfe), (A::AV_CHAN_BACK_LEFT, Label::LeftSurround), (A::AV_CHAN_BACK_RIGHT, Label::RightSurround),
        (A::AV_CHAN_SIDE_LEFT, Label::LeftSurround), (A::AV_CHAN_SIDE_RIGHT, Label::RightSurround), (A::AV_CHAN_STEREO_LEFT, Label::DownmixLeft), (A::AV_CHAN_STEREO_RIGHT, Label::DownmixRight)] {
        let i = unsafe { ff::av_channel_layout_index_from_channel(l, ch) }; if i >= 0 && (i as usize) < v.len() { v[i as usize] = label; }
    }
    v
}

/// How many frames, and whether they come at an even pace.
fn count(r: &Reader, video: usize, rate: Rate, path: &str) -> Res<(i64, bool)> { unsafe {
    let st = r.stream(video); let one = ff::av_rescale_q(1, ff::AVRational { num: rate.den as i32, den: rate.num as i32 }, (*st).time_base).max(1);
    let by_length = if (*st).duration > 0 { (*st).duration / one } else { ff::av_rescale_q((*r.0).duration.max(0), ff::AVRational { num: 1, den: 1_000_000 }, ff::AVRational { num: rate.den as i32, den: rate.num as i32 }) };
    let format = string((*(*r.0).iformat).name);
    // a QuickTime or MP4 file has every frame in its index, the hidden ones marked
    if format.contains("mov") {
        let (mut n, mut steady, mut last) = (0i64, true, None::<i64>);
        for i in 0..ff::avformat_index_get_entries_count(st) {
            let e = &*ff::avformat_index_get_entry(st, i); if e.flags() & ff::AVINDEX_DISCARD_FRAME != 0 { continue }
            if let Some(l) = last { if (e.timestamp - l - one).abs() > 1 { steady = false; } } last = Some(e.timestamp); n += 1;
        }
        return Ok((n, steady))
    }
    if format.contains("mxf") { return Ok((by_length, true)) }
    // elsewhere the packets are counted, which reads the file through
    let mut r = Reader::open(path)?; r.only(&[video]); let mut times = vec![]; while let Some(mut p) = r.next()? { let p = p.raw(); if p.stream_index == video as i32 && p.flags & ff::AV_PKT_FLAG_DISCARD == 0 { times.push(p.pts); } }
    times.sort_unstable(); let exact = rate.frame_seconds() / ff::av_q2d((*st).time_base);
    let steady = times.first().is_some_and(|f| times.iter().enumerate().all(|(i, t)| ((t - f) as f64 - i as f64 * exact).abs() <= (exact / 4.0).max(1.0)));
    Ok((times.len() as i64, steady))
} }
