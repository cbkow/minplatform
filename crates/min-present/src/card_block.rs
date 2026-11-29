//! Windows: a block of frames on the GPU that this process makes and a frame provider writes (the frame link's
//! `gpu-frames`, canon row 633) - on the presenter's own device, so that a frame goes from the provider's decoder to
//! the screen without ever being in host memory. The block is one Direct3D 12 buffer, shareable under a name and cut
//! into slots; a slot that is to be shown is copied on the card into a texture kept for that (the slots are a cache
//! of many frames, the textures are the two or three on their way to the screen).
use crate::engine::Uploader;
use crate::frame::{GpuPlanes, PlanarLayout};
use min_framelink::d3d12::GpuBlock;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::LUID;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter3, IDXGIFactory4, DXGI_CREATE_FACTORY_FLAGS, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_QUERY_VIDEO_MEMORY_INFO};

pub struct CardBlock {
    block: GpuBlock, buffer: wgpu::Buffer, up: Uploader,
    /// textures frames are shown from; one is free again when the presenter has let go of it
    pool: Mutex<Vec<Arc<GpuPlanes>>>,
    /// the adapter's LUID as the frame link writes it
    pub adapter: String,
}
fn raw(up: &Uploader) -> Option<ID3D12Device> { Some(unsafe { up.device().as_hal::<wgpu::hal::api::Dx12>()?.raw_device().clone() }) }
fn luid(d: &ID3D12Device) -> LUID { unsafe { d.GetAdapterLuid() } }

impl CardBlock {
    /// The memory the system lets this process use on the presenter's card right now, and what of it is in use
    /// (None: not Direct3D 12, or the system does not say).
    pub fn budget(up: &Uploader) -> Option<(u64, u64)> { unsafe {
        let id = luid(&raw(up)?);
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).ok()?;
        let adapter: IDXGIAdapter3 = factory.EnumAdapterByLuid(id).ok()?;
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info).ok()?;
        Some((info.Budget, info.CurrentUsage))
    } }
    /// `slots` slots of `slot_bytes` on the presenter's card, shareable under `name` (the link's form: `/name`).
    pub fn create(up: &Uploader, name: &str, slots: u32, slot_bytes: u64) -> std::io::Result<CardBlock> {
        let device = raw(up).ok_or_else(|| std::io::Error::other("the presenter is not on Direct3D 12"))?;
        let id = luid(&device);
        let block = GpuBlock::create(&device, name, slots, slot_bytes)?;
        let size = slots as u64 * slot_bytes;
        // the same buffer as wgpu knows buffers, to copy from
        let hal = unsafe { wgpu::hal::dx12::Device::buffer_from_raw(block.resource.clone(), size) };
        let buffer = unsafe { up.device().create_buffer_from_hal::<wgpu::hal::api::Dx12>(hal, &wgpu::BufferDescriptor { label: Some("frames on the card"), size, usage: wgpu::BufferUsages::COPY_SRC, mapped_at_creation: false }) };
        Ok(CardBlock { block, buffer, up: up.clone(), pool: Mutex::new(vec![]), adapter: format!("{:08x}{:08x}", id.HighPart as u32, id.LowPart) })
    }
    pub fn slots(&self) -> u32 { self.block.slots() }
    pub fn slot_bytes(&self) -> u64 { self.block.slot_bytes() }
    /// The frame in `slot`, `width` x `height` half-float RGBA at the link's row pitch for such blocks, as a texture to
    /// show: copied on the card, now. `copied` runs once the card has made the copy - only then may the slot be
    /// written again.
    pub fn show(&self, slot: u32, width: u32, height: u32, premultiplied: bool, copied: impl FnOnce() + Send + 'static) -> Arc<GpuPlanes> {
        let layout = PlanarLayout::RgbaF16 { premultiplied };
        let planes = {
            let mut pool = self.pool.lock().unwrap();
            pool.retain(|g| g.textures[0].width() == width && g.textures[0].height() == height);
            match pool.iter().find(|g| Arc::strong_count(g) == 1) {
                Some(free) => free.clone(),
                None => {
                    let texture = self.up.device().create_texture(&wgpu::TextureDescriptor { label: Some("a frame from the card"), size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 }, mip_level_count: 1, sample_count: 1, dimension: wgpu::TextureDimension::D2, format: wgpu::TextureFormat::Rgba16Float, usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST, view_formats: &[] });
                    let made = Arc::new(GpuPlanes { textures: vec![texture], layout });
                    pool.push(made.clone());
                    made
                }
            }
        };
        let mut encoder = self.up.device().create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("a frame from the card") });
        encoder.copy_buffer_to_texture(
            wgpu::TexelCopyBufferInfo { buffer: &self.buffer, layout: wgpu::TexelCopyBufferLayout { offset: self.block.offset(slot), bytes_per_row: Some(min_framelink::msg::gpu_row_bytes(width) as u32), rows_per_image: Some(height) } },
            wgpu::TexelCopyTextureInfo { texture: &planes.textures[0], mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::Extent3d { width, height, depth_or_array_layers: 1 });
        self.up.queue().submit([encoder.finish()]);
        self.up.queue().on_submitted_work_done(copied);
        let _ = self.up.device().poll(wgpu::PollType::Poll);
        planes
    }
}
