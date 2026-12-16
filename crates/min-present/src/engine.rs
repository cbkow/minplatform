//! The engine: the fused graph, the stage-2 slot, the shown frame, the held ring, snapshots. Surface-free — the
//! `Presenter` owns the surface; tests run it headless against an offscreen target.
use crate::{frame::*, import::{Imported, Imports}, readback, Error};
use std::{any::Any, collections::VecDeque, sync::Arc, time::Instant};

#[repr(C)] #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct U { fit: [f32; 2], code_max: f32, level_k: f32, full_max: f32, chroma_mid: f32, full_range: f32, kr: f32, kb: f32, src_transfer: f32, src_primaries: f32, out_mode: f32, white: f32, is_rgb: f32, rgb_expand: f32, /// display rotation in quarter turns CW (the sampler inverse-rotates; QCView's `rotatedSrcUv`)
    rot: f32, off: [f32; 2], pad1: [f32; 2],
    /// stage 0, the background (row 153): mode / bounds-mix strength / checker tile px; the media rect in px (y down); the viewport size
    bg: [f32; 4], media: [f32; 4], vp: [f32; 4],
    /// the viewer aids (canon row 204): gain = 2^exposure, 1 / gamma, channel (0 RGB · 1 R · 2 G · 3 B · 4 A · 5 Y), active
    aids: [f32; 4],
    /// stage 0 in dual view: B's media rect in px (zero = none); `bg[3]` is the seam's x (Split wipe: A counts left of it, B from it; < 0 = no seam)
    media_b: [f32; 4],
    /// a raw mosaic's own colour data (`ColorMeta::raw`; bayer.wgsl): [0] = black, 1 / (white - black), the red and the blue
    /// white-balance factor; [1..4] = the rows of the matrix to linear Rec.2020, each row's w = the common clip level.
    /// All zero = none (the values are shown as they are).
    raw: [[f32; 4]; 4] }

/// What a colour chain consumes and produces: linear BT.709 working RGB, or display-encoded RGB with a transfer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Space { Linear, Encoded(Transfer) }

/// Stage 2 — the slot (canon §11.2, row 91): OCIO route A, the baked-LUT route, minColor's WGSL. Runs at the video size on
/// `Rgba16Float` textures the engine owns; `src` is stage 1's output in `input()`'s space, `dst` what the blit reads.
pub trait ColorPass {
    fn input(&self) -> Space;
    fn output(&self) -> Space;
    fn run(&mut self, enc: &mut wgpu::CommandEncoder, src: &wgpu::Texture, dst: &wgpu::Texture);
    /// The waveform wants the source through this chain's INPUT (canon row 203, QCView's scope tiers): turn the tap on / off.
    fn set_scope_tap(&mut self, _on: bool) {}
    /// After `run`: the Input-stage image (linear light) and its matrix to linear Rec.2020 (row-major), when tapped.
    fn scope_tap(&self) -> Option<(wgpu::Texture, [f32; 9])> { None }
}

/// What the waveform draws and where (canon row 203): the card's rect in viewport px, the scale (SDR Y′ −10…110 % / HDR
/// nits 0…peak), the trace brightness.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScopeView { pub rect: [f32; 4], pub hdr: bool, pub peak_nits: f32, pub brightness: f32 }

/// QCView's tap cap: the waveform samples at most 960 columns.
const SCOPE_TAP_W: u32 = 960;
/// The peaks' readback: two 8-byte staging buffers, copied one frame and mapped the next (never a stall). State per buffer:
/// 0 idle · 1 copied (map at the next encode) · 2 mapping · 3 mapped (read it).
struct PeakReader { bufs: [wgpu::Buffer; 2], state: [std::sync::Arc<std::sync::atomic::AtomicU8>; 2], latest: Option<[f32; 2]>, /// a readback in flight when the peaks were reset: it measured the picture before the reset, so it is dropped
    stale: [bool; 2] }
struct Scope { peaks: wgpu::Buffer, reader: PeakReader, hist: wgpu::Buffer, su: wgpu::Buffer, du: wgpu::Buffer, acc: wgpu::ComputePipeline, acc_layout: wgpu::BindGroupLayout, draw: wgpu::RenderPipeline, draw_bind: wgpu::BindGroup, draw_layout: wgpu::BindGroupLayout, tap: Option<(wgpu::Texture, (u32, u32))>, samples: u32 }
/// The identity chain: exercises the three-pass route (stage 1 → slot → blit) with no colour change.
pub struct IdentityColorPass;
impl ColorPass for IdentityColorPass {
    fn input(&self) -> Space { Space::Linear }
    fn output(&self) -> Space { Space::Linear }
    fn run(&mut self, enc: &mut wgpu::CommandEncoder, src: &wgpu::Texture, dst: &wgpu::Texture) {
        enc.copy_texture_to_texture(src.as_image_copy(), dst.as_image_copy(), src.size());
    }
}

/// Stage 3's job on the target (see `stages.wgsl`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum OutMode { /// extended linear, 1.0 = white (EDR surfaces)
    Linear, /// the source's own encoding, untouched (a PQ master on a PQ surface; the snapshot)
    Encoded, /// PQ-encode `white`-relative linear light (PQ surfaces)
    Pq, /// linear clipped to [0, 1] — an sRGB surface encodes in the ROP
    SdrLinear, /// sRGB-encoded here (a plain 8-bit surface)
    SdrEncode }
impl OutMode { fn sel(self) -> f32 { match self { OutMode::Linear => 0.0, OutMode::Encoded => 1.0, OutMode::Pq => 2.0, OutMode::SdrLinear => 3.0, OutMode::SdrEncode => 4.0 } } }
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DisplayMode { pub out: OutMode, /// nits at 1.0 (the SDR reference white; 100 by default)
    pub white: f32 }
impl Default for DisplayMode { fn default() -> Self { DisplayMode { out: OutMode::Linear, white: 100.0 } } }

#[derive(Clone, Copy, Debug)] pub enum Snapshot { /// the source's R'G'B' after the matrix and range only — QCView's `QCV_CAPTURE_PNG` equivalent (identity chain)
    Encoded, /// linear BT.709, 1.0 = white nits
    Linear, /// what the screen gets: the display path 1:1 (the transfer override, bypass-as-stored and stage 3 applied) in the surface's encoding
    Display }

/// QCView's per-clip `TransferOverride` (the Inspector's Transfer chips): how the clip is READ when its tags are missing or wrong.
/// A decode-level fact, not an interpretation — in bypass it only decides SDR vs PQ / HLG / linear decoding (and the scopes); the
/// curve question (sRGB 2.2 vs BT.1886 2.4) belongs to the chain's Input (canon §18.6, 2026-11-07 night).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)] pub enum TransferChoice { #[default] Auto, Sdr709, Pq2020, PqP3, Hlg, Linear }

/// The stage-1 pipelines: QCView's three kernels (planar, biplanar, packed 4444) plus the alpha-plane planar form.
#[derive(Clone, Copy, PartialEq, Eq, Debug)] enum Variant { Planar3, Planar4, Biplanar, Packed, /// one RGBA16F plane (a QCBridge host frame)
    PackedRgba, /// one 16-bit raw mosaic plane, made colour in the shader (ProRes RAW)
    Bayer }
impl Variant { fn textures(self) -> u32 { match self { Variant::Planar3 => 3, Variant::Planar4 => 4, Variant::Biplanar => 2, Variant::Packed | Variant::PackedRgba | Variant::Bayer => 1 } } }
const N_U: usize = 5;   // 0 display · 1 chain-in (1:1) · 2 encoded 1:1 · 3 linear 1:1 · 4 display 1:1 (the display snapshot)

/// QCView's `YuvPlanarDesc` constants for the shader: levels in code values for any depth / alignment, the matrix as Kr / Kb.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Levels { pub code_max: f32, pub level_k: f32, pub full_max: f32, pub chroma_mid: f32, pub full_range: bool, pub kr: f32, pub kb: f32, pub is_rgb: bool, pub rgb_expand: bool }
impl Levels {
    /// `code_bits` = depth + shift (8, 10, 12, 16 …); `bytes` 1 or 2 selects the texture's code_max (255 / 65535).
    pub fn new(code_bits: u32, bytes: u32, full_range: bool, matrix: Matrix) -> Levels {
        let (kr, kb) = matrix.kr_kb();
        Levels { code_max: if bytes == 2 { 65535.0 } else { 255.0 }, level_k: (1u32 << code_bits.saturating_sub(8)) as f32, full_max: ((1u64 << code_bits) - 1) as f32, chroma_mid: (1u32 << (code_bits - 1)) as f32, full_range, kr, kb, is_rgb: matrix == Matrix::Identity, rgb_expand: false }
    }
    /// Float planar RGB (EXR): the samples are already 0..1-ish linear values.
    pub fn float_rgb() -> Levels { Levels { code_max: 1.0, level_k: 1.0, full_max: 1.0, chroma_mid: 0.0, full_range: true, kr: 0.2126, kb: 0.0722, is_rgb: true, rgb_expand: false } }
}
#[derive(Clone, Copy, PartialEq)] struct Base { levels: Levels, meta: ColorMeta }
struct Shown { variant: Variant, binds: Vec<wgpu::BindGroup> }
struct Held { _imp: Imported, _keep: Arc<dyn Any + Send + Sync> }
struct Inter { a: wgpu::Texture, b: wgpu::Texture, bind: wgpu::BindGroup, size: (u32, u32) }

/// The levels, bind variant and per-plane texture formats of a planar layout (shared by the CPU upload and the [`Uploader`]).
fn planar_spec(layout: PlanarLayout, meta: &ColorMeta) -> (Levels, Variant, Vec<wgpu::TextureFormat>) {
    match layout {
        PlanarLayout::Rgb { bytes_per_sample, code_bits, float, alpha, legal_expand } => {
            let mut l = if float { Levels::float_rgb() } else { Levels::new(code_bits, bytes_per_sample, true, Matrix::Identity) };
            l.rgb_expand = legal_expand && !float;
            let f = if float { wgpu::TextureFormat::R16Float } else if bytes_per_sample == 2 { wgpu::TextureFormat::R16Unorm } else { wgpu::TextureFormat::R8Unorm };
            (l, if alpha { Variant::Planar4 } else { Variant::Planar3 }, vec![f; if alpha { 4 } else { 3 }])
        }
        // a host frame: values as sent; `rgb_expand` carries the frame's premultiplied flag to packed_rgba.wgsl (unused there otherwise)
        PlanarLayout::RgbaF16 { premultiplied } => (Levels { rgb_expand: premultiplied, ..Levels::float_rgb() }, Variant::PackedRgba, vec![wgpu::TextureFormat::Rgba16Float]),
        PlanarLayout::Bayer { code_bits } => (Levels::new(code_bits, 2, true, Matrix::Identity), Variant::Bayer, vec![wgpu::TextureFormat::R16Unorm]),
        PlanarLayout::Ycc { bytes_per_sample, code_bits, interleaved_chroma, alpha } => {
            let l = Levels::new(code_bits, bytes_per_sample, meta.range == Range::Full, meta.matrix);
            let (one, two) = if bytes_per_sample == 2 { (wgpu::TextureFormat::R16Unorm, wgpu::TextureFormat::Rg16Unorm) } else { (wgpu::TextureFormat::R8Unorm, wgpu::TextureFormat::Rg8Unorm) };
            if interleaved_chroma { (l, Variant::Biplanar, vec![one, two]) }   // an alpha plane with interleaved chroma has no FFmpeg format
            else if alpha { (l, Variant::Planar4, vec![one; 4]) } else { (l, Variant::Planar3, vec![one; 3]) }
        }
    }
}

/// QCView's GPU upload thread, in wgpu: the device + queue handles (cheap clones, thread-safe) so a producer copies planes
/// into fresh textures on ITS thread; the copies ride the presenter's next submit. [`Engine::uploader`].
#[derive(Clone)]
pub struct Uploader { device: wgpu::Device, queue: wgpu::Queue }
impl Uploader {
    pub fn device(&self) -> &wgpu::Device { &self.device }
    pub fn queue(&self) -> &wgpu::Queue { &self.queue }
    /// `write_texture` parks its copy on the queue's pending-writes encoder, which the NEXT submit carries — from any thread.
    /// Submitting here puts the copies on the uploader's thread, so the presenter's frame never carries them.
    fn flush(&self) { self.queue.submit(std::iter::empty()); let _ = self.device.poll(wgpu::PollType::Poll); }
    /// Copy `planes` into a set made earlier by [`Self::upload`] when it matches (no allocation); false when it does not.
    pub fn write(&self, g: &crate::frame::GpuPlanes, planes: &[crate::frame::Plane], layout: PlanarLayout) -> bool {
        if g.layout != layout || g.textures.len() != planes.len() || g.textures.iter().zip(planes).any(|(t, p)| t.width() != p.width || t.height() != p.height) { return false }
        for (tex, p) in g.textures.iter().zip(planes) {
            self.queue.write_texture(wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, p.bytes(), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(p.pitch), rows_per_image: Some(p.height) }, wgpu::Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 });
        }
        self.flush();
        true
    }
    pub fn upload(&self, planes: &[crate::frame::Plane], layout: PlanarLayout) -> Option<crate::frame::GpuPlanes> {
        let (_, _, fmts) = planar_spec(layout, &ColorMeta::default());
        if planes.len() != fmts.len() { return None }
        let textures = planes.iter().zip(&fmts).map(|(p, f)| {
            let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("plane (uploaded ahead)"), size: wgpu::Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: *f, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
            self.queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, p.bytes(), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(p.pitch), rows_per_image: Some(p.height) }, wgpu::Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 });
            tex
        }).collect();
        self.flush();
        Some(crate::frame::GpuPlanes { textures, layout })
    }
}

/// One picture's part of a dual capture: where it sits (x, y, w, h in capture px), its HDR peak when shown in bypass (the
/// caller's BT.2390), its source size + rotation (a guide's placement).
#[derive(Clone, Copy, Debug)]
pub struct CaptureRegion { pub rect: [u32; 4], pub peak: Option<f32>, pub src: (f64, f64), pub quarters: u8 }
pub struct DualCapture { pub px: Vec<f32>, /// one per pixel (row 223): the pictures' own alpha, 0 in a side-by-side gap
    pub alpha: Vec<f32>, pub w: u32, pub h: u32, pub regions: Vec<CaptureRegion> }

/// QCView's viewer aids (linear_stage.h `ViewerAids` + the stage's gain): inspection only — on the screen pass alone, never in
/// the chain-in, the snapshots or the scopes. Exposure in stops (a gain on the linear output), gamma (> 1 lifts: c^(1/γ)),
/// the channel view (0 RGB · 1 R · 2 G · 3 B · 4 Alpha · 5 Luma).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewerAids { pub exposure: f32, pub gamma: f32, pub channel: u8 }
impl Default for ViewerAids { fn default() -> Self { ViewerAids { exposure: 0.0, gamma: 1.0, channel: 0 } } }
impl ViewerAids {
    pub fn is_identity(&self) -> bool { self.exposure.abs() < 1e-4 && (self.gamma - 1.0).abs() < 1e-4 && self.channel == 0 }
    fn gpu(&self) -> [f32; 4] { [2f32.powf(self.exposure), 1.0 / self.gamma.clamp(0.1, 10.0), self.channel as f32, if self.is_identity() { 0.0 } else { 1.0 }] }
}

/// Where a picture is in a target: its rect (x, y, w, h in px, post-rotation), its source size (unrotated) and quarter turns.
pub type Placement = ([f64; 4], (f64, f64), u8);

pub struct Engine {
    /// No presenter will submit after `show` (a headless engine): flush + maintain per show.
    pub standalone: bool,
    pub device: wgpu::Device, pub queue: wgpu::Queue,
    pub target_format: wgpu::TextureFormat,
    sampler: wgpu::Sampler,
    layouts: Vec<wgpu::BindGroupLayout>, blit_layout: wgpu::BindGroupLayout,   // per Variant
    targets: Vec<wgpu::RenderPipeline>, inters: Vec<wgpu::RenderPipeline>, blit_target: wgpu::RenderPipeline,
    ubufs: Vec<wgpu::Buffer>, blit_ubuf: wgpu::Buffer,
    /// Stage 4: the UI layer's pipeline (blended), its uniform, and the bind group for the overlay texture when one is set.
    overlay_pipeline: wgpu::RenderPipeline, overlay_ubuf: wgpu::Buffer, overlay: Option<wgpu::BindGroup>,
    /// Stage 0: the viewport background under the picture's alpha (row 153): QCView's four modes, the bounds mix per mode, the checker tile in device px.
    bg_pipeline: wgpu::RenderPipeline, bg_ubuf: wgpu::Buffer, bg_bind: wgpu::BindGroup, bg_mode: u8, bg_mix: [f32; 4], ui_scale: f32, aids: ViewerAids, /// the Video emulation (row 246): the chain's SDR picture as an unmanaged Rec.709 desktop shows it; the screen only
    video_emu: bool, /// the extended-linear output's gain (canon row 184: Windows' SDR white ÷ 80)
    out_gain: f32,
    scope: Option<Scope>, scope_view: Option<ScopeView>, /// dual view's waveform tints, A / B (linear RGB; QCView's cyan / orange until the shell sets the theme's)
    side_tints: ([f32; 3], [f32; 3]),
    /// dual view: the two side engines + the compare state (None = single view)
    dual: Option<Box<crate::dual::Dual>>,
    geometry: Geometry,
    transfer_override: TransferChoice,
    video: (u32, u32), viewport: (u32, u32), display: DisplayMode, base: Option<Base>,
    /// Where the video fits inside the viewport (physical px; `None` = the whole viewport): the shell's bands take the rest.
    content: Option<(u32, u32, u32, u32)>,
    /// the picture's place when the host puts it itself (a block of a scrolled page): a rectangle in surface px that may
    /// lie partly or wholly OUTSIDE the surface - the surface's edge cuts it; None = the content rectangle's fit
    place: Option<[f32; 4]>,
    planar_tex: Vec<wgpu::Texture>,
    shown: Option<Shown>, held: VecDeque<Held>, /// uploaded-ahead planes recently bound (kept while the GPU may still sample them)
    gpu_held: VecDeque<std::sync::Arc<crate::frame::GpuPlanes>>, /// the CPU plane textures are what `shown` binds
    planar_bound: bool,
    color_pass: Option<Box<dyn ColorPass>>, inter: Option<Inter>,
    imports: Imports, imports_n: u32,
    /// The last `show`'s import / upload cost on the calling thread, ms.
    pub last_show_ms: f32,
    pub frames_shown: u64, /// when `show` last took a frame (the outputs' shown → ring trace)
    pub last_shown_at: Option<std::time::Instant>,
}

/// The pixel-aspect choice (QCView's Aspect pill, per clip): Square renders the stored pixels untouched (the default —
/// QC-safe), Detected applies the file's SAR, Custom a given ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Par { #[default] Square, Detected, Custom(u32, u32) }
/// Geometry applied in the fit (QCView `effDim` + the rotation swap): PAR widens the larger-pixel axis in STORED space,
/// then the display rotation (`None` = the file's display matrix, `Some(deg)` = forced) swaps the dims for 90 / 270 and
/// the sampler inverse-rotates.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Geometry { pub par: Par, pub rotation: Option<u16> }

const HELD: usize = 3;   // the GPU is ≤ 2 frames behind (frame latency 2); S1's ring

fn make_pipeline(device: &wgpu::Device, shader: &wgpu::ShaderModule, layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat, label: &str) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor { label: Some(label), layout: Some(layout),
        vertex: wgpu::VertexState { module: shader, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some("fs"), targets: &[Some(wgpu::ColorTargetState { format, blend: None, write_mask: wgpu::ColorWrites::ALL })], compilation_options: Default::default() }),
        primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None })
}
fn make_pipeline_blended(device: &wgpu::Device, shader: &wgpu::ShaderModule, layout: &wgpu::PipelineLayout, format: wgpu::TextureFormat, label: &str) -> wgpu::RenderPipeline {
    // premultiplied source over: out = src + dst × (1 − src.a)
    let blend = wgpu::BlendState { color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add }, alpha: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add } };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor { label: Some(label), layout: Some(layout),
        vertex: wgpu::VertexState { module: shader, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
        fragment: Some(wgpu::FragmentState { module: shader, entry_point: Some("fs"), targets: &[Some(wgpu::ColorTargetState { format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })], compilation_options: Default::default() }),
        primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None })
}
fn pass_load<'a>(enc: &'a mut wgpu::CommandEncoder, label: &'static str, view: &'a wgpu::TextureView) -> wgpu::RenderPass<'a> {
    let att = wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store } };
    enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(label), color_attachments: &[Some(att)], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None })
}
fn attach(view: &wgpu::TextureView) -> wgpu::RenderPassColorAttachment<'_> { wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store } } }
/// A capture's clear: TRANSPARENT black, so the picture's own alpha survives the premultiplied blend (screenshots keep it,
/// row 223); the colour is the same as over black.
fn pass_clear_clear<'a>(enc: &'a mut wgpu::CommandEncoder, label: &'static str, view: &'a wgpu::TextureView) -> wgpu::RenderPass<'a> {
    let att = wgpu::RenderPassColorAttachment { view, depth_slice: None, resolve_target: None, ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store } };
    enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(label), color_attachments: &[Some(att)], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None })
}
fn pass<'a>(enc: &'a mut wgpu::CommandEncoder, label: &'static str, view: &'a wgpu::TextureView) -> wgpu::RenderPass<'a> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor { label: Some(label), color_attachments: &[Some(attach(view))], depth_stencil_attachment: None, timestamp_writes: None, occlusion_query_set: None, multiview_mask: None })
}

/// The letterbox fit of `video` inside `content` (or the whole `viewport`) as the fullscreen triangle's NDC scale and
/// offset: `pos = p × scale + offset`. Pure, so the maths is testable without a GPU.
pub fn fit_in(video: (u32, u32), viewport: (u32, u32), content: Option<(u32, u32, u32, u32)>) -> ([f32; 2], [f32; 2]) {
    let (vw, vh) = (video.0.max(1) as f32, video.1.max(1) as f32);
    let (ww, wh) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
    let (cx, cy, cw, ch) = match content { Some((x, y, w, h)) => (x as f32, y as f32, w.max(1) as f32, h.max(1) as f32), None => (0.0, 0.0, ww, wh) };
    let s = if vw / vh > cw / ch { [1.0, (cw / ch) / (vw / vh)] } else { [(vw / vh) / (cw / ch), 1.0] };
    let scale = [s[0] * cw / ww, s[1] * ch / wh];
    let off = [(cx + cw / 2.0) / ww * 2.0 - 1.0, 1.0 - (cy + ch / 2.0) / wh * 2.0];
    (scale, off)
}

/// [`fit_in`] for a rectangle given in signed, fractional surface px (it may lie outside the surface).
pub fn fit_in_place(video: (u32, u32), viewport: (u32, u32), place: [f32; 4]) -> ([f32; 2], [f32; 2]) {
    let (vw, vh) = (video.0.max(1) as f32, video.1.max(1) as f32);
    let (ww, wh) = (viewport.0.max(1) as f32, viewport.1.max(1) as f32);
    let (cx, cy, cw, ch) = (place[0], place[1], place[2].max(1.0), place[3].max(1.0));
    let s = if vw / vh > cw / ch { [1.0, (cw / ch) / (vw / vh)] } else { [(vw / vh) / (cw / ch), 1.0] };
    ([s[0] * cw / ww, s[1] * ch / wh], [(cx + cw / 2.0) / ww * 2.0 - 1.0, 1.0 - (cy + ch / 2.0) / wh * 2.0])
}

/// The features the presenter wants when it can have them: 16-bit norm planes, f32-filterable LUTs (stage 2), timestamps, passthrough shaders (OCIO).
pub(crate) fn wanted_features() -> wgpu::Features { wgpu::Features::TEXTURE_FORMAT_16BIT_NORM | wgpu::Features::FLOAT32_FILTERABLE | wgpu::Features::TIMESTAMP_QUERY | wgpu::Features::PASSTHROUGH_SHADERS }
pub(crate) fn request(instance: &wgpu::Instance, surface: Option<&wgpu::Surface<'_>>) -> Result<(wgpu::Adapter, wgpu::Device, wgpu::Queue), Error> {
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, compatible_surface: surface, force_fallback_adapter: false, apply_limit_buckets: false })).map_err(|_| Error::NoAdapter)?;
    let required_features = adapter.features() & wanted_features();
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { label: Some("min-present"), required_features, ..Default::default() })).map_err(|e| Error::Device(e.to_string()))?;
    Ok((adapter, device, queue))
}

impl Engine {
    pub fn new(device: wgpu::Device, queue: wgpu::Queue, target_format: wgpu::TextureFormat) -> Engine {
        let stages = include_str!("shaders/stages.wgsl");
        let module = |label: &str, body: &str| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(format!("{stages}\n{body}").into()) });
        let bodies = [include_str!("shaders/planar3.wgsl"), include_str!("shaders/planar4.wgsl"), include_str!("shaders/biplanar.wgsl"), include_str!("shaders/packed.wgsl"), include_str!("shaders/packed_rgba.wgsl"), include_str!("shaders/bayer.wgsl")];
        let variants = [Variant::Planar3, Variant::Planar4, Variant::Biplanar, Variant::Packed, Variant::PackedRgba, Variant::Bayer];
        let tex = |b| wgpu::BindGroupLayoutEntry { binding: b, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: true }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None };
        let smp = wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None };
        let ub = |b| wgpu::BindGroupLayoutEntry { binding: b, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None };
        let inter_fmt = wgpu::TextureFormat::Rgba16Float;
        let (mut layouts, mut targets, mut inters) = (vec![], vec![], vec![]);
        for (v, body) in variants.iter().zip(bodies) {
            let n = v.textures();
            let mut entries = vec![smp]; for i in 0..n { entries.push(tex(1 + i)); } entries.push(ub(1 + n));
            let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("stage 1"), entries: &entries });
            let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&layout)], immediate_size: 0 });
            let sh = module(&format!("{v:?}"), body);
            targets.push(make_pipeline_blended(&device, &sh, &pl, target_format, "stage 1+3 → target"));   // over the background by the frame's alpha (row 153)
            inters.push(make_pipeline(&device, &sh, &pl, inter_fmt, "stage 1 → working"));
            layouts.push(layout);
        }
        let blit = module("blit", include_str!("shaders/blit.wgsl"));
        let blit_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("blit"), entries: &[smp, tex(1), ub(2)] });
        let lpl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&blit_layout)], immediate_size: 0 });
        let blit_target = make_pipeline_blended(&device, &blit, &lpl, target_format, "blit→target");
        let bg_sh = module("background", include_str!("shaders/background.wgsl"));
        let bg_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("background"), entries: &[ub(0)] });
        let bg_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&bg_layout)], immediate_size: 0 });
        let bg_pipeline = make_pipeline(&device, &bg_sh, &bg_pl, target_format, "background→target");
        let overlay_sh = module("overlay", include_str!("shaders/overlay.wgsl"));
        let overlay_pipeline = make_pipeline_blended(&device, &overlay_sh, &lpl, target_format, "overlay→target");   // the blit's layout: sampler, one texture, U
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor { label: Some("video"), mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
        let ubuf = |label: &str| device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size: std::mem::size_of::<U>() as u64, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let ubufs = (0..N_U).map(|i| ubuf(&format!("u{i}"))).collect();
        let blit_ubuf = ubuf("u-blit");
        let overlay_ubuf = ubuf("u-overlay");
        let bg_ubuf = ubuf("u-background");
        let bg_bind = device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("background"), layout: &bg_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: bg_ubuf.as_entire_binding() }] });
        // QCView's media-bounds policy: outside the media rect the fill mixes toward Theme.bg by these (black / darkgray / darkChecker / lightChecker); `QCV_BOUNDS_MIX` = one value for all four, or four comma-separated
        let mut bg_mix = [0.0f32, 1.0, 0.7, 0.7];
        if let Ok(env) = std::env::var("QCV_BOUNDS_MIX") { let parts: Vec<f32> = env.split(',').filter_map(|p| p.trim().parse().ok()).map(|v: f32| v.clamp(0.0, 1.0)).collect(); if parts.len() == 1 { bg_mix = [parts[0]; 4]; } else { for (i, v) in parts.iter().take(4).enumerate() { bg_mix[i] = *v; } } log::info!("background: QCV_BOUNDS_MIX override → {bg_mix:?}"); }
        let imports = Imports::new(&device, &queue);
        let e = Engine { device, queue, target_format, sampler, layouts, blit_layout, targets, inters, blit_target, ubufs, blit_ubuf, overlay_pipeline, overlay_ubuf, overlay: None, bg_pipeline, bg_ubuf, bg_bind, bg_mode: 0, bg_mix, ui_scale: 1.0, aids: ViewerAids::default(), video_emu: false, out_gain: 1.0, scope: None, scope_view: None, side_tints: ([0.30, 0.85, 1.0], [1.0, 0.62, 0.25]), dual: None, geometry: Geometry::default(), transfer_override: TransferChoice::Auto,
            video: (0, 0), viewport: (1, 1), display: DisplayMode::default(), base: None, content: None, place: None, planar_tex: vec![], shown: None, held: VecDeque::new(), gpu_held: VecDeque::new(), planar_bound: false, color_pass: None, inter: None, imports, imports_n: 0, last_show_ms: 0.0, frames_shown: 0, last_shown_at: None, standalone: false };
        e.write_overlay_uniform(); e.write_bg_uniform();
        e
    }
    /// An engine with no surface (tests, offscreen renders): the first high-performance adapter.
    pub fn headless(target_format: wgpu::TextureFormat) -> Result<Engine, Error> {
        let instance = crate::presenter::Presenter::instance();   // DX12 on Windows (the hal the zero-copy import needs), the platform default elsewhere
        let (_, device, queue) = request(&instance, None)?;
        let mut e = Engine::new(device, queue, target_format); e.standalone = true;
        Ok(e)
    }
    pub fn zero_copy_available(&self) -> bool { self.imports.available() }
    pub fn set_viewport(&mut self, w: u32, h: u32) { self.viewport = (w.max(1), h.max(1)); self.write_uniforms(); self.relayout_dual(); }
    pub fn viewport(&self) -> (u32, u32) { self.viewport }
    pub fn target_format(&self) -> wgpu::TextureFormat { self.target_format }
    /// The rect the video is letterboxed into (x, y, w, h in physical px within the viewport); `None` = the whole viewport.
    pub fn set_content_rect(&mut self, r: Option<(u32, u32, u32, u32)>) { self.content = r; self.write_uniforms(); self.relayout_dual(); }
    /// Dual view on / off (canon row 150): two side engines on this device draw A and B; this engine keeps the background,
    /// the UI and the waveform. Off drops them (and their frames).
    pub fn set_dual(&mut self, on: bool) {
        if on == self.dual.is_some() { return }
        self.dual = on.then(|| Box::new(crate::dual::Dual::new(&self.device, &self.queue, self.target_format)));
        self.relayout_dual();
    }
    pub fn dual(&self) -> Option<&crate::dual::Dual> { self.dual.as_deref() }
    /// The dual state; call `relayout_dual` after changing its mode / seam.
    pub fn dual_mut(&mut self) -> Option<&mut crate::dual::Dual> { self.dual.as_deref_mut() }
    /// Push this engine's viewport, content rect, display, aids and output gain to the side engines for the current mode.
    pub fn relayout_dual(&mut self) {
        let Some(mut d) = self.dual.take() else { return };
        d.layout(self.viewport, self.content, self.display, self.aids, self.out_gain, self.scope_view);
        self.dual = Some(d);
    }
    pub fn content_rect(&self) -> Option<(u32, u32, u32, u32)> { self.content }
    /// The picture is placed by the host: letterbox-fitted in `r` = (x, y, w, h) surface px, where x and y may be negative
    /// and the rectangle may reach past the surface (minNotes: a video block of a page that scrolls - a block partly out
    /// of view is CUT by the surface's edge, where a content rectangle clamped to the surface would shrink the picture).
    /// None gives the placing back to the content rectangle. QCView does not use it.
    pub fn set_place(&mut self, r: Option<[f32; 4]>) { if self.place != r { self.place = r; self.write_uniforms(); } }
    pub fn video_size(&self) -> (u32, u32) { self.video }
    pub fn set_display(&mut self, d: DisplayMode) { self.display = d; self.write_uniforms(); self.relayout_dual(); }
    pub fn display(&self) -> DisplayMode { self.display }
    pub fn set_color_pass(&mut self, cp: Option<Box<dyn ColorPass>>) { self.color_pass = cp; self.inter = None; self.write_uniforms(); }
    pub fn has_color_pass(&self) -> bool { self.color_pass.is_some() }
    /// Take the slot's pass out (a capture swaps an SDR twin in and puts this one back with `set_color_pass`).
    pub fn take_color_pass(&mut self) -> Option<Box<dyn ColorPass>> { let p = self.color_pass.take(); self.inter = None; self.write_uniforms(); p }
    pub fn has_frame(&self) -> bool { self.shown.is_some() }
    /// Show nothing (a dual side in a gap or past its end: the background shows through).
    pub fn clear_frame(&mut self) { self.shown = None; }
    /// Show nothing and forget the picture's place (an audio-only file — QCView's `clearSourceAState`: with no layout the
    /// whole viewport is the plain fill, no bounds mix; guides and annotations have nothing to fit to).
    pub fn clear_picture(&mut self) { self.shown = None; self.base = None; self.write_bg_uniform(); }
    /// Review (canon row 228, fix 6): the shown frame kept as it is while its source moves on — a GPU-imported frame (the
    /// QCBridge ring's zero-copy slot, which the host rewrites) is copied into textures the engine owns and re-bound; CPU
    /// planes are already the engine's and hold until the next `show`. The picture stays FLOAT and goes through the chain,
    /// so the view can still be adjusted (QCView froze an 8-bit display capture). False when nothing is shown.
    pub fn hold_shown(&mut self) -> bool {
        let Some(shown) = self.shown.as_ref() else { return false };
        if self.planar_bound { return true }
        let Some(g) = self.gpu_held.back().cloned() else { return true };
        let variant = shown.variant;
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("review hold") });
        let owned: Vec<wgpu::Texture> = g.textures.iter().map(|t| {
            let size = wgpu::Extent3d { width: t.width(), height: t.height(), depth_or_array_layers: 1 };
            let o = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("review frame"), size, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: t.format(), usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
            enc.copy_texture_to_texture(t.as_image_copy(), o.as_image_copy(), size);
            o
        }).collect();
        self.queue.submit([enc.finish()]);
        let views: Vec<_> = owned.iter().map(|t| t.create_view(&Default::default())).collect();
        let binds = self.binds(variant, &views);
        self.shown = Some(Shown { variant, binds });
        self.gpu_held.push_back(std::sync::Arc::new(crate::frame::GpuPlanes { textures: owned, layout: g.layout }));
        while self.gpu_held.len() > HELD { self.gpu_held.pop_front(); }
        true
    }
    /// Stage 4: composite `view` (an `Rgba8Unorm` texture at the viewport size — vello's output: sRGB-encoded, straight
    /// alpha) over every `encode` until the next call; `None` removes it. UI white lands on the display's SDR reference
    /// white in every output mode. Call again after the texture is re-created (a resize).
    pub fn set_overlay(&mut self, view: Option<&wgpu::TextureView>) {
        self.overlay = view.map(|v| self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("overlay"), layout: &self.blit_layout, entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(&self.sampler) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(v) },
            wgpu::BindGroupEntry { binding: 2, resource: self.overlay_ubuf.as_entire_binding() }] }));
    }
    pub fn has_overlay(&self) -> bool { self.overlay.is_some() }
    /// The clip's geometry choices (QCView's Aspect + Rotation pills).
    pub fn set_geometry(&mut self, g: Geometry) { if self.geometry != g { self.geometry = g; self.write_uniforms(); } }
    /// The clip's Transfer override (QCView's chips). `Sdr709` reads the pixels as display-referred SDR in 709; the PQ / HLG choices
    /// carry their primaries; `Linear` keeps the tagged primaries.
    pub fn set_transfer_override(&mut self, t: TransferChoice) { if self.transfer_override != t { self.transfer_override = t; self.write_uniforms(); } }
    pub fn transfer_override(&self) -> TransferChoice { self.transfer_override }
    fn effective_meta(&self, m: ColorMeta) -> ColorMeta {
        match self.transfer_override {
            TransferChoice::Auto => m,
            TransferChoice::Sdr709 => ColorMeta { transfer: Transfer::Bt1886, primaries: Primaries::Bt709, ..m },
            TransferChoice::Pq2020 => ColorMeta { transfer: Transfer::Pq, primaries: Primaries::Bt2020, ..m },
            TransferChoice::PqP3 => ColorMeta { transfer: Transfer::Pq, primaries: Primaries::P3D65, ..m },
            TransferChoice::Hlg => ColorMeta { transfer: Transfer::Hlg, primaries: Primaries::Bt2020, ..m },
            TransferChoice::Linear => ColorMeta { transfer: Transfer::Linear, ..m },
        }
    }
    pub fn geometry(&self) -> Geometry { self.geometry }
    /// The rotation in quarter turns CW that applies now (forced, else the frame's display matrix).
    pub fn rotation_quarters(&self) -> u8 {
        let deg = self.geometry.rotation.unwrap_or(self.base.map(|b| b.meta.rotation).unwrap_or(0));
        match deg { 90 => 1, 180 => 2, 270 => 3, _ => 0 }
    }
    /// The dims the picture is fitted with: QCView's `effDim` (PAR widens the larger-pixel axis) then the rotation swap.
    pub fn display_dims(&self) -> (u32, u32) {
        let (w, h) = self.video;
        let (n, d) = match self.geometry.par { Par::Square => (1, 1), Par::Detected => self.base.map(|b| b.meta.sar).unwrap_or((1, 1)), Par::Custom(n, d) => (n, d) };
        let (ew, eh) = if w == 0 || h == 0 || n == 0 || d == 0 || n == d { (w, h) } else if n > d { ((w as f64 * n as f64 / d as f64).round() as u32, h) } else { (w, (h as f64 * d as f64 / n as f64).round() as u32) };
        if self.rotation_quarters() & 1 == 1 { (eh, ew) } else { (ew, eh) }
    }
    /// The viewport background mode (QCView `display/backgroundMode`: 0 Black, 1 DarkGray, 2 DarkChecker, 3 LightChecker).
    /// Show the waveform in `v`'s rect (None hides it; the GPU objects are built on first use).
    pub fn set_scope(&mut self, v: Option<ScopeView>) { if self.scope_view != v { self.scope_view = v; self.relayout_dual(); } }
    pub fn scope_view(&self) -> Option<ScopeView> { self.scope_view }
    /// Dual view's waveform tints for A and B (linear RGB) — the theme's side colours (row 173).
    pub fn set_side_tints(&mut self, a: [f32; 3], b: [f32; 3]) { self.side_tints = (a, b); }
    fn ensure_scope(&mut self) {
        if self.scope.is_some() { return }
        let dev = &self.device;
        let module = dev.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("scope"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/scope.wgsl").into()) });
        let hist = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("scope histogram"), size: 512 * 512 * 4, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let su = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("scope accumulate"), size: 80, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let du = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("scope draw"), size: 96, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let acc_layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("scope accumulate"), entries: &[
            wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 3, visibility: wgpu::ShaderStages::COMPUTE, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let apl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&acc_layout)], immediate_size: 0 });
        let acc = dev.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: Some("scope accumulate"), layout: Some(&apl), module: &module, entry_point: Some("accumulate"), compilation_options: Default::default(), cache: None });
        let draw_layout = dev.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("scope draw"), entries: &[
            wgpu::BindGroupLayoutEntry { binding: 0, visibility: wgpu::ShaderStages::VERTEX_FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 1, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None },
            wgpu::BindGroupLayoutEntry { binding: 2, visibility: wgpu::ShaderStages::FRAGMENT, ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None }, count: None }] });
        let dpl = dev.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: None, bind_group_layouts: &[Some(&draw_layout)], immediate_size: 0 });
        let blend = wgpu::BlendState { color: wgpu::BlendComponent { src_factor: wgpu::BlendFactor::One, dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha, operation: wgpu::BlendOperation::Add }, alpha: wgpu::BlendComponent::OVER };
        let draw = dev.create_render_pipeline(&wgpu::RenderPipelineDescriptor { label: Some("scope draw"), layout: Some(&dpl),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), buffers: &[], compilation_options: Default::default() },
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), targets: &[Some(wgpu::ColorTargetState { format: self.target_format, blend: Some(blend), write_mask: wgpu::ColorWrites::ALL })], compilation_options: Default::default() }),
            primitive: Default::default(), depth_stencil: None, multisample: Default::default(), multiview_mask: None, cache: None });
        let draw_bind = dev.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("scope draw"), layout: &draw_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: du.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: hist.as_entire_binding() }, wgpu::BindGroupEntry { binding: 2, resource: hist.as_entire_binding() }] });
        let peaks = dev.create_buffer(&wgpu::BufferDescriptor { label: Some("scope peaks"), size: 8, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false });
        let stg = |l: &str| dev.create_buffer(&wgpu::BufferDescriptor { label: Some(l), size: 8, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let reader = PeakReader { bufs: [stg("scope peaks a"), stg("scope peaks b")], state: [Default::default(), Default::default()], latest: None, stale: [false; 2] };
        self.scope = Some(Scope { peaks, reader, hist, su, du, acc, acc_layout, draw, draw_bind, draw_layout, tap: None, samples: 1 });
    }
    /// The tap (a texture in linear light + its matrix to linear Rec.2020) → the histogram.
    fn accumulate_scope(&mut self, enc: &mut wgpu::CommandEncoder, tap: &wgpu::Texture, to2020: [f32; 9], v: ScopeView) {
        let s = self.scope.as_mut().unwrap();
        let (tw, th) = (tap.width(), tap.height());
        let gw = tw.min(SCOPE_TAP_W).max(1); let gh = ((th as f64 * gw as f64 / tw.max(1) as f64).round() as u32).max(1);
        s.samples = gw * gh;
        let m = to2020;
        let u: [f32; 20] = [m[0], m[1], m[2], 0.0, m[3], m[4], m[5], 0.0, m[6], m[7], m[8], 0.0, tw as f32, th as f32, gw as f32, gh as f32, if v.hdr { 1.0 } else { 0.0 }, v.peak_nits.clamp(100.0, 10000.0), 100.0, 0.0];
        self.queue.write_buffer(&s.su, 0, bytemuck::cast_slice(&u));
        enc.clear_buffer(&s.hist, 0, None); enc.clear_buffer(&s.peaks, 0, None);
        // the previous frame's copy has been submitted by now: map it
        use std::sync::atomic::Ordering;
        for i in 0..2 { if s.reader.state[i].load(Ordering::Acquire) == 1 { s.reader.state[i].store(2, Ordering::Release); let st = s.reader.state[i].clone(); s.reader.bufs[i].slice(..).map_async(wgpu::MapMode::Read, move |r| st.store(if r.is_ok() { 3 } else { 0 }, Ordering::Release)); } }
        let tv = tap.create_view(&Default::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("scope accumulate"), layout: &s.acc_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&tv) }, wgpu::BindGroupEntry { binding: 1, resource: s.su.as_entire_binding() }, wgpu::BindGroupEntry { binding: 2, resource: s.hist.as_entire_binding() }, wgpu::BindGroupEntry { binding: 3, resource: s.peaks.as_entire_binding() }] });
        { let mut p = enc.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("scope accumulate"), timestamp_writes: None });
          p.set_pipeline(&s.acc); p.set_bind_group(0, &bind, &[]); p.dispatch_workgroups(gw.div_ceil(16), gh.div_ceil(16), 1); }
        if let Some(i) = (0..2).find(|&i| s.reader.state[i].load(Ordering::Acquire) == 0) { enc.copy_buffer_to_buffer(&s.peaks, 0, &s.reader.bufs[i], 0, 8); s.reader.state[i].store(1, Ordering::Release); }
    }
    fn draw_scope(&mut self, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, v: ScopeView) {
        // QCView resolveDraw: a bin holding 1/16384 of the samples reaches 1 − 1/e at brightness 1
        let gain_of = |samples: u32| v.brightness.max(0.01) * 16384.0 / samples.max(1) as f32;
        // dual view: the side engines accumulated A and B; this engine draws them overlaid (QCView: cyan A, orange B)
        let sides = self.dual.as_ref().map(|d| (d.a.scope.as_ref().filter(|_| d.a.has_frame()).map(|s| (s.hist.clone(), s.samples)), d.b.scope.as_ref().filter(|_| d.b.has_frame()).map(|s| (s.hist.clone(), s.samples))));
        if sides.is_some() { self.ensure_scope(); }
        let Some(s) = self.scope.as_ref() else { return };
        let (bind, n, g0, g1) = match sides {
            None => (None, 1.0, gain_of(s.samples), 0.0),
            Some((None, None)) => return,
            Some((Some(a), None)) | Some((None, Some(a))) => (Some(self.scope_bind(&a.0, &a.0)), 1.0, gain_of(a.1), 0.0),
            Some((Some(a), Some(b))) => (Some(self.scope_bind(&a.0, &b.0)), 2.0, gain_of(a.1), gain_of(b.1)),
        };
        let s = self.scope.as_ref().unwrap();
        let (ca, cb) = self.side_tints;
        let u: [f32; 24] = [v.rect[0], v.rect[1], v.rect[2], v.rect[3], self.viewport.0 as f32, self.viewport.1 as f32, 0.0, 0.0, g0, if v.hdr { 1.0 } else { 0.0 }, v.peak_nits, self.out_gain, n, g1, 0.0, 0.0, ca[0], ca[1], ca[2], 1.0, cb[0], cb[1], cb[2], 1.0];
        self.queue.write_buffer(&s.du, 0, bytemuck::cast_slice(&u));
        let mut p = pass_load(enc, "scope draw", target); p.set_pipeline(&s.draw); p.set_bind_group(0, bind.as_ref().unwrap_or(&s.draw_bind), &[]); p.draw(0..6, 0..1);
    }
    fn scope_bind(&self, a: &wgpu::Buffer, b: &wgpu::Buffer) -> wgpu::BindGroup {
        let s = self.scope.as_ref().unwrap();
        self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("scope draw dual"), layout: &s.draw_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: s.du.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: a.as_entire_binding() }, wgpu::BindGroupEntry { binding: 2, resource: b.as_entire_binding() }] })
    }
    /// The newest frame's waveform peaks (QCView's ScopePeaks): the level (Y′ 0..1 on SDR, nits on HDR) and the brightest channel
    /// (encoded 0..1 on SDR, nits on HDR) — read a frame or two late, never by stalling. None until one has landed.
    pub fn scope_peaks(&mut self) -> Option<[f32; 2]> {
        use std::sync::atomic::Ordering;
        let _ = self.device.poll(wgpu::PollType::Poll);
        let s = self.scope.as_mut()?;
        for i in 0..2 { if s.reader.state[i].load(Ordering::Acquire) == 3 {
            { let v = s.reader.bufs[i].slice(..).get_mapped_range(); if let Ok(v) = v && !s.reader.stale[i] { let u: &[u32] = bytemuck::cast_slice(&v); s.reader.latest = Some([f32::from_bits(u[0]), f32::from_bits(u[1])]); } }
            s.reader.bufs[i].unmap(); s.reader.stale[i] = false; s.reader.state[i].store(0, Ordering::Release);
        } }
        s.reader.latest
    }
    /// Forget the last peaks (a new clip: QCView resets the readout per load).
    pub fn reset_scope_peaks(&mut self) { if let Some(s) = self.scope.as_mut() { s.reader.latest = None; for i in 0..2 { s.reader.stale[i] = s.reader.state[i].load(std::sync::atomic::Ordering::Acquire) != 0; } } }
    /// The waveform's last histogram (512 × 512, row 0 = the top of the scale) — tests and probes.
    #[doc(hidden)] pub fn scope_counts(&self) -> Option<Vec<u32>> { let s = self.scope.as_ref()?; let b = readback::read_buffer(&self.device, &self.queue, &s.hist, 512 * 512 * 4); Some(bytemuck::cast_slice(&b).to_vec()) }
    /// The viewer aids on the screen pass (a uniform write).
    /// The Video emulation on the screen pass (row 246). It acts only where a colour chain renders the picture: with no chain
    /// an SDR source is already shown as stored (row 180), and a capture / an output never carries it.
    pub fn set_video_emulation(&mut self, on: bool) { if on != self.video_emu { self.video_emu = on; self.write_uniforms(); } }
    pub fn video_emulation(&self) -> bool { self.video_emu }
    pub fn set_viewer_aids(&mut self, a: ViewerAids) { if a != self.aids { self.aids = a; self.write_uniforms(); self.relayout_dual(); } }
    pub fn viewer_aids(&self) -> ViewerAids { self.aids }
    /// Scale the screen's extended-linear output (Windows scRGB: 1.0 = 80 nits, so SDR white needs the user's SDR level ÷ 80).
    /// The screen pass only — snapshots and the waveform never see it.
    pub fn set_output_gain(&mut self, g: f32) { let g = if g.is_finite() && g > 0.0 { g } else { 1.0 }; if (g - self.out_gain).abs() > 1e-4 { self.out_gain = g; self.write_uniforms(); self.relayout_dual(); } }
    pub fn output_gain(&self) -> f32 { self.out_gain }

    pub fn set_background(&mut self, mode: u8) { self.bg_mode = mode.min(3); self.write_bg_uniform(); }
    pub fn background(&self) -> u8 { self.bg_mode }
    /// The window's scale factor: the checker tile is 32 DEVICE pixels (QCView's Metal path passes the contentsScale-aware size).
    pub fn set_ui_scale(&mut self, scale: f32) { self.ui_scale = scale.max(0.5); self.write_bg_uniform(); }
    /// Where the picture is on screen (x, y, w, h in viewport px, post-rotation), with its source size (unrotated) and quarter
    /// turns — what picture-space overlays (safety guides, annotations: rows 210 / 215) fit to. None with no frame.
    pub fn picture_placement(&self) -> Option<Placement> {
        self.base?;
        let r = self.media_rect_px();
        Some(([r[0] as f64, r[1] as f64, r[2] as f64, r[3] as f64], (self.video.0 as f64, self.video.1 as f64), self.rotation_quarters()))
    }
    /// The media rect in viewport px (x, y, w, h; y down) from the fit; the whole viewport when nothing is shown (QCView: no layout → everything "inside").
    fn media_rect_px(&self) -> [f32; 4] {
        let (vw, vh) = (self.viewport.0 as f32, self.viewport.1 as f32);
        if self.base.is_none() { return [0.0, 0.0, vw, vh] }
        let (fit, off) = fit_in(self.display_dims(), self.viewport, self.content);
        let x0 = (off[0] - fit[0] + 1.0) * 0.5 * vw; let x1 = (off[0] + fit[0] + 1.0) * 0.5 * vw;
        let y0 = (1.0 - (off[1] + fit[1])) * 0.5 * vh; let y1 = (1.0 - (off[1] - fit[1])) * 0.5 * vh;
        [x0.round(), y0.round(), (x1 - x0).round(), (y1 - y0).round()]
    }
    fn write_bg_uniform(&self) {
        let out = if self.display.out == OutMode::Encoded { OutMode::Pq } else { self.display.out };
        let m = self.bg_mode as usize;
        // dual view: the footprint is the two pictures' own rects per compare mode (QCView's `insideMedia`), not this engine's
        let (media, media_b, seam) = match self.dual.as_ref() { Some(d) => d.media_rects(), None => (self.media_rect_px(), [0.0; 4], -1.0) };
        self.queue.write_buffer(&self.bg_ubuf, 0, bytemuck::bytes_of(&U { fit: [1.0, 1.0], off: [0.0, 0.0], pad1: [self.out_gain, 0.0], aids: [1.0, 1.0, 0.0, 0.0], code_max: 1.0, level_k: 1.0, full_max: 1.0, chroma_mid: 0.0, full_range: 1.0, kr: 0.2126, kb: 0.0722, src_transfer: 0.0, src_primaries: 0.0, out_mode: out.sel(), white: self.display.white, is_rgb: 0.0, rgb_expand: 0.0, rot: 0.0,
            bg: [self.bg_mode as f32, self.bg_mix[m], 32.0 * self.ui_scale, seam], media, vp: [self.viewport.0 as f32, self.viewport.1 as f32, 0.0, 0.0], media_b, raw: [[0.0; 4]; 4] }));
    }
    fn write_overlay_uniform(&self) {
        // the UI never passes through "encoded": a PQ-master-on-PQ-surface passthrough still PQ-encodes the UI's linear light
        let out = if self.display.out == OutMode::Encoded { OutMode::Pq } else { self.display.out };
        self.queue.write_buffer(&self.overlay_ubuf, 0, bytemuck::bytes_of(&U { fit: [1.0, 1.0], off: [0.0, 0.0], pad1: [self.out_gain, 0.0], aids: [1.0, 1.0, 0.0, 0.0], code_max: 1.0, level_k: 1.0, full_max: 1.0, chroma_mid: 0.0, full_range: 1.0, kr: 0.2126, kb: 0.0722, src_transfer: 0.0, src_primaries: 0.0, out_mode: out.sel(), white: self.display.white, is_rgb: 0.0, rgb_expand: 0.0, rot: 0.0, bg: [0.0; 4], media: [0.0; 4], vp: [0.0; 4], media_b: [0.0; 4], raw: [[0.0; 4]; 4] }));
    }
    #[cfg(windows)]
    /// The `ID3D12Device` for a D3D12VA decoder context (one reference added for the caller).
    pub fn dx12_device_raw(&self) -> Option<*mut std::ffi::c_void> { crate::import::dx12::Dx12Import::raw_device(&self.device) }

    /// Upload / import `frame` and make it the one every `encode` draws until the next `show`.
    /// The handle a producer uploads planes ahead with ([`Uploader`]).
    pub fn uploader(&self) -> Uploader { Uploader { device: self.device.clone(), queue: self.queue.clone() } }
    pub fn show(&mut self, frame: &Frame) -> Result<(), Error> {
        let t = Instant::now();
        if self.video != (frame.width, frame.height) { self.video = (frame.width, frame.height); self.base = None; self.inter = None; }
        match &frame.pixels {
            Pixels::Native(nf) => {
                let imp = self.imports.import(&self.device, nf.handle)?;
                let mut meta = frame.meta;
                if let Some(m) = imp.matrix { meta.matrix = m; }   // the buffer's attachments win over the stream tags (QCView's bridge)
                if let Some(t) = imp.transfer { meta.transfer = t; }
                let full_range = if frame.meta.range_forced { frame.meta.range == Range::Full } else { imp.full_range.unwrap_or(frame.meta.range == Range::Full) };
                self.set_base(Base { levels: Levels::new(imp.code_bits, if imp.code_bits > 8 { 2 } else { 1 }, full_range, meta.matrix), meta });
                let variant = if imp.packed { Variant::Packed } else { match imp.textures.len() { 3 => Variant::Planar3, 4 => Variant::Planar4, _ => Variant::Biplanar } };   // the Vulkan bridge hands planar sets (S6)
                let views: Vec<_> = imp.textures.iter().map(|t| t.create_view(&Default::default())).collect();
                let binds = self.binds(variant, &views);
                self.shown = Some(Shown { variant, binds });
                self.held.push_back(Held { _imp: imp, _keep: nf.keep.clone() });
                while self.held.len() > HELD { self.held.pop_front(); }
                self.imports_n += 1; if self.imports_n % 60 == 0 { self.imports.flush(); }
            }
            Pixels::Gpu(g) => {
                let (levels, variant, _) = planar_spec(g.layout, &frame.meta);
                let views: Vec<_> = g.textures.iter().map(|t| t.create_view(&Default::default())).collect();
                let binds = self.binds(variant, &views);
                self.set_base(Base { levels, meta: frame.meta });
                self.shown = Some(Shown { variant, binds });
                self.gpu_held.push_back(g.clone()); while self.gpu_held.len() > HELD { self.gpu_held.pop_front(); }   // alive until the ring has moved on
                self.planar_bound = false;   // the CPU planes are kept (a miss falls back without reallocating) but must re-bind
            }
            Pixels::Planar { planes, layout } => {
                let (levels, variant, fmts) = planar_spec(*layout, &frame.meta);
                if planes.len() != fmts.len() { return Err(Error::Import(format!("{} planes for {variant:?}", planes.len()))) }
                let same = self.planar_tex.len() == planes.len() && self.planar_tex.iter().zip(planes).zip(&fmts).all(|((t, p), f)| t.format() == *f && t.width() == p.width && t.height() == p.height);
                if !same {
                    self.planar_tex = planes.iter().zip(&fmts).map(|(p, f)| self.device.create_texture(&wgpu::TextureDescriptor { label: Some("plane"), size: wgpu::Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: *f, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] })).collect();
                }
                for (tex, p) in self.planar_tex.iter().zip(planes) {
                    self.queue.write_texture(wgpu::TexelCopyTextureInfo { texture: tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, p.bytes(), wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(p.pitch), rows_per_image: Some(p.height) }, wgpu::Extent3d { width: p.width, height: p.height, depth_or_array_layers: 1 });
                }
                self.set_base(Base { levels, meta: frame.meta });
                if !same || !self.planar_bound || self.shown.as_ref().map(|s| s.variant != variant).unwrap_or(true) {
                    self.planar_bound = true;
                    let views: Vec<_> = self.planar_tex.iter().map(|t| t.create_view(&Default::default())).collect();
                    let binds = self.binds(variant, &views);
                    self.shown = Some(Shown { variant, binds });
                }
            }
        }
        // `write_texture` queues its copy (and a wgpu-owned staging buffer) on the queue's pending-writes encoder, which only a
        // `submit` flushes and only a maintain reclaims. A window's draw submits every refresh; a headless engine showing
        // without drawing never did (4 GB after 120 software 4K shows). An empty submit + poll here keeps staging at one frame.
        if self.standalone { self.queue.submit(std::iter::empty()); let _ = self.device.poll(wgpu::PollType::Poll); }
        self.frames_shown += 1; self.last_shown_at = Some(std::time::Instant::now());
        self.last_show_ms = t.elapsed().as_secs_f32() * 1000.0;
        Ok(())
    }
    fn set_base(&mut self, b: Base) {
        let changed = self.base != Some(b);
        if changed { self.base = Some(b); self.write_uniforms(); }
    }
    fn fit(&self) -> [f32; 2] { match self.place { Some(p) => fit_in_place(self.display_dims(), self.viewport, p).0, None => fit_in(self.display_dims(), self.viewport, self.content).0 } }
    fn offset(&self) -> [f32; 2] { match self.place { Some(p) => fit_in_place(self.display_dims(), self.viewport, p).1, None => fit_in(self.display_dims(), self.viewport, self.content).1 } }
    fn write_uniforms(&self) {
        self.write_overlay_uniform(); self.write_bg_uniform();
        let Some(b) = self.base else { return };
        let meta = self.effective_meta(b.meta);
        let (trc, _, prim) = meta.selectors();
        let l = b.levels;
        let raw = match meta.raw { Some(r) => { let (m, c) = (r.to_rec2020, r.clip()); [[r.black, 1.0 / (r.white - r.black).max(1e-6), r.wb[0], r.wb[1]], [m[0], m[1], m[2], c], [m[3], m[4], m[5], c], [m[6], m[7], m[8], c]] } None => [[0.0; 4]; 4] };
        let u = |fit: [f32; 2], off: [f32; 2], out: OutMode| U { raw, fit, off, pad1: [0.0, 0.0], aids: [1.0, 1.0, 0.0, 0.0], code_max: l.code_max, level_k: l.level_k, full_max: l.full_max, chroma_mid: l.chroma_mid, full_range: l.full_range as u8 as f32, kr: l.kr, kb: l.kb, src_transfer: trc, src_primaries: prim, out_mode: out.sel(), white: self.display.white, is_rgb: l.is_rgb as u8 as f32, rgb_expand: l.rgb_expand as u8 as f32, rot: 0.0, bg: [0.0; 4], media: [0.0; 4], vp: [0.0; 4], media_b: [0.0; 4] };
        // a PQ master on a PQ surface passes through encoded — bit-exact, no EOTF round trip
        let display_out = if self.display.out == OutMode::Pq && meta.transfer == Transfer::Pq { OutMode::Encoded } else { self.display.out };
        let chain_in = match self.color_pass.as_ref().map(|c| c.input()) { Some(Space::Encoded(_)) => OutMode::Encoded, _ => OutMode::Linear };
        let rot = self.rotation_quarters() as f32;
        let mut sets = [u(self.fit(), self.offset(), display_out), u([1.0, 1.0], [0.0, 0.0], chain_in), u([1.0, 1.0], [0.0, 0.0], OutMode::Encoded), u([1.0, 1.0], [0.0, 0.0], OutMode::Linear), u([1.0, 1.0], [0.0, 0.0], display_out)];
        sets[0].rot = rot; sets[0].aids = self.aids.gpu(); sets[0].pad1 = [self.out_gain, 0.0];
        // BYPASS = AS STORED (canon row 180, QCView's rule): with no chain engaged, display-referred SDR (sRGB / BT.1886 tags) is
        // linearised with the sRGB EOTF so the surface's encode is a no-op and the screen shows the stored values — on the EDR
        // layer as on an 8-bit sRGB surface. NOT a transfer opinion: the 2.2-vs-2.4 question is the chain's Input, which still
        // receives the tagged transfer (set 1). PQ / HLG / linear sources decode to nits as before (the open point, §18.6).
        if self.color_pass.is_none() && matches!(meta.transfer, Transfer::Srgb | Transfer::Bt1886) { sets[0].src_transfer = 0.0; sets[4].src_transfer = 0.0; }
        for (buf, v) in self.ubufs.iter().zip(sets.iter()) { self.queue.write_buffer(buf, 0, bytemuck::bytes_of(v)); }
        // the blit reads the chain's output space (linear, or encoded with a transfer)
        let in_trc = match self.color_pass.as_ref().map(|c| c.output()) { Some(Space::Encoded(t)) => ColorMeta { transfer: t, ..Default::default() }.selectors().0, _ => 4.0 };
        let blit_out = if display_out == OutMode::Encoded { OutMode::Pq } else { display_out };
        let rotq = self.rotation_quarters() as f32;
        self.queue.write_buffer(&self.blit_ubuf, 0, bytemuck::bytes_of(&U { fit: self.fit(), off: self.offset(), pad1: [self.out_gain, if self.video_emu { 1.0 } else { 0.0 }], aids: self.aids.gpu(), code_max: 1.0, level_k: 1.0, full_max: 1.0, chroma_mid: 0.0, full_range: 1.0, kr: 0.2126, kb: 0.0722, src_transfer: in_trc, src_primaries: 0.0, out_mode: blit_out.sel(), white: self.display.white, is_rgb: 1.0, rgb_expand: 0.0, rot: rotq, bg: [0.0; 4], media: [0.0; 4], vp: [0.0; 4], media_b: [0.0; 4], raw: [[0.0; 4]; 4] }));
    }
    fn binds(&self, variant: Variant, views: &[wgpu::TextureView]) -> Vec<wgpu::BindGroup> {
        let (layout, ub) = (&self.layouts[variant as usize], 1 + variant.textures());
        self.ubufs.iter().map(|u| {
            let mut e = vec![wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(&self.sampler) }];
            for (i, v) in views.iter().enumerate() { e.push(wgpu::BindGroupEntry { binding: 1 + i as u32, resource: wgpu::BindingResource::TextureView(v) }); }
            e.push(wgpu::BindGroupEntry { binding: ub, resource: u.as_entire_binding() });
            self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("video"), layout, entries: &e })
        }).collect()
    }
    fn target_pipeline(&self, v: Variant) -> &wgpu::RenderPipeline { &self.targets[v as usize] }
    fn inter_pipeline(&self, v: Variant) -> &wgpu::RenderPipeline { &self.inters[v as usize] }
    fn ensure_inter(&mut self) {
        if self.inter.as_ref().map(|i| i.size == self.video).unwrap_or(false) { return }
        let mk = |label: &str| self.device.create_texture(&wgpu::TextureDescriptor { label: Some(label), size: wgpu::Extent3d { width: self.video.0.max(1), height: self.video.1.max(1), depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
        let (a, b) = (mk("working-in"), mk("working-out"));
        let bv = b.create_view(&Default::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor { label: Some("blit"), layout: &self.blit_layout, entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::Sampler(&self.sampler) }, wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&bv) }, wgpu::BindGroupEntry { binding: 2, resource: self.blit_ubuf.as_entire_binding() }] });
        self.inter = Some(Inter { a, b, bind, size: self.video });
    }
    /// Draw the shown frame into `target` (the surface or any `target_format` texture): one fused pass, or stage 1 →
    /// the chain → the blit when a `ColorPass` is bound. Black when nothing is shown.
    pub fn encode(&mut self, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        self.encode_video(enc, target);
        if let Some(bg) = &self.overlay {
            let mut p = pass_load(enc, "stage 4 overlay", target); p.set_pipeline(&self.overlay_pipeline); p.set_bind_group(0, bg, &[]); p.draw(0..6, 0..1);
        }
        // the waveform over the UI, in its card (row 203)
        if let (Some(v), true) = (self.scope_view, self.shown.is_some() || self.dual.is_some()) { self.draw_scope(enc, target, v); }
    }
    fn encode_video(&mut self, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView) {
        // stage 0: the background over the whole viewport (clears it); the picture passes load and blend over it
        if self.dual.is_some() { self.write_bg_uniform(); }   // the sides' frames, the mode and the seam move the footprint with no call into this engine
        { let mut p = pass(enc, "stage 0 background", target); p.set_pipeline(&self.bg_pipeline); p.set_bind_group(0, &self.bg_bind, &[]); p.draw(0..6, 0..1); }
        // dual view (row 150 / 173): the two side engines draw the pictures; this engine keeps the window's own layers
        if let Some(mut d) = self.dual.take() { d.encode(enc, target); self.dual = Some(d); return }
        self.encode_picture(enc, target, None);
    }
    /// The picture alone (no background) into `target`, optionally cut to `scissor` (x, y, w, h px) — a dual side's draw.
    pub fn encode_picture(&mut self, enc: &mut wgpu::CommandEncoder, target: &wgpu::TextureView, scissor: Option<[u32; 4]>) {
        let Some(variant) = self.shown.as_ref().map(|s| s.variant) else { return };
        if self.color_pass.is_some() {
            self.ensure_inter();
            let shown = self.shown.as_ref().unwrap(); let inter = self.inter.as_ref().unwrap();
            let av = inter.a.create_view(&Default::default());
            { let mut p = pass(enc, "stage 1", &av); p.set_pipeline(self.inter_pipeline(variant)); p.set_bind_group(0, &shown.binds[1], &[]); p.draw(0..6, 0..1); }
            let scope = self.scope_view;
            self.color_pass.as_mut().unwrap().set_scope_tap(scope.is_some());
            let Inter { a, b, .. } = self.inter.as_ref().unwrap();
            self.color_pass.as_mut().unwrap().run(enc, a, b);
            if let Some(v) = scope {
                self.ensure_scope();
                // the chain's Input-stage image (QCView's scope reads the source through the Input, never the view)
                if let Some((tap, m)) = self.color_pass.as_ref().unwrap().scope_tap() { self.accumulate_scope(enc, &tap, m, v); }
            }
            let Inter { bind, .. } = self.inter.as_ref().unwrap();
            let mut p = pass_load(enc, "stage 3", target); if let Some(s) = scissor { p.set_scissor_rect(s[0], s[1], s[2].max(1), s[3].max(1)); } p.set_pipeline(&self.blit_target); p.set_bind_group(0, bind, &[]); p.draw(0..6, 0..1);
        } else {
            if let Some(v) = self.scope_view {
                // bypass: stage 1's decode of the file's tags (QCView's Assumed tier), linear Rec.709, at the tap's size
                self.ensure_scope();
                let (w, h) = self.video; let tw = w.min(SCOPE_TAP_W).max(1); let th = ((h as f64 * tw as f64 / w.max(1) as f64).round() as u32).max(1);
                let s = self.scope.as_mut().unwrap();
                if s.tap.as_ref().map(|t| t.1) != Some((tw, th)) { s.tap = Some((self.device.create_texture(&wgpu::TextureDescriptor { label: Some("scope tap"), size: wgpu::Extent3d { width: tw, height: th, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] }), (tw, th))); }
                let tap = s.tap.as_ref().unwrap().0.clone();
                { let tv = tap.create_view(&Default::default()); let shown = self.shown.as_ref().unwrap(); let mut p = pass(enc, "scope tap", &tv); p.set_pipeline(self.inter_pipeline(variant)); p.set_bind_group(0, &shown.binds[3], &[]); p.draw(0..6, 0..1); }
                const REC709_TO_2020: [f32; 9] = [0.6274040, 0.3292820, 0.0433136, 0.0690970, 0.9195400, 0.0113612, 0.0163916, 0.0880132, 0.8955950];
                self.accumulate_scope(enc, &tap, REC709_TO_2020, v);
            }
            let shown = self.shown.as_ref().unwrap();
            let mut p = pass_load(enc, "present", target); if let Some(s) = scissor { p.set_scissor_rect(s[0], s[1], s[2].max(1), s[3].max(1)); } p.set_pipeline(self.target_pipeline(variant)); p.set_bind_group(0, &shown.binds[0], &[]); p.draw(0..6, 0..1);
        }
    }
    /// Render the shown frame 1:1 at the video size into an `Rgba16Float` texture and read it back (RGBA f32).
    pub fn snapshot(&mut self, which: Snapshot) -> Result<(Vec<f32>, u32, u32), Error> {
        // with a chain bound, the display snapshot is the chain's output 1:1 (stage 1 → the slot), read straight from the
        // working texture: on the linear surface the screen pass adds only the fit (and, later, the viewer aids)
        if matches!(which, Snapshot::Display) && self.color_pass.is_some() {
            let variant = self.shown.as_ref().ok_or(Error::NoFrame)?.variant;
            self.ensure_inter();
            let mut enc = self.device.create_command_encoder(&Default::default());
            { let shown = self.shown.as_ref().unwrap(); let av = self.inter.as_ref().unwrap().a.create_view(&Default::default());
              let mut p = pass(&mut enc, "snapshot stage 1", &av); p.set_pipeline(self.inter_pipeline(variant)); p.set_bind_group(0, &shown.binds[1], &[]); p.draw(0..6, 0..1); }
            let Inter { a, b, .. } = self.inter.as_ref().unwrap();
            self.color_pass.as_mut().unwrap().run(&mut enc, a, b);
            self.queue.submit([enc.finish()]);
            let (w, h) = self.video;
            return Ok((readback::read_rgba16f(&self.device, &self.queue, &self.inter.as_ref().unwrap().b, w, h), w, h));
        }
        let shown = self.shown.as_ref().ok_or(Error::NoFrame)?;
        let (w, h) = self.video;
        let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("snapshot"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
        let view = tex.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        { let mut p = pass(&mut enc, "snapshot", &view); p.set_pipeline(self.inter_pipeline(shown.variant)); p.set_bind_group(0, &shown.binds[match which { Snapshot::Encoded => 2, Snapshot::Linear => 3, Snapshot::Display => 4 }], &[]); p.draw(0..6, 0..1); }
        self.queue.submit([enc.finish()]);
        Ok((readback::read_rgba16f(&self.device, &self.queue, &tex, w, h), w, h))
    }
    /// The picture is HDR on screen without a chain (a PQ / HLG source in bypass): its peak in nits (a capture tone-maps it,
    /// row 216); None when a chain renders it or it is SDR.
    /// The shown frame's colour tags after the clip's Transfer choice (what stage 1 decodes with) — a thumbnail is tagged the same.
    pub fn shown_meta(&self) -> Option<ColorMeta> { self.base.map(|b| self.effective_meta(b.meta)) }
    pub fn bypass_hdr_peak(&self) -> Option<f32> {
        if self.color_pass.is_some() { return None }
        let m = self.effective_meta(self.base?.meta);
        matches!(m.transfer, Transfer::Pq | Transfer::Hlg).then_some(1000.0)
    }
    /// The size a capture is made at: the display size, brought down in proportion when a side is longer than the device's
    /// largest texture. (A 5040 x 3780 anamorphic picture shown at its 2:1 pixel aspect is 10080 wide; the device's limit
    /// is 8192, and the capture's texture was refused - the application ended on the first note drawn, 2026-11-18.)
    pub fn capture_dims(&self) -> (u32, u32) {
        let (w, h) = self.display_dims(); let (w, h) = (w.max(1), h.max(1));
        let lim = self.device.limits().max_texture_dimension_2d.max(1);
        if w <= lim && h <= lim { return (w, h) }
        let k = lim as f64 / w.max(h) as f64;
        (((w as f64 * k).floor() as u32).clamp(1, lim), ((h as f64 * k).floor() as u32).clamp(1, lim))
    }
    /// A CAPTURE (canon row 216): the shown frame at its display size (pixel aspect + rotation applied) through the same
    /// passes as the screen — stage 1 with the clip's overrides, the colour chain, and (when `aids`) the viewer aids — but no
    /// output gain (Windows' SDR white is the screen's business), no background, no UI, no waveform; over black. Returns
    /// linear-light RGB f32 (1.0 = SDR white; values above 1 = HDR the caller maps for its SDR file), w, h.
    pub fn capture(&mut self, aids: bool) -> Result<(Vec<f32>, u32, u32), Error> { self.capture_with_alpha(aids).map(|(px, _, w, h)| (px, w, h)) }
    /// [`capture`] with the picture's own alpha beside it (one value per pixel; the RGB is premultiplied = over black, as
    /// `capture` returns it). Row 223: screenshots keep alpha when the media has it.
    pub fn capture_with_alpha(&mut self, aids: bool) -> Result<(Vec<f32>, Vec<f32>, u32, u32), Error> {
        if self.shown.is_none() { return Err(Error::NoFrame) }
        let (w, h) = self.capture_dims();
        let saved = (self.viewport, self.content, self.out_gain, self.aids, self.scope_view); let place = self.place.take();   // a host's own placing is the screen's, never a capture's
        // the Video emulation stays as the screen has it (canon row 262, reversing row 246's "the screen only")
        self.viewport = (w, h); self.content = None; self.out_gain = 1.0; if !aids { self.aids = ViewerAids::default(); } self.scope_view = None;
        self.write_uniforms();
        let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("capture"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: self.target_format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
        let view = tex.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        { let _ = pass_clear_clear(&mut enc, "capture clear", &view); }
        self.encode_picture(&mut enc, &view, None);
        self.queue.submit([enc.finish()]);
        let px = if self.target_format == wgpu::TextureFormat::Rgba16Float { readback::read_rgba16f(&self.device, &self.queue, &tex, w, h) } else { vec![] };
        (self.viewport, self.content, self.out_gain, self.aids, self.scope_view) = saved; self.place = place; self.write_uniforms();
        if px.is_empty() { return Err(Error::NoFormat) }
        // the RGB is premultiplied (= over black); the alpha beside it
        // a capture is for an sRGB file: what lies outside Rec.709 (negative, row 665) is held at 0 here, as the screen pass did
        Ok((px.chunks(4).flat_map(|c| [c[0].max(0.0), c[1].max(0.0), c[2].max(0.0)]).collect(), px.chunks(4).map(|c| c[3].clamp(0.0, 1.0)).collect(), w, h))
    }
    /// A DUAL capture (canon row 216: "dual captures at source resolution"): Single = A's capture; side by side = both native
    /// pictures next to each other (each centred vertically on black); split wipe / difference = ONE picture at A's display
    /// size through the screen's own compositor (B fitted, the same seam / gain). Each region says whose picture it is (its
    /// HDR peak in bypass, its geometry for a guide).
    pub fn capture_dual(&mut self, aids: bool) -> Result<DualCapture, Error> {
        let Some(mut d) = self.dual.take() else { return Err(Error::NoFrame) };
        let r = (|| {
            if !d.a.has_frame() && !d.b.has_frame() { return Err(Error::NoFrame) }
            let region = |e: &Engine, rect: [u32; 4]| CaptureRegion { rect, peak: e.bypass_hdr_peak(), src: (e.video.0 as f64, e.video.1 as f64), quarters: e.rotation_quarters() };
            use crate::dual::CompareMode;
            match d.mode {
                CompareMode::Single => { let (px, alpha, w, h) = d.a.capture_with_alpha(aids)?; Ok(DualCapture { regions: vec![region(&d.a, [0, 0, w, h])], px, alpha, w, h }) }
                CompareMode::SideBySide => {
                    let ca = if d.a.has_frame() { Some(d.a.capture_with_alpha(aids)?) } else { None };
                    let cb = if d.b.has_frame() { Some(d.b.capture_with_alpha(aids)?) } else { None };
                    let (wa, ha) = ca.as_ref().map(|c| (c.2, c.3)).unwrap_or((0, 0)); let (wb, hb) = cb.as_ref().map(|c| (c.2, c.3)).unwrap_or((0, 0));
                    let (w, h) = ((wa + wb).max(1), ha.max(hb).max(1));
                    let mut px = vec![0f32; (w * h * 3) as usize]; let mut alpha = vec![0f32; (w * h) as usize]; let mut regions = vec![];
                    for (c, x0, e) in [(ca, 0u32, &d.a), (cb, wa, &d.b)] {
                        let Some((src, sa, cw, ch)) = c else { continue };
                        let y0 = (h - ch) / 2;
                        for y in 0..ch {
                            let o = (((y0 + y) * w + x0) * 3) as usize; let i = (y * cw * 3) as usize; px[o..o + (cw * 3) as usize].copy_from_slice(&src[i..i + (cw * 3) as usize]);
                            let oa = ((y0 + y) * w + x0) as usize; let ia = (y * cw) as usize; alpha[oa..oa + cw as usize].copy_from_slice(&sa[ia..ia + cw as usize]);
                        }
                        regions.push(region(e, [x0, y0, cw, ch]));
                    }
                    Ok(DualCapture { px, alpha, w, h, regions })
                }
                CompareMode::Split | CompareMode::Difference => {
                    if self.target_format != wgpu::TextureFormat::Rgba16Float { return Err(Error::NoFormat) }
                    let lead = if d.a.has_frame() { &d.a } else { &d.b };
                    let lead_region = region(lead, [0, 0, 0, 0]);
                    let (w, h) = lead.capture_dims();
                    d.layout((w, h), None, self.display, if aids { self.aids } else { ViewerAids::default() }, 1.0, None);
                    let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("dual capture"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: self.target_format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
                    let view = tex.create_view(&Default::default());
                    let mut enc = self.device.create_command_encoder(&Default::default());
                    { let _ = pass_clear_clear(&mut enc, "dual capture clear", &view); }
                    d.encode(&mut enc, &view);
                    self.queue.submit([enc.finish()]);
                    let rgba = readback::read_rgba16f(&self.device, &self.queue, &tex, w, h);
                    let px: Vec<f32> = rgba.chunks(4).flat_map(|c| [c[0].max(0.0), c[1].max(0.0), c[2].max(0.0)]).collect(); let alpha: Vec<f32> = rgba.chunks(4).map(|c| c[3].clamp(0.0, 1.0)).collect();
                    let regions = if d.mode == CompareMode::Split {
                        let sx = ((d.seam.clamp(0.0, 1.0) * w as f32).round() as u32).min(w);
                        vec![region(&d.a, [0, 0, sx, h]), region(&d.b, [sx, 0, w - sx, h])]
                    } else { vec![CaptureRegion { rect: [0, 0, w, h], peak: None, ..lead_region }] };
                    Ok(DualCapture { px, alpha, w, h, regions })
                }
            }
        })();
        self.dual = Some(d);
        self.relayout_dual();   // the screen's layout back
        r
    }
    /// An OUTPUT frame (canon row 227 step 3; QCView's output pass): the picture re-rendered at the sink's raster `w × h`,
    /// letterboxed (the viewport's zoom never applies), over black, no background / UI / waveform, the viewer aids kept — single
    /// view or dual's composite (split / wipe / difference / side by side, as the screen). `out` = the wire's encoding
    /// (`SdrEncode` = sRGB-encoded SDR, `Pq` = PQ of `white`-relative linear in Rec.2020), into a `target_format` texture the
    /// [`crate::wire::WireEncoder`] quantises. None when nothing is shown.
    pub fn render_output(&mut self, w: u32, h: u32, out: OutMode, white: f32) -> Result<wgpu::Texture, Error> { self.render_output_placed(w, h, out, white).map(|r| r.0) }
    /// [`render_output`] with where the picture(s) landed in the raster ([`picture_placement`]'s terms) — what the output's
    /// overlays fit to (canon row 238; QCView's rule: side by side → A then B, each in its half; a wipe / difference / single
    /// view → the one picture, A's).
    pub fn render_output_placed(&mut self, w: u32, h: u32, out: OutMode, white: f32) -> Result<(wgpu::Texture, Vec<Placement>), Error> {
        if self.shown.is_none() && self.dual.as_ref().is_none_or(|d| !d.a.has_frame() && !d.b.has_frame()) { return Err(Error::NoFrame) }
        let saved = (self.viewport, self.content, self.out_gain, self.display, self.scope_view); let place = self.place.take();
        // an output carries the Video emulation the screen shows (canon row 262)
        self.viewport = (w, h); self.content = None; self.out_gain = 1.0; self.display = DisplayMode { out, white }; self.scope_view = None;
        self.write_uniforms();
        let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("output canvas"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: self.target_format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING, view_formats: &[] });
        let view = tex.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("output") });
        { let _ = pass_clear_clear(&mut enc, "output clear", &view); }
        if let Some(mut d) = self.dual.take() {
            d.layout((w, h), None, self.display, self.aids, 1.0, None);
            d.encode(&mut enc, &view);
            self.queue.submit([enc.finish()]);
            self.dual = Some(d);
        } else { self.encode_picture(&mut enc, &view, None); self.queue.submit([enc.finish()]); }
        let places: Vec<Placement> = match self.dual.as_ref() {
            Some(d) => { let mut v = vec![d.a.picture_placement()]; if d.mode == crate::dual::CompareMode::SideBySide { v.push(d.b.picture_placement()); } v.into_iter().flatten().collect() }
            None => self.picture_placement().into_iter().collect(),
        };
        (self.viewport, self.content, self.out_gain, self.display, self.scope_view) = saved; self.place = place; self.write_uniforms(); self.relayout_dual();
        Ok((tex, places))
    }
    /// Render exactly what `encode` would draw into an offscreen `target_format` texture and read it back as RGBA f32
    /// (`Rgba16Float` targets) — the headless route for tests.
    pub fn render_offscreen(&mut self, w: u32, h: u32) -> Result<Vec<f32>, Error> {
        if self.target_format != wgpu::TextureFormat::Rgba16Float { return Err(Error::NoFormat) }
        self.set_viewport(w, h);
        let tex = self.device.create_texture(&wgpu::TextureDescriptor { label: Some("offscreen"), size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: self.target_format, usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC, view_formats: &[] });
        let view = tex.create_view(&Default::default());
        let mut enc = self.device.create_command_encoder(&Default::default());
        self.encode(&mut enc, &view);
        self.queue.submit([enc.finish()]);
        Ok(readback::read_rgba16f(&self.device, &self.queue, &tex, w, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    /// A synthetic 8-bit 4:2:2 planar frame: a horizontal luma ramp, flat chroma — enough to exercise every stage.
    fn ramp_frame(w: u32, h: u32) -> Frame {
        let plane = |pw: u32, ph: u32, f: &dyn Fn(u32, u32) -> u8| { let pitch = pw.div_ceil(256) * 256; let mut data = vec![0u8; (pitch * ph) as usize]; for y in 0..ph { for x in 0..pw { data[(y * pitch + x) as usize] = f(x, y); } } Plane::owned(data, pw, ph, pitch) };
        let planes = vec![plane(w, h, &|x, _| (16 + (x * 219) / (w - 1)) as u8), plane(w / 2, h, &|_, _| 128), plane(w / 2, h, &|_, _| 128)];
        Frame { width: w, height: h, pixels: Pixels::Planar { planes, layout: PlanarLayout::Ycc { bytes_per_sample: 1, code_bits: 8, interleaved_chroma: false, alpha: false } }, meta: ColorMeta { bit_depth: 8, ..Default::default() } }
    }
    /// Step 3's output pass: a 256×16 ramp out at 128×32 — letterboxed (bars above and below), sRGB-encoded SDR in BGRA8
    /// (B, G, R, A in memory; grey = equal channels), and the same in RGB10 (R in bits 0-9).
    #[test]
    fn an_output_frame_goes_out_letterboxed_in_both_wire_formats() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.show(&ramp_frame(256, 16)).unwrap();
        let (canvas, places) = e.render_output_placed(128, 32, OutMode::Linear, 100.0).unwrap();
        assert_eq!(places, vec![([0.0, 12.0, 128.0, 8.0], (256.0, 16.0), 0)], "where the picture landed in the raster");
        let mut w = crate::wire::WireEncoder::new(&e.device);
        for (fmt, tag) in [(crate::wire::WireFormat::Bgra8, 1u64), (crate::wire::WireFormat::Rgb10, 2)] {
            assert!(w.submit(&e.device, &e.queue, &canvas, None, fmt, crate::wire::WireEncoding::Sdr, tag));
            let mut got = None;
            for _ in 0..200 { let _ = e.device.poll(wgpu::PollType::wait_indefinitely()); if w.take(&e.device, &mut |b, ww, hh, bpr, t, _| got = Some((b.to_vec(), ww, hh, bpr, t))) { break } }
            let (b, ww, hh, bpr, t) = got.expect("a frame came back");
            assert_eq!((ww, hh, bpr, t), (128, 32, 512, tag));
            let px = |x: u32, y: u32| u32::from_le_bytes(b[(y * bpr + x * 4) as usize..(y * bpr + x * 4 + 4) as usize].try_into().unwrap());
            // the 16:1 ramp letterboxed into 4:1 → the picture is 8 rows tall, centred: rows 12..20
            assert_eq!(px(64, 2) & 0x00ff_ffff, 0, "a bar is black");
            let mid = px(127, 16);
            match fmt {
                crate::wire::WireFormat::Bgra8 => { let (bb, g, r) = (mid & 0xff, (mid >> 8) & 0xff, (mid >> 16) & 0xff); assert!(r > 240 && r == g && g == bb, "white at the ramp's right end, grey: {r} {g} {bb}"); assert_eq!(mid >> 24, 255); }
                crate::wire::WireFormat::Rgb10 => { let (r, g, bb) = (mid & 0x3ff, (mid >> 10) & 0x3ff, (mid >> 20) & 0x3ff); assert!(r > 960 && r == g && g == bb, "10-bit white, grey: {r} {g} {bb}"); }
            }
        }
        // HDR wires: reference white (100 nits) in 10 bits — PQ ≈ 520 (ST 2084 of 100 nits = 0.508), HLG ≈ 645 (BT.2100 on a
        // 1000-nit reference: display 0.1 → scene 0.147 by the inverse OOTF → 0.630); grey stays grey through the primaries
        for (enc, want, tol, tag) in [(crate::wire::WireEncoding::Pq { p3: false, white: 100.0 }, 520i32, 6, 3u64), (crate::wire::WireEncoding::Hlg { white: 100.0 }, 645, 8, 4)] {
            assert!(w.submit(&e.device, &e.queue, &canvas, None, crate::wire::WireFormat::Rgb10, enc, tag));
            let mut got = None;
            for _ in 0..200 { let _ = e.device.poll(wgpu::PollType::wait_indefinitely()); if w.take(&e.device, &mut |b, _, _, bpr, _, _| got = Some((b.to_vec(), bpr))) { break } }
            let (b, bpr) = got.expect("a frame");
            let v = u32::from_le_bytes(b[(16 * bpr + 127 * 4) as usize..(16 * bpr + 127 * 4 + 4) as usize].try_into().unwrap());
            let (r, g, bb) = ((v & 0x3ff) as i32, ((v >> 10) & 0x3ff) as i32, ((v >> 20) & 0x3ff) as i32);
            assert!((r - want).abs() <= tol && (g - r).abs() <= 1 && (bb - r).abs() <= 1, "{enc:?}: {r} {g} {bb} (want {want})");
        }
        // the overlay (row 238): an opaque white texel over a bar and a half-covered one, a clear texel leaves the picture —
        // SDR 1023; PQ = 203 nits (ST 2084 → 0.5806 → 594); HLG = 75 % (767). QCView's graphics white.
        let ov = e.device.create_texture(&wgpu::TextureDescriptor { label: None, size: wgpu::Extent3d { width: 128, height: 32, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
        let mut texels = vec![0u8; 128 * 32 * 4]; texels[(2 * 128 + 10) * 4..(2 * 128 + 10) * 4 + 4].copy_from_slice(&[255; 4]); texels[(2 * 128 + 20) * 4..(2 * 128 + 20) * 4 + 4].copy_from_slice(&[255, 255, 255, 128]);
        e.queue.write_texture(ov.as_image_copy(), &texels, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(128 * 4), rows_per_image: Some(32) }, wgpu::Extent3d { width: 128, height: 32, depth_or_array_layers: 1 });
        let ovv = ov.create_view(&Default::default());
        for (enc, want, tol, tag) in [(crate::wire::WireEncoding::Sdr, 1023i32, 0, 5u64), (crate::wire::WireEncoding::Pq { p3: false, white: 100.0 }, 594, 4, 6), (crate::wire::WireEncoding::Hlg { white: 100.0 }, 767, 5, 7)] {
            assert!(w.submit(&e.device, &e.queue, &canvas, Some(&ovv), crate::wire::WireFormat::Rgb10, enc, tag));
            let mut got = None;
            for _ in 0..200 { let _ = e.device.poll(wgpu::PollType::wait_indefinitely()); if w.take(&e.device, &mut |b, _, _, bpr, _, _| got = Some((b.to_vec(), bpr))) { break } }
            let (b, bpr) = got.expect("a frame");
            let r = |x: u32, y: u32| (u32::from_le_bytes(b[(y * bpr + x * 4) as usize..(y * bpr + x * 4 + 4) as usize].try_into().unwrap()) & 0x3ff) as i32;
            assert!((r(10, 2) - want).abs() <= tol, "{enc:?}: the overlay's white = {} (want {want})", r(10, 2));
            assert!(r(20, 2) > 0 && r(20, 2) < r(10, 2), "{enc:?}: half-covered sits between black and white: {}", r(20, 2));
            assert_eq!(r(64, 2), 0, "a clear texel leaves the bar black");
            assert!(r(127, 16) > 500, "and the picture as it was");
        }
    }
    #[test]
    fn the_waveform_reads_the_source_through_the_input() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let f = ramp_frame(256, 16); e.show(&f).unwrap();   // BT.1886-tagged limited Y′ ramp, 0 → 1 across
        // exposure on screen must not move the scope (it reads the source, never the viewer aids)
        e.set_viewer_aids(ViewerAids { exposure: 2.0, ..Default::default() });
        e.set_scope(Some(ScopeView { rect: [0.0, 0.0, 64.0, 64.0], hdr: false, peak_nits: 1000.0, brightness: 1.0 }));
        let _ = e.render_offscreen(256, 16).unwrap();
        let h = e.scope_counts().unwrap();
        assert_eq!(h.iter().map(|&c| c as u64).sum::<u64>(), 256 * 16, "one count per tapped pixel");
        // SDR scale: Y′ of the source (the 2.4 decode and the scope's 1/2.4 cancel); row = (1.1 − Y′) / 1.2 × 512
        let row_of = |col: usize| (0..512).find(|&r| h[r * 512 + col] > 0).unwrap();
        let (r0, r1) = (row_of(0), row_of(510));
        assert!((r0 as i32 - 469).abs() <= 2 && (r1 as i32 - 42).abs() <= 2, "black at 0 % (row {r0}), white at 100 % (row {r1})");
        // HDR scale: nits; a 2.4 source white = 100 nits → row (1 − 100 / 1000) × 512
        e.set_scope(Some(ScopeView { rect: [0.0, 0.0, 64.0, 64.0], hdr: true, peak_nits: 1000.0, brightness: 1.0 }));
        let _ = e.render_offscreen(256, 16).unwrap();
        let h = e.scope_counts().unwrap();
        let r = (0..512).find(|&r| h[r * 512 + 510] > 0).unwrap();
        assert!((r as i32 - 460).abs() <= 2, "100 nits on a 1000-nit scale (row {r})");
        e.set_scope(None); e.set_viewer_aids(ViewerAids::default());
    }

    #[test]
    fn a_place_outside_the_surface_keeps_the_pictures_size() {
        // the same rectangle as a content rect gives the same fit
        assert_eq!(fit_in_place((1920, 1080), (1000, 800), [100.0, 50.0, 640.0, 360.0]), fit_in((1920, 1080), (1000, 800), Some((100, 50, 640, 360))));
        // scrolled half out of the top: the same size, its centre above the middle of where it was - nothing is rescaled
        let (inside, o1) = fit_in_place((1920, 1080), (1000, 800), [100.0, 50.0, 640.0, 360.0]);
        let (out, o2) = fit_in_place((1920, 1080), (1000, 800), [100.0, -180.0, 640.0, 360.0]);
        assert_eq!(inside, out); assert_eq!(o1[0], o2[0]); assert!((o2[1] - 1.0).abs() < 1e-6, "its centre is on the surface's top edge: {o2:?}");
    }
    #[test]
    fn fit_in_places_the_video_inside_the_content_rect() {
        let near = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 1e-5 && (a[1] - b[1]).abs() < 1e-5;
        // 16:9 video in a 16:9 viewport: fills it
        assert!(near(fit_in((1920, 1080), (1920, 1080), None).0, [1.0, 1.0]));
        // the bottom 180 px taken by bands: the video letterboxes into the top 900 → scaled down and centred there
        let (s, o) = fit_in((1920, 1080), (1920, 1080), Some((0, 0, 1920, 900)));
        assert!(near(s, [1600.0 / 1920.0, 900.0 / 1080.0]), "{s:?}");
        assert!(near(o, [0.0, 1.0 - 450.0 / 1080.0 * 2.0]), "{o:?}");
        // a pillarboxed 4:3 video in the whole viewport: width scales, no offset
        let (s, o) = fit_in((1440, 1080), (1920, 1080), None);
        assert!(near(s, [0.75, 1.0]) && near(o, [0.0, 0.0]));
    }
    #[test]
    fn the_letterbox_stays_black_at_odd_aspects() {
        // A 16×16 picture in a 64×16 target: the pillarbox on both sides must be black and the picture centred — the
        // fullscreen triangle's overhang used to smear the edge column diagonally into the box.
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.show(&ramp_frame(16, 16)).unwrap();
        let out = e.render_offscreen(64, 16).unwrap();
        let px = |x: usize, y: usize| out[(y * 64 + x) * 4];
        for y in [0, 8, 15] {
            assert!(px(2, y) == 0.0 && px(22, y) == 0.0 && px(41, y) == 0.0 && px(61, y) == 0.0, "black outside the picture at row {y}: {} {} {} {}", px(2, y), px(22, y), px(41, y), px(61, y));
            assert!(px(25, y) > 0.0 && px(38, y) > 0.0, "picture inside at row {y}");
        }
        // and with a content rect taking the right half: the picture centres in that half
        e.set_content_rect(Some((32, 0, 32, 16)));
        let out = e.render_offscreen(64, 16).unwrap();
        let px = |x: usize| out[(8 * 64 + x) * 4];
        assert!(px(16) == 0.0 && px(38) == 0.0 && px(57) == 0.0 && px(47) > 0.0, "{} {} {} {}", px(16), px(38), px(47), px(57));
    }
    /// As `ramp_frame`, with an alpha plane: opaque on the left half, transparent on the right.
    fn alpha_frame(w: u32, h: u32) -> Frame {
        let plane = |pw: u32, ph: u32, f: &dyn Fn(u32, u32) -> u8| { let pitch = pw.div_ceil(256) * 256; let mut data = vec![0u8; (pitch * ph) as usize]; for y in 0..ph { for x in 0..pw { data[(y * pitch + x) as usize] = f(x, y); } } Plane::owned(data, pw, ph, pitch) };
        let planes = vec![plane(w, h, &|x, _| (16 + (x * 219) / (w - 1)) as u8), plane(w / 2, h, &|_, _| 128), plane(w / 2, h, &|_, _| 128), plane(w, h, &|x, _| if x < w / 2 { 255 } else { 0 })];
        Frame { width: w, height: h, pixels: Pixels::Planar { planes, layout: PlanarLayout::Ycc { bytes_per_sample: 1, code_bits: 8, interleaved_chroma: false, alpha: true } }, meta: ColorMeta { bit_depth: 8, ..Default::default() } }
    }
    #[test]
    fn the_background_fills_under_alpha_and_mixes_outside_the_picture() {
        // Row 153 / QCView's bounds policy: DarkGray = #1f1f1f under the picture (where its alpha is 0 the fill shows),
        // #161616 outside the media rect (strength 1.0); Black = black everywhere; the checkers alternate 32-px tiles.
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let (g1f, bg) = (lin(31.0 / 255.0), lin(22.0 / 255.0));
        e.set_background(1);
        e.show(&alpha_frame(16, 16)).unwrap();   // a 16×16 picture centred in 64×16: x 24..40, opaque 24..32, transparent 32..40
        let out = e.render_offscreen(64, 16).unwrap();
        let px = |x: usize| out[(8 * 64 + x) * 4];
        assert!((px(2) - bg).abs() < 2e-3 && (px(60) - bg).abs() < 2e-3, "outside the media: Theme.bg — {} {} (want {bg})", px(2), px(60));
        assert!(px(30) > 0.05, "the opaque half shows the ramp: {}", px(30));
        assert!((px(36) - g1f).abs() < 2e-3, "the transparent half shows the fill #1f1f1f: {} (want {g1f})", px(36));
        e.set_background(0);
        let out = e.render_offscreen(64, 16).unwrap();
        let px = |x: usize| out[(8 * 64 + x) * 4];
        assert!(px(2) == 0.0 && px(36) == 0.0 && px(30) > 0.05, "Black: black outside and under the alpha — {} {} {}", px(2), px(36), px(30));
        e.set_background(3); e.set_ui_scale(1.0);
        let out = e.render_offscreen(64, 16).unwrap();
        let px = |x: usize| out[(8 * 64 + x) * 4];
        assert!(px(2) > 0.03 && px(50) > 0.03 && (px(2) - px(50)).abs() > 0.01, "LightChecker (mixed 0.7 toward Theme.bg outside): two tiles 32 px apart differ — {} {}", px(2), px(50));
    }
    #[test]
    fn geometry_rotates_the_picture_and_the_par_widens_the_fit() {
        // A 32×16 ramp (dark left → bright right) in a 64×64 target. Rotated 90° CW it stands 16 wide × 32 tall, fitted
        // to 32×64 at the centre, and the ramp runs top → bottom (the stored left edge is now the top). With a 2:1 PAR
        // (Detected) and no rotation the picture is 64 wide × 16 tall.
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let mut f = ramp_frame(32, 16); f.meta.rotation = 90; f.meta.sar = (2, 1);
        e.show(&f).unwrap();
        assert_eq!(e.display_dims(), (16, 32), "Auto rotation swaps the dims; Square ignores the SAR");
        let out = e.render_offscreen(64, 64).unwrap();
        let px = |x: usize, y: usize| out[(y * 64 + x) * 4];
        assert!(px(4, 32) == 0.0 && px(60, 32) == 0.0 && px(32, 32) > 0.0, "a 32-wide column of picture at the centre: {} {} {}", px(4, 32), px(60, 32), px(32, 32));
        assert!(px(32, 4) < px(32, 60), "90° CW: the stored left (dark) edge is on top — top {} bottom {}", px(32, 4), px(32, 60));
        e.set_geometry(Geometry { par: Par::Detected, rotation: Some(0) });
        assert_eq!(e.display_dims(), (64, 16), "Detected PAR 2:1 doubles the width; a forced 0° keeps it landscape");
        let out = e.render_offscreen(64, 64).unwrap();
        let px = |x: usize, y: usize| out[(y * 64 + x) * 4];
        assert!(px(32, 20) == 0.0 && px(32, 32) > 0.0 && px(2, 32) < px(61, 32), "a 16-tall band across the centre with the ramp left → right: {} {} {} {}", px(32, 20), px(32, 32), px(2, 32), px(61, 32));
    }
    #[test]
    fn overlay_composites_at_sdr_white_in_linear_light() {
        // Stage 4 over a cleared (black) target: a straight-alpha sRGB texel lands as linear light × alpha in EDR-linear
        // output, and as its own encoding in SDR-encoded output.
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        let tex = e.device.create_texture(&wgpu::TextureDescriptor { label: Some("ui"), size: wgpu::Extent3d { width: 4, height: 1, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba8Unorm, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
        let px: [u8; 16] = [255, 255, 255, 128,  128, 128, 128, 255,  255, 0, 0, 0,  0, 0, 0, 255];
        e.queue.write_texture(wgpu::TexelCopyTextureInfo { texture: &tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All }, &px, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(16), rows_per_image: None }, tex.size());
        let view = tex.create_view(&Default::default());
        e.set_overlay(Some(&view));
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let out = e.render_offscreen(4, 1).unwrap();
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(near(out[0], 128.0 / 255.0) && near(out[1], 128.0 / 255.0), "white at α .5 over black → .502 linear: {:?}", &out[0..4]);
        assert!(near(out[4], 0.2140), "sRGB 128 → linear .214: {:?}", &out[4..8]);
        assert!(near(out[8], 0.0) && near(out[9], 0.0), "α 0 → nothing: {:?}", &out[8..12]);
        assert!(near(out[12], 0.0), "black: {:?}", &out[12..16]);
        e.set_display(DisplayMode { out: OutMode::SdrEncode, white: 100.0 });
        let out = e.render_offscreen(4, 1).unwrap();
        assert!(near(out[0], 128.0 / 255.0), "encoded: white × α: {:?}", &out[0..4]);
        assert!(near(out[4], 128.0 / 255.0), "encoded: sRGB 128 stays 128: {:?}", &out[4..8]);
        e.set_overlay(None);
        let out = e.render_offscreen(4, 1).unwrap();
        assert!(near(out[0], 0.0), "overlay removed");
    }
    #[test]
    fn viewer_aids_touch_the_screen_pass_only() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        let mut f = ramp_frame(256, 16); f.meta.transfer = Transfer::Srgb;
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.show(&f).unwrap();
        let plain = e.render_offscreen(256, 16).unwrap();
        let (snap, _, _) = e.snapshot(Snapshot::Linear).unwrap();
        e.set_viewer_aids(ViewerAids { exposure: 1.0, ..Default::default() });
        let up = e.render_offscreen(256, 16).unwrap();
        let x = 128 * 4; assert!((up[x] / plain[x] - 2.0).abs() < 0.01, "+1 stop doubles linear light: {} vs {}", up[x], plain[x]);
        let (snap2, _, _) = e.snapshot(Snapshot::Linear).unwrap();
        assert_eq!(snap, snap2, "the snapshots never carry the aids");
        e.set_viewer_aids(ViewerAids { gamma: 2.0, ..Default::default() });
        let g = e.render_offscreen(256, 16).unwrap(); assert!((g[x] - plain[x].sqrt()).abs() < 0.01, "gamma 2 = c^(1/2)");
        e.set_color_pass(Some(Box::new(IdentityColorPass)));
        e.set_viewer_aids(ViewerAids { exposure: 1.0, ..Default::default() });
        let chained = e.render_offscreen(256, 16).unwrap(); assert!((chained[x] / plain[x] - 2.0).abs() < 0.02, "and after a chain (the blit)");
        e.set_viewer_aids(ViewerAids::default());
    }

    #[test]
    fn identity_chain_matches_the_fused_route() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        // an sRGB-tagged source: bypass (as stored = the sRGB EOTF) and the chain's input (the tagged transfer) agree, so the two
        // routes must be the same plumbing to within fp16
        let mut f = ramp_frame(256, 16); f.meta.transfer = Transfer::Srgb;
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.show(&f).unwrap();
        let fused = e.render_offscreen(256, 16).unwrap();
        e.set_color_pass(Some(Box::new(IdentityColorPass)));
        let chained = e.render_offscreen(256, 16).unwrap();
        // the working texture is fp16: ≤ 1 code at 8 bit after the sRGB encode, and ≤ 1/2048 in linear
        let worst = fused.iter().zip(&chained).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst <= 1.0 / 2048.0, "fused vs chained worst diff {worst}");
        // a BT.1886-tagged source DIFFERS by design (canon row 180): bypass shows it as stored, an engaged chain receives gamma 2.4
        e.set_color_pass(None); let f2 = ramp_frame(256, 16); e.show(&f2).unwrap();
        let bypass = e.render_offscreen(256, 16).unwrap();
        e.set_color_pass(Some(Box::new(IdentityColorPass))); let via_chain = e.render_offscreen(256, 16).unwrap();
        let mid = 128 * 4; assert!(bypass[mid] > via_chain[mid] + 0.02, "bypass {} should sit above the 2.4 read {}", bypass[mid], via_chain[mid]);
        // VIDEO (canon row 246): with the chain engaged, the emulation undoes the 2.4 → sRGB translation — the BT.1886 source is
        // back at its stored values, the picture bypass shows; with no chain the flag does nothing
        e.set_video_emulation(true); let emulated = e.render_offscreen(256, 16).unwrap();
        let worst = bypass.iter().zip(&emulated).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst <= 1.0 / 512.0, "the emulation vs as-stored: worst diff {worst}");
        assert!(emulated[mid] > via_chain[mid] + 0.02 && (emulated[255 * 4] - via_chain[255 * 4]).abs() < 2e-3 && emulated[0].abs() < 2e-3, "midtones lift, black and white stay");
        // row 262: a capture (screenshots, note images, thumbnails) carries the emulation the screen shows
        let (cap_on, cw, _) = e.capture(false).unwrap(); e.set_video_emulation(false); let (cap_off, _, _) = e.capture(false).unwrap(); e.set_video_emulation(true);
        let cm = (cw as usize / 2) * 3; assert!(cap_on[cm] > cap_off[cm] + 0.02, "a capture with the emulation {} sits above one without {}", cap_on[cm], cap_off[cm]);
        e.set_color_pass(None); let still = e.render_offscreen(256, 16).unwrap();
        assert!(bypass.iter().zip(&still).all(|(a, b)| (a - b).abs() < 1e-6), "bypass is untouched by the flag");
        e.set_video_emulation(false);
        e.set_color_pass(None); e.show(&f).unwrap();
        // the ramp is a ramp: linear light rises monotonically with x, black at code 16, 1.0 at code 235
        let row: Vec<f32> = (0..256).map(|x| fused[x * 4]).collect();
        assert!(row.windows(2).all(|p| p[1] >= p[0] - 1e-4), "not monotonic");
        assert!(row[0].abs() < 2e-3 && (row[255] - 1.0).abs() < 2e-3, "ends {} {}", row[0], row[255]);
        // the encoded snapshot returns the matrix+range output: 0 at code 16, 1 at code 235
        let (enc, _, _) = e.snapshot(Snapshot::Encoded).unwrap();
        assert!(enc[0].abs() < 1e-3 && (enc[255 * 4] - 1.0).abs() < 1e-3, "encoded ends {} {} (len {})", enc[0], enc[255 * 4], enc.len());
        // grey stays grey: neutral chroma (128) gives R = G = B to within fp16 at every code
        for x in 0..256 { let p = &enc[x * 4..x * 4 + 3]; assert!((p[0] - p[1]).abs() < 1.5e-3 && (p[1] - p[2]).abs() < 1.5e-3, "tint at {x}: {p:?}"); }
    }
    #[test]
    fn levels_match_qcview_constants() {
        // 10-bit LSB-aligned: 64 → 0, 940 → 1, chroma 512 neutral; 16-bit MSB-aligned (P010 / x422): 4096 / 60160 / 32768 — QCView's biplanar kernel constants
        let l = Levels::new(10, 2, false, Matrix::Bt709);
        assert!((l.level_k - 4.0).abs() < 1e-6 && (l.full_max - 1023.0).abs() < 1e-6 && (l.chroma_mid - 512.0).abs() < 1e-6 && (l.code_max - 65535.0).abs() < 1e-3);
        let l = Levels::new(16, 2, false, Matrix::Bt2020);
        assert!((l.level_k - 256.0).abs() < 1e-6 && (l.chroma_mid - 32768.0).abs() < 1e-6 && (l.kr - 0.2627).abs() < 1e-6);
        assert!(((16.0 * 256.0 - 4096.0f32).abs()) < 1e-3 && (((219.0 * 256.0) - 56064.0f32).abs()) < 1e-3 && (((224.0 * 256.0) - 57344.0f32).abs()) < 1e-3);
        let l = Levels::new(8, 1, false, Matrix::Bt601); assert!((l.kr - 0.299).abs() < 1e-6 && (l.chroma_mid - 128.0).abs() < 1e-6);
    }
    #[test]
    fn stage1_is_unclamped() {
        // code 250 luma in 8-bit limited = 1.07 encoded: survives into the linear snapshot (QCView: a range chart reads 109 %, not 100 %)
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { return };
        let plane = |pw: u32, ph: u32, v: u8| { let pitch = pw.div_ceil(256) * 256; Plane::owned(vec![v; (pitch * ph) as usize], pw, ph, pitch) };
        let f = Frame { width: 64, height: 4, pixels: Pixels::Planar { planes: vec![plane(64, 4, 250), plane(32, 4, 128), plane(32, 4, 128)], layout: PlanarLayout::Ycc { bytes_per_sample: 1, code_bits: 8, interleaved_chroma: false, alpha: false } }, meta: ColorMeta { bit_depth: 8, ..Default::default() } };
        e.show(&f).unwrap();
        let (enc, _, _) = e.snapshot(Snapshot::Encoded).unwrap(); assert!(enc[0] > 1.05, "encoded {}", enc[0]);
        let (lin, _, _) = e.snapshot(Snapshot::Linear).unwrap(); assert!(lin[0] > 1.1, "linear {}", lin[0]);
    }
    #[test]
    fn sdr_modes_clip_and_encode() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { return };
        let f = ramp_frame(64, 4);
        e.set_display(DisplayMode { out: OutMode::SdrEncode, white: 100.0 }); e.show(&f).unwrap();
        let encoded = e.render_offscreen(64, 4).unwrap();
        e.set_display(DisplayMode { out: OutMode::SdrLinear, white: 100.0 });
        let linear = e.render_offscreen(64, 4).unwrap();
        // sRGB-encoded ≥ linear everywhere in (0, 1); both end at 1.0
        for x in 1..63 { assert!(encoded[x * 4] >= linear[x * 4] - 1e-3); }
        assert!((encoded[63 * 4] - 1.0).abs() < 2e-3 && (linear[63 * 4] - 1.0).abs() < 2e-3);
    }

    fn oetf(x: f32) -> f32 { let x = x.clamp(0.0, 1.0); if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 } }
    #[test]
    fn bypass_shows_sdr_as_stored_on_the_linear_surface() {
        // canon row 180: no chain → the EDR layer receives sRGB-EOTF-linearised values, so the OS's sRGB encode returns the stored code values
        let mut e = Engine::headless(wgpu::TextureFormat::Rgba16Float).unwrap();
        let f = ramp_frame(256, 1);
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 }); e.show(&f).unwrap();
        let (enc, _, _) = e.snapshot(Snapshot::Encoded).unwrap();
        let (disp, _, _) = e.snapshot(Snapshot::Display).unwrap();
        for x in 0..256 { let back = oetf(disp[x * 4]); assert!((back - enc[x * 4]).abs() < 1.0 / 255.0, "code {x}: stored {} → screen {}", enc[x * 4], back); }
        // the chain-in set still carries the tagged transfer (BT.1886 → gamma 2.4), so an engaged chain is not affected
        let (lin, _, _) = e.snapshot(Snapshot::Linear).unwrap();
        let mid = enc[128 * 4]; assert!((lin[128 * 4] - mid.powf(2.4)).abs() < 4e-3, "linear set at mid: {} vs {}", lin[128 * 4], mid.powf(2.4));
    }
    #[test]
    fn the_transfer_override_changes_how_the_clip_is_read() {
        let mut e = Engine::headless(wgpu::TextureFormat::Rgba16Float).unwrap();
        let f = ramp_frame(256, 1);
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 }); e.show(&f).unwrap();
        let (enc, _, _) = e.snapshot(Snapshot::Encoded).unwrap();
        let (auto, _, _) = e.snapshot(Snapshot::Display).unwrap();
        // SDR 709 reads as the tagged SDR did (as stored)
        e.set_transfer_override(TransferChoice::Sdr709); let (sdr, _, _) = e.snapshot(Snapshot::Display).unwrap();
        assert!((sdr[128 * 4] - auto[128 * 4]).abs() < 1e-3);
        // PQ P3 decodes the same code values to nits / 100 — far brighter at mid-ramp than the sRGB read — and converts P3 → 709 (grey stays grey)
        e.set_transfer_override(TransferChoice::PqP3); let (pq, _, _) = e.snapshot(Snapshot::Display).unwrap();
        assert!(pq[128 * 4] > auto[128 * 4] * 2.0, "pq {} vs auto {}", pq[128 * 4], auto[128 * 4]);
        let p = &pq[128 * 4..128 * 4 + 3]; assert!((p[0] - p[1]).abs() < 3e-3 && (p[1] - p[2]).abs() < 3e-3, "tint {p:?}");
        // Linear passes the stored values straight to the linear surface
        e.set_transfer_override(TransferChoice::Linear); let (linr, _, _) = e.snapshot(Snapshot::Display).unwrap();
        for x in (0..256).step_by(17) { assert!((linr[x * 4] - enc[x * 4]).abs() < 2e-3, "linear override at {x}: {} vs {}", linr[x * 4], enc[x * 4]); }
        e.set_transfer_override(TransferChoice::Auto); assert_eq!(e.transfer_override(), TransferChoice::Auto);
    }

    /// Row 665: a colour outside Rec.709 reaches the extended-linear surface as a negative component (the OS maps it to the
    /// panel); an SDR capture holds it at 0; ordinary video's illegal codes make none; NaN goes to black.
    #[test]
    fn wide_gamut_reaches_the_surface_and_not_a_capture() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let solid = |c: [u8; 3], primaries: Primaries| { let p = |v: u8| Plane::owned(vec![v; 256 * 8], 8, 8, 256);
            Frame { width: 8, height: 8, pixels: Pixels::Planar { planes: vec![p(c[1]), p(c[2]), p(c[0])], layout: PlanarLayout::Rgb { bytes_per_sample: 1, code_bits: 8, float: false, alpha: false, legal_expand: false } }, meta: ColorMeta { matrix: Matrix::Identity, range: Range::Full, transfer: Transfer::Srgb, primaries, bit_depth: 8, chroma: Chroma::Rgb, ..Default::default() } } };
        for (prim, code, want) in [(Primaries::P3D65, [255, 0, 0], [1.2249f32, -0.0420, -0.0197]), (Primaries::P3D65, [0, 255, 0], [-0.2247, 1.0419, -0.0786]), (Primaries::Bt2020, [0, 255, 0], [-0.5876, 1.1329, -0.1006]), (Primaries::Bt709, [0, 255, 0], [0.0, 1.0, 0.0])] {
            e.show(&solid(code, prim)).unwrap();
            let px = e.render_offscreen(8, 8).unwrap(); let at = (4 * 8 + 4) * 4;
            for c in 0..3 { assert!((px[at + c] - want[c]).abs() < 2e-3, "{prim:?} {code:?}: screen {:?}, wanted {want:?}", &px[at..at + 3]); }
            assert!(e.capture(true).unwrap().0.iter().all(|v| *v >= 0.0), "a capture is for an sRGB file");
        }
        // illegal video codes: no luma with full chroma decodes far below 0 and stays inside Rec.709
        let p = |v: u8| Plane::owned(vec![v; 256 * 8], 8, 8, 256);
        e.show(&Frame { width: 8, height: 8, pixels: Pixels::Planar { planes: vec![p(60), p(240), p(16)], layout: PlanarLayout::Ycc { bytes_per_sample: 1, code_bits: 8, interleaved_chroma: false, alpha: false } }, meta: ColorMeta { bit_depth: 8, chroma: Chroma::C444, ..Default::default() } }).unwrap();
        assert!(e.render_offscreen(8, 8).unwrap().iter().all(|v| *v >= 0.0), "Rec.709 video has no colour outside Rec.709");
        // a linear half-float frame (EXR): its negative stays, its NaN is black
        let f = |bits: u16| { let mut d = vec![0u8; 256 * 8]; for b in d.chunks_mut(2) { b.copy_from_slice(&bits.to_le_bytes()); } Plane::owned(d, 8, 8, 256) };
        e.show(&Frame { width: 8, height: 8, pixels: Pixels::Planar { planes: vec![f(0x3c00), f(0x7e00), f(0xb400)], layout: PlanarLayout::Rgb { bytes_per_sample: 2, code_bits: 16, float: true, alpha: false, legal_expand: false } }, meta: ColorMeta { matrix: Matrix::Identity, range: Range::Full, transfer: Transfer::Linear, primaries: Primaries::Bt709, bit_depth: 16, chroma: Chroma::Rgb, ..Default::default() } }).unwrap();
        let px = e.render_offscreen(8, 8).unwrap(); assert_eq!(px[(4 * 8 + 4) * 4..][..3], [-0.25, 1.0, 0.0]);
    }
    /// Row 665 on the wire: a P3 green goes out as P3 green (PQ, P3-D65 primaries), not as the Rec.709 green inside it.
    #[test]
    fn a_pq_output_carries_the_colours_outside_rec709() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        let p = |v: u8| Plane::owned(vec![v; 256 * 16], 16, 16, 256);
        e.show(&Frame { width: 16, height: 16, pixels: Pixels::Planar { planes: vec![p(255), p(0), p(0)], layout: PlanarLayout::Rgb { bytes_per_sample: 1, code_bits: 8, float: false, alpha: false, legal_expand: false } }, meta: ColorMeta { matrix: Matrix::Identity, range: Range::Full, transfer: Transfer::Srgb, primaries: Primaries::P3D65, bit_depth: 8, chroma: Chroma::Rgb, ..Default::default() } }).unwrap();
        let (canvas, _) = e.render_output_placed(64, 64, OutMode::Linear, 100.0).unwrap();
        let mut w = crate::wire::WireEncoder::new(&e.device);
        assert!(w.submit(&e.device, &e.queue, &canvas, None, crate::wire::WireFormat::Rgb10, crate::wire::WireEncoding::Pq { p3: true, white: 100.0 }, 1));
        let mut got = None;
        for _ in 0..200 { let _ = e.device.poll(wgpu::PollType::wait_indefinitely()); if w.take(&e.device, &mut |b, _, _, bpr, _, _| got = Some((b.to_vec(), bpr))) { break } }
        let (b, bpr) = got.expect("a frame came back"); let o = (32 * bpr + 32 * 4) as usize;
        let v = u32::from_le_bytes(b[o..o + 4].try_into().unwrap()); let (r, g, bl) = (v & 0x3ff, (v >> 10) & 0x3ff, (v >> 20) & 0x3ff);
        assert!((g as i32 - 520).abs() <= 6 && r < 80 && bl < 80, "P3 green at 100 nits: {r} {g} {bl}");   // (80 = 0.1 nits: the matrices' rounding)
    }

    /// Row 223: a capture keeps the picture's own alpha (the transparent clear) — the opaque half 1, the transparent half 0 — and
    /// its RGB is unchanged (premultiplied = over black, as before); an opaque frame captures all-opaque.
    #[test]
    fn captures_keep_the_pictures_alpha() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.show(&alpha_frame(16, 16)).unwrap();   // opaque columns 0..8, transparent 8..16
        let (px, a, w, _) = e.capture_with_alpha(false).unwrap();
        let at = |x: usize| a[8 * w as usize + x];
        assert!(at(2) > 0.99 && at(12) < 0.01, "alpha {} / {}", at(2), at(12));
        assert!(px[(8 * w as usize + 12) * 3] < 1e-3, "transparent = black in the premultiplied RGB");
        let (rgb, _, _) = e.capture(false).unwrap(); assert_eq!(rgb, px, "capture() is the same RGB");
        e.show(&ramp_frame(16, 4)).unwrap();
        let (_, a, _, _) = e.capture_with_alpha(false).unwrap(); assert!(a.iter().all(|v| *v > 0.999), "opaque media: alpha 1");
    }

    /// Row 228: a QCBridge host frame (one packed RGBA16F plane) reaches the screen as stored (tagged sRGB = bypass as stored):
    /// A camera's raw mosaic (ProRes RAW: one RGGB plane) is made colour in stage 1: a flat colour comes back flat, and a
    /// picture that changes evenly comes back as it is - away from the edges, where the filter mirrors.
    #[test]
    fn a_raw_mosaic_is_made_colour() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let (w, h) = (32u32, 24u32);
        let mosaic = |colour: &dyn Fn(u32, u32) -> [f32; 3]| -> Frame {
            let pitch = (w * 2).div_ceil(256) * 256; let mut data = vec![0u8; (pitch * h) as usize];
            for y in 0..h { for x in 0..w {
                let c = colour(x, y); let v = match (x & 1, y & 1) { (0, 0) => c[0], (1, 1) => c[2], _ => c[1] };   // red at even / even, blue at odd / odd
                let o = (y * pitch + x * 2) as usize; data[o..o + 2].copy_from_slice(&((v * 65535.0).round() as u16).to_le_bytes());
            } }
            Frame { width: w, height: h, pixels: Pixels::Planar { planes: vec![Plane::owned(data, w, h, pitch)], layout: PlanarLayout::Bayer { code_bits: 16 } }, meta: ColorMeta { matrix: Matrix::Identity, range: Range::Full, transfer: Transfer::Linear, chroma: crate::Chroma::Rgb, bit_depth: 16, ..Default::default() } }
        };
        e.show(&mosaic(&|_, _| [0.8, 0.5, 0.2])).unwrap();
        let (d, dw, dh) = e.snapshot(Snapshot::Encoded).unwrap();
        assert_eq!((dw, dh), (w, h));
        for (i, px) in d.chunks(4).enumerate() { assert!((px[0] - 0.8).abs() < 2e-3 && (px[1] - 0.5).abs() < 2e-3 && (px[2] - 0.2).abs() < 2e-3, "flat colour at pixel {i}: {px:?}"); }
        let ramp = |x: u32, y: u32| [0.1 + 0.02 * x as f32, 0.6 - 0.01 * x as f32 + 0.01 * y as f32, 0.05 + 0.03 * y as f32];
        e.show(&mosaic(&ramp)).unwrap();
        let (d, _, _) = e.snapshot(Snapshot::Encoded).unwrap();
        for y in 2..h - 2 { for x in 2..w - 2 { let (px, want) = (&d[((y * w + x) * 4) as usize..][..3], ramp(x, y)); for c in 0..3 { assert!((px[c] - want[c]).abs() < 2e-3, "an even change at ({x}, {y}), channel {c}: {px:?} vs {want:?}"); } } }
        // with the frame's own colour data (a ProRes RAW header's shape: a black level, factors, a matrix with a gain) the
        // stage ends in linear Rec.2020: the same numbers as the CPU's (`RawColor`), above 1 where the gain takes them
        let raw = RawColor { black: 256.0 / 65535.0, white: 65520.0 / 65535.0, wb: [1.8, 1.4], to_rec2020: [1.9, 0.4, 0.2, 0.1, 2.6, -0.3, 0.05, -0.2, 3.1] };
        let with = |f: Frame| Frame { meta: ColorMeta { raw: Some(raw), primaries: crate::Primaries::Bt2020, ..f.meta }, ..f };
        let q = |v: f32| (v * 65535.0).round() / 65535.0;   // the value the 16-bit plane holds
        for colour in [[0.30f32, 0.45, 0.20], [0.02, 0.01, 0.03], [0.9, 0.95, 0.99]] {
            e.show(&with(mosaic(&|_, _| colour))).unwrap();
            let (d, _, _) = e.snapshot(Snapshot::Encoded).unwrap();
            let want = raw.matrix([raw.balance(q(colour[0]), 0), raw.balance(q(colour[1]), 1), raw.balance(q(colour[2]), 2)]);
            for (i, px) in d.chunks(4).enumerate() { for c in 0..3 { assert!((px[c] - want[c]).abs() < 3e-3 * want[c].abs().max(1.0), "camera colour, {colour:?}, pixel {i}, channel {c}: {px:?} vs {want:?}"); } }
        }
        // a full sensor is neutral after the balance: every channel held to the same level (1.0 here: both factors are above 1)
        assert_eq!(raw.clip(), 1.0);
        assert_eq!([raw.balance(1.0, 0), raw.balance(1.0, 1), raw.balance(1.0, 2)], [1.0, 1.0, 1.0]);
    }

    /// values above 1 and below 0 pass unclamped into the linear path; straight alpha is premultiplied, premultiplied passes.
    #[test]
    fn host_frames_show_as_stored() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let half = |v: f32| -> [u8; 2] { let b = v.to_bits(); let sgn = ((b >> 16) & 0x8000) as u16; let ex = ((b >> 23) & 0xff) as i32 - 127 + 15; let m = (b & 0x7f_ffff) >> 13; let h = if ex <= 0 { sgn } else { sgn | ((ex as u16) << 10) | m as u16 }; h.to_le_bytes() };
        // two pixels: (0.5, 0.25, 2.0, 1) and (0.5, 0.5, 0.5, 0.5)
        let px: Vec<u8> = [0.5f32, 0.25, 2.0, 1.0, 0.5, 0.5, 0.5, 0.5].iter().flat_map(|v| half(*v)).collect();
        let frame = |premul: bool| Frame { width: 2, height: 1, pixels: Pixels::Planar { planes: vec![Plane::owned(px.clone(), 2, 1, 16)], layout: PlanarLayout::RgbaF16 { premultiplied: premul } }, meta: ColorMeta { transfer: Transfer::Srgb, bit_depth: 16, ..Default::default() } };
        e.show(&frame(false)).unwrap();
        let (d, _, _) = e.snapshot(Snapshot::Display).unwrap();
        // the display snapshot is the surface's linear light; as stored = its sRGB encoding gives the values back
        let enc = |l: f32| if l <= 0.0031308 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        assert!((enc(d[0]) - 0.5).abs() < 2e-3 && (enc(d[1]) - 0.25).abs() < 2e-3, "as stored: {:?}", &d[..4]);
        assert!(d[2] > 1.0, "above 1 passes unclamped into the linear path: {}", d[2]);
        let straight = d[4]; e.show(&frame(true)).unwrap(); let (p, _, _) = e.snapshot(Snapshot::Display).unwrap();
        assert!(straight > 0.0 && (p[4] - straight).abs() > 1e-3, "the premultiplied flag changes the decode: straight {straight} vs premul {}", p[4]);
    }

    /// A flat grey frame (8-bit limited Y′ = `y`, neutral chroma).
    fn flat_frame(w: u32, h: u32, y: u8) -> Frame {
        let plane = |pw: u32, ph: u32, v: u8| { let pitch = pw.div_ceil(256) * 256; Plane::owned(vec![v; (pitch * ph) as usize], pw, ph, pitch) };
        Frame { width: w, height: h, pixels: Pixels::Planar { planes: vec![plane(w, h, y), plane(w / 2, h, 128), plane(w / 2, h, 128)], layout: PlanarLayout::Ycc { bytes_per_sample: 1, code_bits: 8, interleaved_chroma: false, alpha: false } }, meta: ColorMeta { bit_depth: 8, ..Default::default() } }
    }
    #[test]
    fn a_capture_is_the_display_size_with_the_pixel_aspect() {
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.show(&ramp_frame(64, 16)).unwrap();
        e.set_geometry(Geometry { par: Par::Custom(2, 1), rotation: None });
        let (px, w, h) = e.capture(false).unwrap();
        assert_eq!((w, h), (128, 16), "2:1 pixels: twice as wide"); assert_eq!(px.len(), (w * h * 3) as usize);
        assert!(px[(8 * 128 + 4) * 3] < px[(8 * 128 + 120) * 3], "the ramp runs left → right");
        e.set_geometry(Geometry { par: Par::Square, rotation: Some(90) });
        let (_, w, h) = e.capture(false).unwrap(); assert_eq!((w, h), (16, 64), "rotated 90°: swapped");
    }
    #[test]
    fn dual_captures_are_at_source_resolution() {
        use crate::dual::CompareMode;
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.set_viewport(300, 100);
        e.set_dual(true);
        { let d = e.dual_mut().unwrap(); d.a.show(&flat_frame(64, 32, 60)).unwrap(); d.b.show(&flat_frame(32, 48, 200)).unwrap(); d.mode = CompareMode::SideBySide; }
        e.relayout_dual();
        // side by side: both native pictures, B (taller) sets the height, A centred
        let c = e.capture_dual(false).unwrap();
        assert_eq!((c.w, c.h), (96, 48)); assert_eq!(c.regions.len(), 2);
        assert_eq!(c.regions[0].rect, [0, 8, 64, 32]); assert_eq!(c.regions[1].rect, [64, 0, 32, 48]);
        let px = |x: u32, y: u32| c.px[((y * c.w + x) * 3) as usize];
        assert!(px(32, 24) > 0.0 && px(80, 24) > px(32, 24) && px(32, 2) == 0.0, "A dark, B bright, black above A");
        // split wipe: one picture at A's size, the seam's two regions
        { let d = e.dual_mut().unwrap(); d.mode = CompareMode::Split; d.seam = 0.25; } e.relayout_dual();
        let c = e.capture_dual(false).unwrap();
        assert_eq!((c.w, c.h), (64, 32)); assert_eq!(c.regions[0].rect, [0, 0, 16, 32]); assert_eq!(c.regions[1].rect, [16, 0, 48, 32]);
        // the screen's layout is back afterwards
        assert_eq!(e.dual().unwrap().a.viewport, (300, 100));
    }
    #[test]
    fn the_background_follows_both_pictures_in_dual_view() {
        // QCView's `insideMedia` per layout mode: the bounds fill (#161616, DarkGray strength 1) starts outside EACH side's own
        // fit — side by side each in its half, the wipe A left of the seam and B from it — never outside A's alone.
        use crate::dual::CompareMode;
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        let lin = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let (fill, bounds) = (lin(31.0 / 255.0), lin(22.0 / 255.0));
        e.set_background(1);
        e.set_dual(true);
        // A 16×16 and B 8×16, each opaque in its left half and transparent in its right (the fill shows through, inside the media)
        { let d = e.dual_mut().unwrap(); d.a.show(&alpha_frame(16, 16)).unwrap(); d.b.show(&alpha_frame(8, 16)).unwrap(); }
        let near = |a: f32, b: f32| (a - b).abs() < 2e-3;
        // side by side in 64×16: A at x 8..24 of the left half, B at x 44..52 of the right
        e.dual_mut().unwrap().mode = CompareMode::SideBySide; e.relayout_dual();
        let out = e.render_offscreen(64, 16).unwrap();
        let px = |x: usize| out[(8 * 64 + x) * 4];
        assert!(near(px(20), fill) && near(px(50), fill), "under each picture's transparent half: the fill — A {} B {} (want {fill})", px(20), px(50));
        for x in [2, 28, 36, 42, 54, 61] { assert!(near(px(x), bounds), "outside both pictures at x {x}: the bounds colour — {} (want {bounds})", px(x)); }
        // the wipe at 50 % in 16×16: A fills the window, B is at x 4..12; right of the seam (x 8) only B's rect counts
        { let d = e.dual_mut().unwrap(); d.mode = CompareMode::Split; d.seam = 0.5; } e.relayout_dual();
        let out = e.render_offscreen(16, 16).unwrap();
        let px = |x: usize| out[(8 * 16 + x) * 4];
        assert!(px(7) > 0.05, "left of the seam: A's picture (the ramp's brighter end) — {}", px(7));
        assert!(near(px(10), fill), "right of the seam inside B (its transparent half): the fill — {} (want {fill})", px(10));
        assert!(near(px(14), bounds), "right of the seam outside B, though inside A's rect: the bounds colour — {} (want {bounds})", px(14));
    }
    #[test]
    fn dual_view_composes_the_four_modes() {
        use crate::dual::CompareMode;
        let Ok(mut e) = Engine::headless(wgpu::TextureFormat::Rgba16Float) else { eprintln!("no GPU — skipped"); return };
        e.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
        e.set_dual(true);
        { let d = e.dual_mut().unwrap(); d.a.show(&flat_frame(16, 16, 60)).unwrap(); d.b.show(&flat_frame(16, 16, 200)).unwrap(); }
        let (dark, bright) = { let mut probe = Engine::headless(wgpu::TextureFormat::Rgba16Float).unwrap(); probe.set_display(DisplayMode { out: OutMode::Linear, white: 100.0 });
            probe.show(&flat_frame(16, 16, 60)).unwrap(); let a = probe.render_offscreen(16, 16).unwrap()[8 * 16 * 4 + 32];
            probe.show(&flat_frame(16, 16, 200)).unwrap(); let b = probe.render_offscreen(16, 16).unwrap()[8 * 16 * 4 + 32]; (a, b) };
        assert!(bright > dark * 2.0 && dark > 0.0, "{dark} {bright}");
        let at = |out: &[f32], w: usize, x: usize| out[(8 * w + x) * 4];
        let near = |a: f32, b: f32| (a - b).abs() < 2e-3;
        // side by side: two 16×16 pictures each in a 32×16 half of a 64×16 window
        e.dual_mut().unwrap().mode = CompareMode::SideBySide; e.relayout_dual();
        let out = e.render_offscreen(64, 16).unwrap();
        assert!(near(at(&out, 64, 16), dark) && near(at(&out, 64, 48), bright), "SBS {} {}", at(&out, 64, 16), at(&out, 64, 48));
        assert!(at(&out, 64, 2) == 0.0 && at(&out, 64, 29) == 0.0 && at(&out, 64, 34) == 0.0 && at(&out, 64, 61) == 0.0, "each picture letterboxed in its half");
        // split wipe at 25 %: one 16×16 picture in a 16×16 window, A left of x = 4, B from 4
        { let d = e.dual_mut().unwrap(); d.mode = CompareMode::Split; d.seam = 0.25; } e.relayout_dual();
        let out = e.render_offscreen(16, 16).unwrap();
        assert!(near(at(&out, 16, 2), dark) && near(at(&out, 16, 5), bright) && near(at(&out, 16, 14), bright), "split {} {} {}", at(&out, 16, 2), at(&out, 16, 5), at(&out, 16, 14));
        // single: A alone
        e.dual_mut().unwrap().mode = CompareMode::Single; e.relayout_dual();
        let out = e.render_offscreen(16, 16).unwrap();
        assert!(near(at(&out, 16, 2), dark) && near(at(&out, 16, 14), dark));
        // difference: |oetf(A) − oetf(B)| × gain, decoded; identical sides are black at any gain
        { let d = e.dual_mut().unwrap(); d.mode = CompareMode::Difference; d.gain = 1.0; } e.relayout_dual();
        let out = e.render_offscreen(16, 16).unwrap();
        let oetf = |c: f32| if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        let eotf = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let want = eotf((oetf(bright) - oetf(dark)).abs());
        assert!(near(at(&out, 16, 8), want), "difference {} want {want}", at(&out, 16, 8));
        e.dual_mut().unwrap().b.show(&flat_frame(16, 16, 60)).unwrap();
        e.dual_mut().unwrap().gain = 8.0;
        let out = e.render_offscreen(16, 16).unwrap();
        assert!(at(&out, 16, 8).abs() < 1e-4, "identical sides → black at gain 8: {}", at(&out, 16, 8));
        // the waveform: one histogram per side, drawn overlaid — A cyan, B orange (QCView's dual scope)
        { let d = e.dual_mut().unwrap(); d.mode = CompareMode::SideBySide; d.a.show(&flat_frame(512, 8, 60)).unwrap(); d.b.show(&flat_frame(512, 8, 200)).unwrap(); } e.relayout_dual();
        e.set_scope(Some(ScopeView { rect: [0.0, 0.0, 512.0, 512.0], hdr: false, peak_nits: 1000.0, brightness: 1.0 }));
        let out = e.render_offscreen(1024, 512).unwrap();
        let (ca, cb) = (e.dual().unwrap().a.scope_counts().unwrap(), e.dual().unwrap().b.scope_counts().unwrap());
        assert_eq!(ca.iter().map(|&c| c as u64).sum::<u64>(), 512 * 8); assert_eq!(cb.iter().map(|&c| c as u64).sum::<u64>(), 512 * 8);
        let row = |h: &[u32]| (0..512).find(|&r| h[r * 512 + 100] > 0).unwrap();
        let (ya, yb) = (row(&ca), row(&cb));
        assert!(yb < ya, "B (brighter) sits higher: A row {ya} B row {yb}");
        let px = |y: usize| { let o = (y * 1024 + 100) * 4; [out[o], out[o + 1], out[o + 2]] };
        let (pa, pb) = (px(ya), px(yb));
        assert!(pa[2] > pa[0] + 0.1, "A's trace is cyan: {pa:?}"); assert!(pb[0] > pb[2] + 0.1, "B's trace is orange: {pb:?}");
        e.set_scope(None);
        e.set_dual(false); assert!(e.dual().is_none());
    }
}
