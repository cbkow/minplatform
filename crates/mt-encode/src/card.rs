//! Through the graphics card: another size (whole, with black bars), the colour chain, RGB and alpha, full range to legal, and
//! more than 8 bits to 8 with dithering. Planes in, planes out; the sums are in `card.wgsl`.
//!
//! What does not change is not touched. Without a colour chain the file's Y, Cb and Cr each go to the output's grid by
//! themselves, never through RGB; at the same size that is the same numbers.
use crate::{av::{Frame, Res}, input::Tags};
use ffmpeg_sys_next as ff;
use ff::AVPixelFormat as P;
use min_present::{ColorPass, Matrix};
use mt_task::{shape::Picture, way::Picked};
use std::collections::VecDeque;

/// A component's grid on the picture: one sample every `step` pixels, the first one at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Grid { step: f64, at: f64 }
const FULL: Grid = Grid { step: 1.0, at: 0.0 };
impl Grid { /// the same samples, counted from the other end
    fn turned(self, n: u32, pixels: u32) -> Grid { Grid { step: self.step, at: (pixels - 1) as f64 - ((n - 1) as f64 * self.step + self.at) } } }

struct Part { plane: usize, offset: u32, step: u32, shift: u32, bits: u32, float: bool, width: u32, height: u32, turned: (u32, u32), x: Grid, y: Grid }
struct Plane { at: usize, rows: usize, bytes: usize }

/// The card as this process has it, set up once: the next file finds it ready, its passes and the colour kernel (seconds on Windows) compiled.
struct Ready { device: wgpu::Device, queue: wgpu::Queue, pipes: std::sync::Arc<std::collections::HashMap<&'static str, wgpu::ComputePipeline>>, most: u32 }
static READY: std::sync::Mutex<Option<Ready>> = std::sync::Mutex::new(None);
/// The color pass of the file before, by its look: the next file with the same one finds it compiled.
static CHAIN: std::sync::Mutex<Option<(String, Box<dyn ColorPass + Send>)>> = std::sync::Mutex::new(None);
fn ready() -> Res<(wgpu::Device, wgpu::Queue, std::sync::Arc<std::collections::HashMap<&'static str, wgpu::ComputePipeline>>, u32)> {
    let mut r = READY.lock().unwrap_or_else(|e| e.into_inner());
    if r.is_none() {
        let instance = min_present::Presenter::instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).map_err(|_| "No graphics card was found.")?;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("mt-encode"), required_limits: adapter.limits(), /* OCIO's own shaders and its LUTs */ required_features: adapter.features() & (wgpu::Features::PASSTHROUGH_SHADERS | wgpu::Features::FLOAT32_FILTERABLE), ..Default::default() })).map_err(|e| format!("The graphics card did not start: {e}."))?;
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("card"), source: wgpu::ShaderSource::Wgsl(include_str!("card.wgsl").into()) });
        let pipes = ["unpack", "across", "down", "mix3", "join", "split", "pack"].into_iter().map(|n| (n, device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some(n), layout: None, module: &module, entry_point: Some(n), compilation_options: Default::default(), cache: None }))).collect();
        let most = device.limits().max_texture_dimension_2d; *r = Some(Ready { device, queue, pipes: std::sync::Arc::new(pipes), most });
    }
    let r = r.as_ref().expect("made above"); Ok((r.device.clone(), r.queue.clone(), r.pipes.clone(), r.most))
}

pub struct Card {
    device: wgpu::Device, queue: wgpu::Queue, pipes: std::sync::Arc<std::collections::HashMap<&'static str, wgpu::ComputePipeline>>,
    source: P, rgb: bool, full: bool, alpha_in: bool, matrix: Matrix, turns: u8, parts: Vec<Part>, size: (u32, u32),
    out: P, out_bits: u32, out_parts: Vec<(u32, u32, Grid, Grid)>, to: Picked, dither: bool, color: Option<(String, Box<dyn ColorPass + Send>)>, out_matrix: Matrix, tags: Tags,
    waiting: VecDeque<Waiting>, steps: Vec<Step>,
}
fn tex(v: &wgpu::TextureView) -> wgpu::BindingResource<'_> { wgpu::BindingResource::TextureView(v) }
struct Waiting { buffer: wgpu::Buffer, done: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>> }
/// How a component gets from one grid to another: the weights, kept for every frame.
struct Step { key: (usize, usize), across: (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, u32), down: (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, u32) }

/// The colour kernel waits for the next file.
impl Drop for Card { fn drop(&mut self) { if let Some(p) = self.color.take() { *CHAIN.lock().unwrap_or_else(|e| e.into_inner()) = Some(p); } } }

/// The planar format the card writes for an encoder's own; FFmpeg only interleaves after that.
pub fn planar(encoder: P) -> P { match encoder { P::AV_PIX_FMT_NV12 => P::AV_PIX_FMT_YUV420P, P::AV_PIX_FMT_P010LE => P::AV_PIX_FMT_YUV420P10LE, P::AV_PIX_FMT_P210LE => P::AV_PIX_FMT_YUV422P10LE, P::AV_PIX_FMT_P416LE => P::AV_PIX_FMT_YUV444P16LE, P::AV_PIX_FMT_AYUV64LE => P::AV_PIX_FMT_YUVA444P16LE, P::AV_PIX_FMT_AYUV => P::AV_PIX_FMT_YUVA444P, p => p } }

/// What the output's colour tags are. A chain ends in Rec.709 video; RGB becomes Y'CbCr of its own primaries; the rest stays.
pub fn tags(t: Tags, rgb: bool, colored: bool) -> Tags {
    let legal = ff::AVColorRange::AVCOL_RANGE_MPEG;
    if colored { return Tags { primaries: ff::AVColorPrimaries::AVCOL_PRI_BT709, transfer: ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709, matrix: ff::AVColorSpace::AVCOL_SPC_BT709, range: legal, chroma: ff::AVChromaLocation::AVCHROMA_LOC_LEFT } }
    let matrix = if !rgb { t.matrix } else if t.primaries == ff::AVColorPrimaries::AVCOL_PRI_BT2020 { ff::AVColorSpace::AVCOL_SPC_BT2020_NCL } else { ff::AVColorSpace::AVCOL_SPC_BT709 };
    Tags { matrix, range: legal, chroma: if rgb { ff::AVChromaLocation::AVCHROMA_LOC_LEFT } else { t.chroma }, ..t }
}

/// Where the colour samples of a format lie; unsaid is left, as everywhere in video.
fn grids(d: &ff::AVPixFmtDescriptor, loc: ff::AVChromaLocation) -> (Grid, Grid) {
    use ff::AVChromaLocation as L; let (sx, sy) = ((1u32 << d.log2_chroma_w) as f64, (1u32 << d.log2_chroma_h) as f64);
    let x = if matches!(loc, L::AVCHROMA_LOC_CENTER | L::AVCHROMA_LOC_TOP | L::AVCHROMA_LOC_BOTTOM) { (sx - 1.0) / 2.0 } else { 0.0 };
    let y = match loc { L::AVCHROMA_LOC_TOPLEFT | L::AVCHROMA_LOC_TOP => 0.0, L::AVCHROMA_LOC_BOTTOMLEFT | L::AVCHROMA_LOC_BOTTOM => sy - 1.0, _ => (sy - 1.0) / 2.0 };
    (Grid { step: sx, at: x }, Grid { step: sy, at: y })
}
fn inverse(kr: f64, kb: f64) -> [[f32; 3]; 3] { let kg = 1.0 - kr - kb; [[1.0, 0.0, (2.0 * (1.0 - kr)) as f32], [1.0, (-2.0 * (1.0 - kb) * kb / kg) as f32, (-2.0 * (1.0 - kr) * kr / kg) as f32], [1.0, (2.0 * (1.0 - kb)) as f32, 0.0]] }
fn forward(kr: f64, kb: f64) -> [[f32; 3]; 3] { let kg = 1.0 - kr - kb; let (b, r) = (2.0 * (1.0 - kb), 2.0 * (1.0 - kr)); [[kr as f32, kg as f32, kb as f32], [(-kr / b) as f32, (-kg / b) as f32, ((1.0 - kb) / b) as f32], [((1.0 - kr) / r) as f32, (-kg / r) as f32, (-kb / r) as f32]] }
fn kr_kb(m: Matrix) -> (f64, f64) { let (r, b) = min_ffmpeg::yuv_planar::kr_kb(m); (((r as f64) * 1e4).round() / 1e4, ((b as f64) * 1e4).round() / 1e4) }

/// Lanczos, three lobes, wider when the picture gets smaller. First sample and weights for each of `n` places.
fn weights(n: u32, place: impl Fn(u32) -> f64, shrink: f64) -> (Vec<i32>, Vec<f32>, u32) {
    let k = shrink.max(1.0); let reach = 3.0 * k; let taps = (reach * 2.0).ceil() as u32 + 1; let (mut s, mut w) = (vec![], vec![]);
    let sinc = |x: f64| if x.abs() < 1e-9 { 1.0 } else { let p = std::f64::consts::PI * x; p.sin() / p };
    for i in 0..n {
        let c = place(i); let c = if (c - c.round()).abs() < 1e-6 { c.round() } else { c }; let first = (c - reach).ceil() as i32; s.push(first);
        let row: Vec<f64> = (0..taps).map(|t| { let x = ((first + t as i32) as f64 - c) / k; if x.abs() >= 3.0 { 0.0 } else { sinc(x) * sinc(x / 3.0) } }).map(|v| if v.abs() < 1e-9 { 0.0 } else { v }).collect();
        let sum: f64 = row.iter().sum(); w.extend(row.iter().map(|v| (v / sum) as f32));
    }
    (s, w, taps)
}

pub struct Setup<'a> { pub picture: Picture, pub tags: Tags, pub picked: &'a Picked, /// the encoder's format
    pub encoder: P, pub dither: bool, /// the file's color, where the delivery applies it
    pub color: Option<&'a mt_task::task::Look> }

impl Card {
    pub fn new(source: P, s: &Setup) -> Res<Card> {
        let d = unsafe { &*ff::av_pix_fmt_desc_get(source) }; let flag = |f: u32| d.flags & f as u64 != 0;
        let (rgb, float) = (flag(ff::AV_PIX_FMT_FLAG_RGB as u32), flag(ff::AV_PIX_FMT_FLAG_FLOAT as u32));
        if flag(ff::AV_PIX_FMT_FLAG_BE as u32) || flag(ff::AV_PIX_FMT_FLAG_PAL as u32) || flag(ff::AV_PIX_FMT_FLAG_BITSTREAM as u32) || flag(ff::AV_PIX_FMT_FLAG_HWACCEL as u32) || flag(ff::AV_PIX_FMT_FLAG_BAYER as u32) || d.nb_components == 2 { return Err(format!("This file's pictures ({}) cannot be converted yet.", crate::av::string(d.name))) }
        let (w, h, turns) = (s.picture.width, s.picture.height, s.picture.turns % 4); let odd = turns % 2 == 1; let size = if odd { (h, w) } else { (w, h) };
        let (gx, gy) = grids(d, s.tags.chroma); let n = d.nb_components as usize; let alpha_in = flag(ff::AV_PIX_FMT_FLAG_ALPHA as u32) && n == 4;
        let parts = (0..n).map(|i| { let c = &d.comp[i]; let sub = !rgb && (i == 1 || i == 2);
            let (cw, ch) = if sub { (w.div_ceil(1 << d.log2_chroma_w), h.div_ceil(1 << d.log2_chroma_h)) } else { (w, h) }; let (x, y) = if sub { (gx, gy) } else { (FULL, FULL) };
            let (x, y) = match turns { 0 => (x, y), 1 => (y.turned(ch, h), x), 2 => (x.turned(cw, w), y.turned(ch, h)), _ => (y, x.turned(cw, w)) };
            Part { plane: c.plane as usize, offset: c.offset as u32, step: c.step as u32, shift: c.shift as u32, bits: c.depth as u32, float, width: cw, height: ch, turned: if odd { (ch, cw) } else { (cw, ch) }, x, y } }).collect::<Vec<_>>();
        let out = planar(s.encoder); let o = unsafe { &*ff::av_pix_fmt_desc_get(out) }; let out_tags = tags(s.tags, rgb, s.color.is_some()); let (ox, oy) = grids(o, out_tags.chroma);
        let out_parts = (0..o.nb_components as usize).map(|i| if i == 1 || i == 2 { (s.picked.width >> o.log2_chroma_w, s.picked.height >> o.log2_chroma_h, ox, oy) } else { (s.picked.width, s.picked.height, FULL, FULL) }).collect();

        let (device, queue, pipes, most) = ready()?; if w.max(h).max(s.picked.width).max(s.picked.height) > most { return Err(format!("The graphics card takes pictures up to {most} pixels wide.")) }
        let color = match s.color { None => None, Some(l) => { let key = crate::color::key(l); let kept = CHAIN.lock().unwrap_or_else(|e| e.into_inner()).take(); Some(match kept { Some(k) if k.0 == key => k, _ => (key, crate::color::pass(&device, &queue, &crate::color::of(l)?)?) }) } };
        Ok(Card { matrix: min_ffmpeg::yuv_planar::effective_matrix(s.tags.matrix), out_matrix: min_ffmpeg::yuv_planar::effective_matrix(out_tags.matrix), full: if rgb { s.tags.range != ff::AVColorRange::AVCOL_RANGE_MPEG } else { s.tags.range == ff::AVColorRange::AVCOL_RANGE_JPEG },
            device, queue, pipes, source, rgb, alpha_in, turns, parts, size, out, out_bits: o.comp[0].depth as u32, out_parts, to: s.picked.clone(), dither: s.dither, color, tags: out_tags, waiting: VecDeque::new(), steps: vec![] })
    }

    fn texture(&self, size: (u32, u32), format: wgpu::TextureFormat) -> wgpu::TextureView { self.surface(size, format).create_view(&Default::default()) }
    fn surface(&self, (width, height): (u32, u32), format: wgpu::TextureFormat) -> wgpu::Texture { self.device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format, usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] }) }
    fn buffer(&self, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer { let b = self.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: (bytes.len() as u64).next_multiple_of(4).max(16), usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false }); self.queue.write_buffer(&b, 0, bytes); b }
    fn uniform(&self, bytes: &[u8]) -> wgpu::Buffer { self.buffer(bytes, wgpu::BufferUsages::UNIFORM) }
    fn go(&self, enc: &mut wgpu::CommandEncoder, name: &'static str, bind: &[(u32, wgpu::BindingResource)], size: (u32, u32)) {
        let p = &self.pipes[name]; let entries: Vec<_> = bind.iter().map(|(b, r)| wgpu::BindGroupEntry { binding: *b, resource: r.clone() }).collect();
        let g = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some(name), layout: &p.get_bind_group_layout(0), entries: &entries });
        let mut c = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some(name), timestamp_writes: None }); c.set_pipeline(p); c.set_bind_group(0, &g, &[]); c.dispatch_workgroups(size.0.div_ceil(8), size.1.div_ceil(8), 1);
    }

    /// The weights from one grid on the source's picture to `n` places on the output's, which start at `first`.
    fn axis(&self, from: Grid, to: Grid, first: u32, n: u32, place: (u32, u32), pixels: u32) -> (wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, u32) {
        let k = pixels as f64 / place.1 as f64;
        let (s, w, taps) = weights(n, |i| (((first + i) as f64 * to.step + to.at - place.0 as f64 + 0.5) * k - 0.5 - from.at) / from.step, k * to.step / from.step);
        (self.uniform(bytemuck::cast_slice(&[taps, n, 0, 0])), self.buffer(bytemuck::cast_slice(&s), wgpu::BufferUsages::STORAGE), self.buffer(bytemuck::cast_slice(&w), wgpu::BufferUsages::STORAGE), n)
    }
    /// A component onto another grid, kept as a texture. `key` names the pair of grids.
    #[allow(clippy::too_many_arguments)]
    fn regrid(&mut self, enc: &mut wgpu::CommandEncoder, key: (usize, usize), from: &wgpu::TextureView, from_size: (u32, u32), g: (Grid, Grid), to: (Grid, Grid), first: (u32, u32), n: (u32, u32), place: ((u32, u32), (u32, u32))) -> wgpu::TextureView {
        // the same samples in the same places: nothing to do
        if g == to && n == from_size && place == ((0, self.size.0), (0, self.size.1)) { return from.clone() }
        if !self.steps.iter().any(|s| s.key == key) { let s = Step { key, across: self.axis(g.0, to.0, first.0, n.0, place.0, self.size.0), down: self.axis(g.1, to.1, first.1, n.1, place.1, self.size.1) }; self.steps.push(s); }
        let s = self.steps.iter().find(|s| s.key == key).unwrap(); let f = wgpu::TextureFormat::R32Float; let (a, b) = (self.texture((n.0, from_size.1), f), self.texture(n, f));
        let run = |enc: &mut wgpu::CommandEncoder, name, x: &(wgpu::Buffer, wgpu::Buffer, wgpu::Buffer, u32), i: &wgpu::TextureView, o: &wgpu::TextureView, size| self.go(enc, name, &[(0, x.0.as_entire_binding()), (1, x.1.as_entire_binding()), (2, x.2.as_entire_binding()), (3, wgpu::BindingResource::TextureView(i)), (4, wgpu::BindingResource::TextureView(o))], size);
        run(enc, "across", &s.across, from, &a, (n.0, from_size.1)); run(enc, "down", &s.down, &a, &b, n); b
    }

    /// Give it a frame; it may give back an earlier one, finished.
    pub fn push(&mut self, f: &mut Frame) -> Res<Option<Frame>> {
        let r = f.raw(); let format = unsafe { std::mem::transmute::<i32, P>(r.format) }; let stored = if self.turns % 2 == 1 { (self.size.1, self.size.0) } else { self.size };
        if format != self.source || (r.width as u32, r.height as u32) != stored { return Err("The picture changes its format inside the file.".into()) }
        let r32 = wgpu::TextureFormat::R32Float; let mut enc = self.device.create_command_encoder(&Default::default());
        // the planes as they lie in memory, one after another
        let count = self.parts.iter().map(|p| p.plane + 1).max().unwrap(); let mut planes: Vec<Plane> = vec![]; let mut at = 0;
        for i in 0..count { let rows = self.parts.iter().filter(|p| p.plane == i).map(|p| p.height).max().unwrap() as usize; let pitch = r.linesize[i]; if pitch <= 0 { return Err("This file's pictures cannot be converted yet.".into()) } let bytes = rows * pitch as usize; planes.push(Plane { at, rows, bytes }); at += bytes.next_multiple_of(4); }
        let raw = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("frame"), size: at as u64 + 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: true });
        { let mut m = raw.slice(..).get_mapped_range_mut().map_err(|e| format!("The graphics card gave no memory: {e}."))?; for (i, p) in planes.iter().enumerate() { if p.rows == 0 { continue } let src = unsafe { std::slice::from_raw_parts(r.data[i], p.bytes) }; m.slice(p.at..p.at + p.bytes).copy_from_slice(src); } }
        raw.unmap();
        let mut comps: Vec<wgpu::TextureView> = vec![];
        for (i, p) in self.parts.iter().enumerate() {
            let top = 2f32.powi(p.bits as i32); let k = 2f32.powi(p.bits as i32 - 8); let alpha = i == 3; let chroma = !self.rgb && (i == 1 || i == 2);
            let (scale, offset) = if p.float { (1.0, 0.0) } else if alpha || (self.full && !chroma) { (1.0 / (top - 1.0), 0.0) } else if self.full { (1.0 / (top - 1.0), top / 2.0) } else if chroma { (1.0 / (224.0 * k), 128.0 * k) } else { (1.0 / (219.0 * k), 16.0 * k) };
            let kind = if p.float { if p.bits == 16 { 2 } else { 3 } } else { (p.bits + p.shift > 8) as u32 };
            let mut u: Vec<u32> = vec![p.width, p.height, r.linesize[p.plane] as u32, planes[p.plane].at as u32 + p.offset, p.step, p.shift, ((1u64 << p.bits) - 1) as u32, kind, self.turns as u32]; u.extend([scale.to_bits(), offset.to_bits(), 0]);
            let t = self.texture(p.turned, r32); let ub = self.uniform(bytemuck::cast_slice(&u));
            self.go(&mut enc, "unpack", &[(0, ub.as_entire_binding()), (1, raw.as_entire_binding()), (2, tex(&t))], p.turned); comps.push(t);
        }
        let mut grids: Vec<(Grid, Grid)> = self.parts.iter().map(|p| (p.x, p.y)).collect(); let mut sizes: Vec<(u32, u32)> = self.parts.iter().map(|p| p.turned).collect();
        let alpha_out = self.out_parts.len() == 4; let over_black = self.alpha_in && !alpha_out;
        if self.rgb || self.color.is_some() || over_black {
            let whole = ((0, self.size.0), (0, self.size.1));
            for i in 1..3 { let (c, s) = (comps[i].clone(), sizes[i]); comps[i] = self.regrid(&mut enc, (i, 100), &c, s, grids[i], (FULL, FULL), (0, 0), self.size, whole); grids[i] = (FULL, FULL); sizes[i] = self.size; }
            // RGB lies as G, B, R in FFmpeg's planes but its description names R, G, B in order
            let mut chain = self.color.take(); let blank = self.texture((1, 1), r32); let alpha = if over_black { comps[3].clone() } else { blank };
            let id = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]; let (kr, kb) = kr_kb(self.matrix); let (or, ob) = kr_kb(self.out_matrix);
            let mat = |m: [[f32; 3]; 3], black: bool| { let mut v: Vec<u32> = m.iter().flat_map(|r| [r[0].to_bits(), r[1].to_bits(), r[2].to_bits(), 0]).collect(); v.extend([black as u32, 0, 0, 0]); self.uniform(bytemuck::cast_slice(&v)) };
            let o: Vec<_> = (0..3).map(|_| self.texture(self.size, r32)).collect();
            if let Some((_, pass)) = chain.as_mut() {
                let f16 = wgpu::TextureFormat::Rgba16Float; let (a, b) = (self.surface(self.size, f16), self.surface(self.size, f16)); let (av, bv) = (a.create_view(&Default::default()), b.create_view(&Default::default()));
                let m = mat(if self.rgb { id } else { inverse(kr, kb) }, false); self.go(&mut enc, "join", &[(0, m.as_entire_binding()), (1, tex(&comps[0])), (2, tex(&comps[1])), (3, tex(&comps[2])), (8, tex(&av))], self.size);
                pass.run(&mut enc, &a, &b);
                let m = mat(forward(or, ob), over_black); self.go(&mut enc, "split", &[(0, m.as_entire_binding()), (1, tex(&bv)), (4, tex(&alpha)), (5, tex(&o[0])), (6, tex(&o[1])), (7, tex(&o[2]))], self.size);
            } else {
                let m = mat(if self.rgb { forward(or, ob) } else { id }, over_black); self.go(&mut enc, "mix3", &[(0, m.as_entire_binding()), (1, tex(&comps[0])), (2, tex(&comps[1])), (3, tex(&comps[2])), (4, tex(&alpha)), (5, tex(&o[0])), (6, tex(&o[1])), (7, tex(&o[2]))], self.size);
            }
            for (i, t) in o.into_iter().enumerate() { comps[i] = t; }
            self.color = chain;
        }
        // each component onto the output's grid, and into its bytes
        let place = self.to.place; let wide = if self.out_bits > 8 { 2u32 } else { 1 }; let strides: Vec<u32> = self.out_parts.iter().map(|p| (p.0 * wide).div_ceil(4)).collect();
        let total: u32 = self.out_parts.iter().zip(&strides).map(|(p, s)| p.1 * s).sum(); let size = total as u64 * 4;
        let made = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("made"), size, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }); let mut base = 0;
        for i in 0..self.out_parts.len() {
            let (w, h, x, y) = self.out_parts[i]; let k = 2f32.powi(self.out_bits as i32 - 8); let top = 2f32.powi(self.out_bits as i32);
            let first = (place.x / x.step as u32, place.y / y.step as u32); let n = ((place.width as f64 / x.step).ceil() as u32, (place.height as f64 / y.step).ceil() as u32);
            let (scale, offset, low, high, black) = match i { 3 => (top - 1.0, 0.0, 0.0, top - 1.0, top - 1.0), 0 => (219.0 * k, 16.0 * k, k, top - k - 1.0, 16.0 * k), _ => (224.0 * k, 128.0 * k, k, top - k - 1.0, 128.0 * k) };
            let dither = if self.dither && i < 3 && self.out_bits == 8 { 1.0f32 } else { 0.0 };
            let u: Vec<u32> = [w, h, first.0, first.1, n.0, n.1, strides[i], base, wide, black as u32].into_iter().chain([low, high, scale, offset, dither, i as f32 * 37.0].map(f32::to_bits)).collect(); let ub = self.uniform(bytemuck::cast_slice(&u));
            // a file without alpha into a format with it: solid
            let Some(c) = comps.get(i).cloned() else { let t = self.texture((1, 1), r32); let mut u = u; u[4] = 0; let ub = self.uniform(bytemuck::cast_slice(&u)); self.go(&mut enc, "pack", &[(0, ub.as_entire_binding()), (1, tex(&t)), (2, made.as_entire_binding())], (strides[i], h)); base += strides[i] * h; continue };
            let t = self.regrid(&mut enc, (i, 200), &c, sizes[i], grids[i], (x, y), first, n, ((place.x, place.width), (place.y, place.height)));
            self.go(&mut enc, "pack", &[(0, ub.as_entire_binding()), (1, tex(&t)), (2, made.as_entire_binding())], (strides[i], h)); base += strides[i] * h;
        }
        let back = self.device.create_buffer(&wgpu::BufferDescriptor { label: Some("back"), size, usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ, mapped_at_creation: false });
        enc.copy_buffer_to_buffer(&made, 0, &back, 0, size); self.queue.submit([enc.finish()]);
        let (tx, rx) = std::sync::mpsc::channel(); back.slice(..).map_async(wgpu::MapMode::Read, move |r| { let _ = tx.send(r); }); self.waiting.push_back(Waiting { buffer: back, done: rx });
        if self.waiting.len() > 3 { self.pull() } else { Ok(None) }
    }
    /// The next finished frame, waited for; none when all were given back.
    pub fn pull(&mut self) -> Res<Option<Frame>> {
        let Some(w) = self.waiting.pop_front() else { return Ok(None) }; let lost = |e: String| format!("The graphics card stopped: {e}.");
        loop { match w.done.try_recv() { Ok(r) => { r.map_err(|e| lost(e.to_string()))?; break } Err(std::sync::mpsc::TryRecvError::Disconnected) => return Err(lost("no answer".into())), Err(_) => { self.device.poll(wgpu::PollType::Poll).map_err(|e| lost(e.to_string()))?; std::thread::sleep(std::time::Duration::from_micros(200)); } } }
        let m = w.buffer.slice(..).get_mapped_range().map_err(|e| lost(e.to_string()))?; let mut f = Frame::picture(self.out, self.to.width as i32, self.to.height as i32)?; let wide = if self.out_bits > 8 { 2 } else { 1 }; let mut at = 0usize;
        for (i, p) in self.out_parts.iter().enumerate() { let stride = (p.0 * wide).div_ceil(4) as usize * 4; let line = f.raw().linesize[i] as usize; let n = (p.0 * wide) as usize; for y in 0..p.1 as usize { unsafe { std::ptr::copy_nonoverlapping(m[at + y * stride..][..n].as_ptr(), f.raw().data[i].add(y * line), n) } } at += stride * p.1 as usize; }
        drop(m); w.buffer.unmap(); crate::video::paint_tags(&mut f, self.tags); Ok(Some(f))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ff::{AVChromaLocation as L, AVColorPrimaries as Pr, AVColorRange as R, AVColorSpace as M, AVColorTransferCharacteristic as T};
    use mt_task::{shape, way::Way};
    pub(crate) const T709: Tags = Tags { primaries: Pr::AVCOL_PRI_BT709, transfer: T::AVCOL_TRC_BT709, matrix: M::AVCOL_SPC_BT709, range: R::AVCOL_RANGE_MPEG, chroma: L::AVCHROMA_LOC_LEFT };
    type Planes = Vec<Vec<u32>>;
    fn dims(p: P, w: u32, h: u32, i: usize) -> (u32, u32) { let d = unsafe { &*ff::av_pix_fmt_desc_get(p) }; let rgb = d.flags & ff::AV_PIX_FMT_FLAG_RGB as u64 != 0; if !rgb && (i == 1 || i == 2) { (w.div_ceil(1 << d.log2_chroma_w), h.div_ceil(1 << d.log2_chroma_h)) } else { (w, h) } }
    /// Through the card; components in FFmpeg's order of meaning (Y Cb Cr A, or R G B A).
    fn run(from: P, size: (u32, u32), to: P, out: (u32, u32), tags: Tags, turns: u8, dither: bool, color: Option<&qcv_color::Chain>, value: impl Fn(usize, u32, u32) -> u32) -> Planes {
        let look = color.map(|c| mt_task::task::Look { name: "test".into(), chain: qcv_color::model::Stored { chain: qcv_color::model::ClipChain::MinColor(*c), preset: String::new() }.to_map() }); run_with(from, size, to, out, tags, turns, dither, look.as_ref(), value)
    }
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn run_with(from: P, (w, h): (u32, u32), to: P, out: (u32, u32), tags: Tags, turns: u8, dither: bool, look: Option<&mt_task::task::Look>, value: impl Fn(usize, u32, u32) -> u32) -> Planes {
        let picture = Picture { width: w, height: h, pixel_aspect: 1.0, turns }; let picked = Picked { way: Way::Card, width: out.0, height: out.1, place: shape::fit(&picture, out.0, out.1), to_8_bits: true, not_copied: vec![] };
        let at = |f: &mut Frame, p: P, i: usize, x: u32, y: u32| unsafe { let c = &(*ff::av_pix_fmt_desc_get(p)).comp[i]; (f.raw().data[c.plane as usize].offset(y as isize * f.raw().linesize[c.plane as usize] as isize + (x * c.step as u32) as isize + c.offset as isize), c.depth, c.shift) };
        let n = |p: P| unsafe { (*ff::av_pix_fmt_desc_get(p)).nb_components as usize };
        let mut f = Frame::picture(from, w as i32, h as i32).unwrap();
        for i in 0..n(from) { let (cw, ch) = dims(from, w, h, i); for y in 0..ch { for x in 0..cw { let (p, depth, shift) = at(&mut f, from, i, x, y); let v = value(i, x, y) << shift; unsafe { if depth > 8 { (p as *mut u16).write_unaligned(v as u16) } else { *p = v as u8 } } } } }
        let mut c = Card::new(from, &Setup { picture, tags, picked: &picked, encoder: to, dither, color: look }).unwrap(); let r = c.push(&mut f).unwrap(); assert!(r.is_none()); let mut o = c.pull().unwrap().unwrap(); assert!(c.pull().unwrap().is_none());
        let to = planar(to); (0..n(to)).map(|i| { let (cw, ch) = dims(to, out.0, out.1, i); let mut v = vec![]; for y in 0..ch { for x in 0..cw { let (p, depth, _) = at(&mut o, to, i, x, y); v.push(unsafe { if depth > 8 { (p as *const u16).read_unaligned() as u32 } else { *p as u32 } }); } } v }).collect()
    }
    fn noise(i: usize, x: u32, y: u32) -> u32 { let mut v = x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663) ^ (i as u32).wrapping_mul(83_492_791); v ^= v >> 13; v = v.wrapping_mul(0x5bd1_e995); (v ^ (v >> 15)) & 0xffff }
    fn worst(a: &[u32], b: impl Fn(u32, u32) -> f64, w: u32) -> f64 { a.iter().enumerate().map(|(k, v)| (*v as f64 - b(k as u32 % w, k as u32 / w)).abs()).fold(0.0, f64::max) }

    #[test] fn what_does_not_change_is_the_same_number() {
        let v = |i, x, y| 4 + noise(i, x, y) % 1016; let o = run(P::AV_PIX_FMT_YUV422P10LE, (322, 182), P::AV_PIX_FMT_P210LE, (322, 182), T709, 0, false, None, v);
        for (i, p) in o.iter().enumerate() { let w = if i == 0 { 322 } else { 161 }; assert_eq!(worst(p, |x, y| v(i, x, y) as f64, w), 0.0, "component {i}"); }
    }
    #[test] fn ten_bits_to_eight() {
        let v = |i, x, y| 4 + noise(i, x, y) % 1013; let o = run(P::AV_PIX_FMT_YUV420P10LE, (256, 144), P::AV_PIX_FMT_YUV420P, (256, 144), T709, 0, false, None, v);
        for (i, p) in o.iter().enumerate() { let w = if i == 0 { 256 } else { 128 }; assert!(worst(p, |x, y| v(i, x, y) as f64 / 4.0, w) <= 0.5001); }
        // dithered: a shade between two steps comes out right on average; a whole step stays whole
        let o = run(P::AV_PIX_FMT_YUV420P10LE, (256, 144), P::AV_PIX_FMT_YUV420P, (256, 144), T709, 0, true, None, |i, x, _| if i == 0 { if x < 128 { 401 } else { 400 } } else { 512 });
        let half = |from: usize| o[0].chunks(256).flat_map(|r| &r[from..from + 128]).sum::<u32>() as f64 / (128.0 * 144.0); assert!((half(0) - 100.25).abs() < 0.01, "{}", half(0)); assert_eq!(half(128), 100.0); assert!(o[1].iter().all(|v| *v == 128));
    }
    #[test] fn bars_are_pure_black_to_the_edge() {
        let o = run(P::AV_PIX_FMT_YUV422P10LE, (1920, 1080), P::AV_PIX_FMT_YUV420P, (1080, 1920), T709, 0, true, None, |i, _, _| [940, 800, 200][i]);
        assert_eq!(worst(&o[0], |_, y| if (656..1264).contains(&y) { 235.0 } else { 16.0 }, 1080), 0.0); for (i, v) in [(1, 200.0), (2, 50.0)] { assert_eq!(worst(&o[i], |_, y| if (328..632).contains(&y) { v } else { 128.0 }, 540), 0.0); }
        let o = run(P::AV_PIX_FMT_YUV422P10LE, (1080, 1920), P::AV_PIX_FMT_YUV420P, (1920, 1080), T709, 0, true, None, |i, _, _| [940, 800, 200][i]);
        assert_eq!(worst(&o[0], |x, _| if (656..1264).contains(&x) { 235.0 } else { 16.0 }, 1920), 0.0); assert_eq!(worst(&o[1], |x, _| if (328..632).contains(&x) { 200.0 } else { 128.0 }, 960), 0.0);
    }
    #[test] fn a_ramp_stays_where_it_is_when_the_size_changes() {
        // a step for every sample along one axis: a shift of luma or of colour shows as an offset
        for (out, k) in [((960, 540), 2.0), ((480, 270), 4.0), ((2880, 1620), 2.0 / 3.0)] { for upright in [false, true] {
            let o = run(P::AV_PIX_FMT_YUV422P10LE, (1920, 1080), P::AV_PIX_FMT_YUV420P10LE, out, T709, 0, false, None, |_, x, y| 64 + (if upright { y } else { x }).min(900));
            for (i, p) in o.iter().enumerate() {
                let sub = if i == 0 { 1.0 } else { 2.0 }; let (w, h) = (out.0 / sub as u32, out.1 / sub as u32);
                // the output's sample in pixels of the source; then in samples of the source's component: 4:2:2 has half the columns, all the rows
                let src = |n: u32| if upright { (n as f64 * sub + (sub - 1.0) / 2.0 + 0.5) * k - 0.5 } else { ((n as f64 * sub + 0.5) * k - 0.5) / sub };
                let err: Vec<f64> = (0..if upright { h } else { w }).filter(|n| (20.0..860.0).contains(&src(*n))).map(|n| p[if upright { n * w + w / 2 } else { h / 2 * w + n } as usize] as f64 - 64.0 - src(n)).collect();
                assert!(err.len() > 100 && err.iter().all(|e| e.abs() < 0.56), "{out:?} component {i} upright {upright}: {:?}", &err[..6]);
            }
        } }
    }
    #[test] fn turned_as_the_phone_says() {
        let v = |i: usize, x: u32, y: u32| 64 + (noise(i, x, y) % 800);
        for turns in 1..4u8 {
            let (w, h) = (64u32, 36u32); let out = if turns == 2 { (w, h) } else { (h, w) }; let o = run(P::AV_PIX_FMT_YUV444P10LE, (w, h), P::AV_PIX_FMT_YUV444P10LE, out, T709, turns, false, None, v);
            let from = |x: u32, y: u32| match turns { 1 => (y, h - 1 - x), 2 => (w - 1 - x, h - 1 - y), _ => (w - 1 - y, x) }; for i in 0..3 { assert_eq!(worst(&o[i], |x, y| { let (sx, sy) = from(x, y); v(i, sx, sy) as f64 }, out.0), 0.0, "{turns}"); }
        }
    }
    #[test] fn rgb_and_full_range_become_legal() {
        let rgb = |i: usize, x: u32, _y: u32| [[1023, 0, 0], [0, 1023, 0], [0, 0, 1023], [1023, 1023, 1023], [0, 0, 0], [512, 300, 900]][(x / 16) as usize % 6][i];
        let o = run(P::AV_PIX_FMT_GBRP10LE, (96, 32), P::AV_PIX_FMT_YUV444P10LE, (96, 32), Tags { matrix: M::AVCOL_SPC_RGB, range: R::AVCOL_RANGE_JPEG, ..T709 }, 0, false, None, rgb);
        let want = |i: usize, x: u32| { let [r, g, b] = [0, 1, 2].map(|c| rgb(c, x, 0) as f64 / 1023.0); let y = 0.2126 * r + 0.7152 * g + 0.0722 * b; match i { 0 => 64.0 + 876.0 * y, 1 => 512.0 + 896.0 * (b - y) / 1.8556, _ => 512.0 + 896.0 * (r - y) / 1.5748 } };
        for (i, p) in o.iter().enumerate() { assert!(worst(p, |x, _| want(i, x), 96) <= 0.51, "component {i}"); }
        let o = run(P::AV_PIX_FMT_YUV420P, (64, 64), P::AV_PIX_FMT_YUV420P10LE, (64, 64), Tags { range: R::AVCOL_RANGE_JPEG, ..T709 }, 0, false, None, |i, x, _| if i == 0 { if x < 32 { 255 } else { 0 } } else { 128 });
        assert_eq!(worst(&o[0], |x, _| if x < 32 { 940.0 } else { 64.0 }, 64), 0.0); assert!(o[1].iter().all(|v| *v == 512));
    }
    #[test] fn alpha_lies_over_black() {
        let o = run(P::AV_PIX_FMT_YUVA444P10LE, (64, 64), P::AV_PIX_FMT_YUV420P10LE, (64, 64), T709, 0, false, None, |i, x, _| [940, 700, 300, if x < 32 { 0 } else { 1023 }][i]);
        assert_eq!(worst(&o[0], |x, _| if x < 32 { 64.0 } else { 940.0 }, 64), 0.0); assert_eq!((o[1][0], o[1][31]), (512, 700));
        let o = run(P::AV_PIX_FMT_YUVA444P10LE, (64, 64), P::AV_PIX_FMT_YUVA444P10LE, (64, 64), T709, 0, false, None, |i, x, _| [940, 700, 300, x * 16][i]); assert_eq!(worst(&o[3], |x, _| x as f64 * 16.0, 64), 0.0); assert!(o[0].iter().all(|v| *v == 940));
        let o = run(P::AV_PIX_FMT_YUV444P10LE, (64, 64), P::AV_PIX_FMT_YUVA444P10LE, (128, 64), T709, 0, false, None, |_, _, _| 500); assert!(o[3].iter().all(|v| *v == 1023));
    }
    #[test] fn the_colour_chain_is_qcviews() {
        let chain = |name: &str| match qcv_color::model::builtins().into_iter().find(|p| p.name == name).unwrap().stored.chain { qcv_color::model::ClipChain::MinColor(c) => c, _ => unreachable!() };
        for name in ["Rec.709 video", "Apple Log", "P3-D65 PQ master"] {
            let c = chain(name); let blocks = qcv_color::resolve(&c, false); let v = |i: usize, x: u32, y: u32| if i == 0 { 200 + (x / 8) * 60 } else { 440 + (y / 8) * 18 + i as u32 * 10 };
            let o = run(P::AV_PIX_FMT_YUV444P10LE, (64, 64), P::AV_PIX_FMT_YUV444P10LE, (64, 64), T709, 0, false, Some(&c), v); let m = inverse(0.2126, 0.0722); let f = forward(0.2126, 0.0722); let mut off = 0f64;
            for y in 0..64 { for x in 0..64 { let e = [(v(0, x, y) as f32 - 64.0) / 876.0, (v(1, x, y) as f32 - 512.0) / 896.0, (v(2, x, y) as f32 - 512.0) / 896.0]; let dot = |r: &[f32; 3], c: &[f32; 3]| r[0] * c[0] + r[1] * c[1] + r[2] * c[2];
                let lin = qcv_color::apply_cpu(&blocks, [dot(&m[0], &e), dot(&m[1], &e), dot(&m[2], &e)]); let g = lin.map(|v| v.max(0.0).powf(1.0 / 2.4)); for i in 0..3 { let w = (if i == 0 { 64.0 + 876.0 * dot(&f[0], &g) } else { 512.0 + 896.0 * dot(&f[i], &g) }).clamp(4.0, 1019.0); off = off.max((o[i][(y * 64 + x) as usize] as f32 - w).abs() as f64); } } }
            // the chain works in half floats, here as in QCView; on PQ that is up to two steps of ten bits
            assert!(off < 2.1, "{name}: off by {off} of 1023");
        }
    }
}
#[cfg(test)]
mod ocio {
    /// An OCIO chain and a LUT alone come out as OCIO's own processor says, taken for Rec.709 video.
    #[test] fn ocio_and_a_lut_are_ocios() {
        use super::tests::*; use super::*; use mt_task::task::Look; use qcv_color::ocio;
        let cube = std::env::temp_dir().join(format!("mt-card-{}.cube", std::process::id())); let n = 9; let mut t = format!("LUT_3D_SIZE {n}\n"); for b in 0..n { for g in 0..n { for r in 0..n { let f = |v: i32| v as f32 / (n - 1) as f32; t += &format!("{:.6} {:.6} {:.6}\n", f(b) * 0.8 + 0.1, f(g).powf(1.3), f(r) * 0.5); } } } std::fs::write(&cube, t).unwrap();
        let cfg = crate::color::config("ACES_2.0").unwrap(); let view = |v: &str| ocio::Spec { input: "ACEScct".into(), view: v.into(), ..Default::default() };
        let json = |v: &str| Look { name: v.into(), chain: serde_json::json!({ "engine": "ocio", "config": "ACES_2.0", "input": "ACEScct", "view": v }).as_object().cloned().unwrap() };
        let sdr = "ACES 2.0 - SDR 100 nits (Rec.709)";
        // a view for an HDR screen is made at its SDR twin
        let cases = [(json(sdr), ocio::Chain::build(&cfg, &view(sdr)).unwrap()), (json("ACES 2.0 - HDR 1000 nits (Rec.2020)"), ocio::Chain::build(&cfg, &view(sdr)).unwrap()), (Look::lut(&cube.to_string_lossy()), ocio::Chain::build_file(&cube.to_string_lossy()).unwrap())];
        for (look, cpu) in cases {
            let v = |i: usize, x: u32, y: u32| if i == 0 { 120 + (x / 8) * 100 } else { 440 + (y / 8) * 18 + i as u32 * 10 };
            let o = run_with(P::AV_PIX_FMT_YUV444P10LE, (64, 64), P::AV_PIX_FMT_YUV444P10LE, (64, 64), T709, 0, false, Some(&look), v); let m = inverse(0.2126, 0.0722); let f = forward(0.2126, 0.0722); let mut off = 0f64;
            for y in 0..64 { for x in 0..64 { let e = [(v(0, x, y) as f32 - 64.0) / 876.0, (v(1, x, y) as f32 - 512.0) / 896.0, (v(2, x, y) as f32 - 512.0) / 896.0]; let dot = |r: &[f32; 3], c: &[f32; 3]| r[0] * c[0] + r[1] * c[1] + r[2] * c[2];
                let mut px = [dot(&m[0], &e), dot(&m[1], &e), dot(&m[2], &e), 1.0]; cpu.apply_cpu(&mut px); let g = [px[0], px[1], px[2]].map(|v| v.max(0.0).powf(1.0 / 2.4)); for i in 0..3 { let w = (if i == 0 { 64.0 + 876.0 * dot(&f[0], &g) } else { 512.0 + 896.0 * dot(&f[i], &g) }).clamp(4.0, 1019.0); off = off.max((o[i][(y * 64 + x) as usize] as f32 - w).abs() as f64); } } }
            assert!(off < 2.1, "{}: off by {off} of 1023", look.name);
        }
        let _ = std::fs::remove_file(cube);
    }
}
#[cfg(test)]
mod kept {
    /// The second file does not wait for the card again.
    #[test] fn the_card_is_set_up_once() { let t = std::time::Instant::now(); let a = super::ready().unwrap(); let first = t.elapsed(); let t = std::time::Instant::now(); let b = super::ready().unwrap(); assert!(std::sync::Arc::ptr_eq(&a.2, &b.2) && t.elapsed() <= first); }
}
