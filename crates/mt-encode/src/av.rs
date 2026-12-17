//! FFmpeg's pointers, each owned by something that frees it.
use ffmpeg_sys_next as ff;
use std::{ffi::{CStr, CString}, ptr};

pub type Res<T> = Result<T, String>;
pub fn text(e: i32) -> String { let mut b = [0i8; 128]; unsafe { ff::av_strerror(e, b.as_mut_ptr().cast(), b.len()); CStr::from_ptr(b.as_ptr().cast()).to_string_lossy().into_owned() } }
/// A negative answer becomes a sentence: `what` says what could not be done.
pub fn ok(r: i32, what: &str) -> Res<i32> { if r < 0 { Err(format!("{what}: {}.", text(r))) } else { Ok(r) } }
/// FFmpeg prints nothing of its own: what goes wrong comes back as an answer.
pub fn quiet() { unsafe { ff::av_log_set_level(ff::AV_LOG_FATAL as i32) } }
pub const AGAIN: i32 = -libc::EAGAIN;
pub fn c(s: &str) -> CString { CString::new(s.replace('\0', "")).unwrap() }
pub fn string(p: *const std::ffi::c_char) -> String { if p.is_null() { String::new() } else { unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned() } }

pub struct Packet(pub *mut ff::AVPacket);
unsafe impl Send for Packet {}
impl Packet {
    pub fn new() -> Packet { Packet(unsafe { ff::av_packet_alloc() }) }
    pub fn again(&self) -> Packet { Packet(unsafe { ff::av_packet_clone(self.0) }) }
    pub fn raw(&mut self) -> &mut ff::AVPacket { unsafe { &mut *self.0 } }
}
impl Default for Packet { fn default() -> Self { Packet::new() } }
impl Drop for Packet { fn drop(&mut self) { unsafe { ff::av_packet_free(&mut self.0) } } }

pub struct Frame(pub *mut ff::AVFrame);
unsafe impl Send for Frame {}
impl Frame {
    pub fn new() -> Frame { Frame(unsafe { ff::av_frame_alloc() }) }
    pub fn raw(&mut self) -> &mut ff::AVFrame { unsafe { &mut *self.0 } }
    pub fn picture(format: ff::AVPixelFormat, width: i32, height: i32) -> Res<Frame> {
        let mut f = Frame::new(); let r = f.raw(); r.format = format as i32; r.width = width; r.height = height;
        ok(unsafe { ff::av_frame_get_buffer(f.0, 0) }, "No memory for a picture")?; Ok(f)
    }
}
impl Default for Frame { fn default() -> Self { Frame::new() } }
impl Drop for Frame { fn drop(&mut self) { unsafe { ff::av_frame_free(&mut self.0) } } }

/// A codec at work, decoding or encoding.
pub struct Codec(pub *mut ff::AVCodecContext);
unsafe impl Send for Codec {}
impl Codec {
    pub fn raw(&mut self) -> &mut ff::AVCodecContext { unsafe { &mut *self.0 } }
    pub fn decoder(stream: *mut ff::AVStream) -> Res<Codec> { unsafe {
        let par = (*stream).codecpar; let d = ff::avcodec_find_decoder((*par).codec_id);
        if d.is_null() { return Err(format!("There is no decoder for this file ({}).", string(ff::avcodec_get_name((*par).codec_id)))) }
        let mut c = Codec(ff::avcodec_alloc_context3(d));
        ok(ff::avcodec_parameters_to_context(c.0, par), "The file's format could not be read")?;
        let r = c.raw(); r.pkt_timebase = (*stream).time_base; r.thread_count = 0;
        // a damaged frame is an error, not a picture with holes
        r.err_recognition |= (ff::AV_EF_EXPLODE | ff::AV_EF_CRCCHECK) as i32;
        ok(ff::avcodec_open2(c.0, d, ptr::null_mut()), "The decoder did not start")?; Ok(c)
    } }
    pub fn encoder(name: &str) -> Res<Codec> { unsafe {
        let e = ff::avcodec_find_encoder_by_name(self::c(name).as_ptr()); if e.is_null() { return Err(format!("The encoder {name} is not in this build of FFmpeg.")) }
        Ok(Codec(ff::avcodec_alloc_context3(e)))
    } }
    /// An encoder's own setting; a name it does not know is our mistake and is told.
    pub fn set(&mut self, key: &str, value: &str) -> Res<()> { ok(unsafe { ff::av_opt_set((*self.0).priv_data, c(key).as_ptr(), c(value).as_ptr(), 0) }, &format!("The encoder refused {key} = {value}")).map(|_| ()) }
    /// An option as the person wrote it: the encoder's own, or one all encoders share.
    pub fn option(&mut self, key: &str, value: &str) -> Res<()> {
        let r = unsafe { ff::av_opt_set(self.0.cast(), c(key).as_ptr(), c(value).as_ptr(), ff::AV_OPT_SEARCH_CHILDREN as i32) };
        if r == ff::AVERROR_OPTION_NOT_FOUND { return Err(format!("The encoder {} does not know the option -{key}.", self.name())) } if r < 0 { return Err(format!("The encoder {} cannot take -{key} {value}.", self.name())) } Ok(())
    }
    pub fn open(&mut self) -> Res<()> { ok(unsafe { ff::avcodec_open2(self.0, ptr::null(), ptr::null_mut()) }, "The encoder did not start").map(|_| ()) }
    pub fn send(&mut self, f: Option<&Frame>) -> Res<()> { ok(unsafe { ff::avcodec_send_frame(self.0, f.map_or(ptr::null_mut(), |f| f.0)) }, "The encoder refused a frame").map(|_| ()) }
    /// The next packet that is ready.
    pub fn packet(&mut self) -> Res<Option<Packet>> { let p = Packet::new(); match unsafe { ff::avcodec_receive_packet(self.0, p.0) } { r if r == AGAIN || r == ff::AVERROR_EOF => Ok(None), r => ok(r, "The encoder failed").map(|_| Some(p)) } }
    pub fn name(&self) -> String { unsafe { string((*(*self.0).codec).name) } }
}
impl Drop for Codec { fn drop(&mut self) { unsafe { ff::avcodec_free_context(&mut self.0) } } }

/// A file being read.
pub struct Reader(pub *mut ff::AVFormatContext);
unsafe impl Send for Reader {}
impl Reader {
    pub fn open(path: &str) -> Res<Reader> { unsafe {
        let mut f = ptr::null_mut(); ok(ff::avformat_open_input(&mut f, c(path).as_ptr(), ptr::null(), ptr::null_mut()), "The file could not be opened")?;
        let r = Reader(f); ok(ff::avformat_find_stream_info(f, ptr::null_mut()), "The file could not be read")?; Ok(r)
    } }
    pub fn count(&self) -> usize { unsafe { (*self.0).nb_streams as usize } }
    pub fn stream(&self, i: usize) -> *mut ff::AVStream { unsafe { *(*self.0).streams.add(i) } }
    pub fn of_kind(&self, k: ff::AVMediaType) -> Vec<usize> { (0..self.count()).filter(|&i| unsafe { (*(*self.stream(i)).codecpar).codec_type == k }).collect() }
    /// Read these streams only; where the container allows it, the others' bytes are not read at all.
    pub fn only(&self, keep: &[usize]) { for i in 0..self.count() { unsafe { (*self.stream(i)).discard = if keep.contains(&i) { ff::AVDiscard::AVDISCARD_DEFAULT } else { ff::AVDiscard::AVDISCARD_ALL }; } } }
    pub fn next(&mut self) -> Res<Option<Packet>> { let p = Packet::new(); match unsafe { ff::av_read_frame(self.0, p.0) } { r if r == ff::AVERROR_EOF => Ok(None), r => ok(r, "The file could not be read").map(|_| Some(p)) } }
    /// To the last place at or before `ts` from which the stream can be decoded.
    pub fn seek(&mut self, stream: usize, ts: i64) -> Res<()> { ok(unsafe { ff::av_seek_frame(self.0, stream as i32, ts, ff::AVSEEK_FLAG_BACKWARD as i32) }, "The in point could not be reached").map(|_| ()) }
}
impl Drop for Reader { fn drop(&mut self) { unsafe { ff::avformat_close_input(&mut self.0) } } }

/// A file being written.
pub struct Writer<'a> { pub f: *mut ff::AVFormatContext, open: bool, into: Option<Box<Into_<'a>>> }
/// Where a writer without a file puts its bytes. `gone`: nobody reads them any more.
struct Into_<'a> { to: &'a mut dyn std::io::Write, gone: &'a std::cell::Cell<bool> }
unsafe extern "C" fn pass_on(o: *mut std::ffi::c_void, b: *const u8, n: i32) -> i32 { let i = unsafe { &mut *(o as *mut Into_) }; if i.gone.get() { return ff::AVERROR_EOF } match i.to.write_all(unsafe { std::slice::from_raw_parts(b, n as usize) }) { Ok(()) => n, Err(_) => { i.gone.set(true); ff::AVERROR_EOF } } }
impl<'a> Writer<'a> {
    /// Into something that takes bytes and never goes back.
    pub fn into(to: &'a mut dyn std::io::Write, gone: &'a std::cell::Cell<bool>, format: &str) -> Res<Writer<'a>> { unsafe {
        let mut f = ptr::null_mut(); ok(ff::avformat_alloc_output_context2(&mut f, ptr::null(), c(format).as_ptr(), ptr::null()), "The output could not be set up")?;
        let mut w = Writer { f, open: false, into: Some(Box::new(Into_ { to, gone })) }; const N: usize = 1 << 20;
        let o = w.into.as_mut().expect("just made").as_mut() as *mut Into_ as *mut std::ffi::c_void;
        (*f).pb = ff::avio_alloc_context(ff::av_malloc(N) as *mut u8, N as i32, 1, o, None, Some(pass_on), None); if (*f).pb.is_null() { return Err("No memory for the output.".into()) } (*f).flags |= ff::AVFMT_FLAG_CUSTOM_IO as i32; Ok(w)
    } }
    pub fn create(path: &str, format: &str) -> Res<Writer<'a>> { unsafe {
        let mut f = ptr::null_mut(); ok(ff::avformat_alloc_output_context2(&mut f, ptr::null(), c(format).as_ptr(), c(path).as_ptr()), "The output could not be set up")?;
        let mut w = Writer { f, open: false, into: None };
        ok(ff::avio_open(&mut (*f).pb, c(path).as_ptr(), ff::AVIO_FLAG_WRITE), "The output folder could not be written to")?; w.open = true; Ok(w)
    } }
    pub fn stream(&mut self) -> Res<*mut ff::AVStream> { let s = unsafe { ff::avformat_new_stream(self.f, ptr::null()) }; if s.is_null() { Err("No memory for the output.".into()) } else { Ok(s) } }
    pub fn start(&mut self, options: &[(&str, &str)]) -> Res<()> { unsafe {
        let mut d = ptr::null_mut(); for (k, v) in options { ff::av_dict_set(&mut d, c(k).as_ptr(), c(v).as_ptr(), 0); }
        let r = ff::avformat_write_header(self.f, &mut d); ff::av_dict_free(&mut d); ok(r, "The output could not be started").map(|_| ())
    } }
    pub fn write(&mut self, mut p: Packet, from: ff::AVRational, stream: usize) -> Res<()> { unsafe {
        let to = (**(*self.f).streams.add(stream)).time_base; ff::av_packet_rescale_ts(p.0, from, to); let r = p.raw(); r.stream_index = stream as i32; r.pos = -1;
        ok(ff::av_interleaved_write_frame(self.f, p.0), "Writing the output failed").map(|_| ())
    } }
    /// The end of the file, then the close: on a share that is where a full disk shows itself.
    pub fn finish(mut self) -> Res<()> { unsafe { let t = ff::av_write_trailer(self.f); if self.into.is_some() { ff::avio_flush((*self.f).pb); return ok(t, "The program could not be handed on").map(|_| ()) } self.open = false; let x = ff::avio_closep(&mut (*self.f).pb); ok(t, "The output could not be finished")?; ok(x, "The output could not be finished").map(|_| ()) } }
}
impl Drop for Writer<'_> { fn drop(&mut self) { unsafe { if self.into.is_some() && !(*self.f).pb.is_null() { ff::av_freep(&mut (*(*self.f).pb).buffer as *mut _ as *mut std::ffi::c_void); ff::avio_context_free(&mut (*self.f).pb); } if self.open { ff::avio_closep(&mut (*self.f).pb); } ff::avformat_free_context(self.f); } } }
