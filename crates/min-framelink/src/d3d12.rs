//! A block on the GPU, Windows: one Direct3D 12 buffer made shareable under a name, cut into slots as a memory block
//! is (canon row 633). The HOST makes it on the adapter it draws with; a provider opens it by name - with Direct3D,
//! as here, or with whatever it decodes with that can take such a buffer in. The frames in it are never in host
//! memory. Its name on the wire is a memory block's (`/name`), and `Local\name` to the system.
use std::ffi::c_void;
use std::io;
use windows::core::{Interface, HSTRING, PCWSTR};
use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory6, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

fn err<E: std::fmt::Display>(what: &'static str) -> impl FnOnce(E) -> io::Error { move |e| io::Error::other(format!("{what}: {e}")) }
fn system_name(name: &str) -> io::Result<HSTRING> {
    let bare = name.trim_start_matches('/');
    if bare.is_empty() || bare.contains(['\\', '/', '\0']) { return Err(io::Error::new(io::ErrorKind::InvalidInput, "the block's name")) }
    Ok(HSTRING::from(format!("Local\\{bare}")))
}

/// An adapter and a device on it.
pub struct Card { pub device: ID3D12Device, /** the adapter's LUID as the link writes it */ pub adapter: String, pub name: String }
/// The adapter with that LUID, or - None - the system's first choice for performance (software adapters are passed over).
pub fn card(adapter: Option<&str>) -> io::Result<Card> { unsafe {
    let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(err("DXGI"))?;
    for i in 0.. {
        let Ok(a) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) else { break };
        let d = a.GetDesc1().map_err(err("the adapter"))?;
        let luid = format!("{:08x}{:08x}", d.AdapterLuid.HighPart as u32, d.AdapterLuid.LowPart);
        if d.VendorId == 0x1414 || adapter.is_some_and(|want| want != luid) { continue }
        let mut device: Option<ID3D12Device> = None;
        D3D12CreateDevice(&a, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(err("a Direct3D 12 device"))?;
        return Ok(Card { device: device.ok_or_else(|| io::Error::other("no device"))?, adapter: luid, name: String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string() })
    }
    Err(io::Error::new(io::ErrorKind::NotFound, "no such adapter with Direct3D 12"))
} }

unsafe fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, flags: D3D12_HEAP_FLAGS, bytes: u64, state: D3D12_RESOURCE_STATES) -> io::Result<ID3D12Resource> {
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Alignment: 0, Width: bytes, Height: 1, DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT_UNKNOWN, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, Flags: D3D12_RESOURCE_FLAG_NONE };
    let mut out: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&props, flags, &desc, state, None, &mut out) }.map_err(err("a buffer on the GPU"))?;
    out.ok_or_else(|| io::Error::other("no buffer"))
}

pub struct GpuBlock { pub resource: ID3D12Resource, handle: Option<HANDLE>, slots: u32, slot_bytes: u64 }
unsafe impl Send for GpuBlock {}
unsafe impl Sync for GpuBlock {}
impl GpuBlock {
    /// The host's call: the buffer, and a shared handle for it under the name. The name goes with the handle: there
    /// is nothing to unlink, and nothing is left when both ends are gone.
    pub fn create(device: &ID3D12Device, name: &str, slots: u32, slot_bytes: u64) -> io::Result<GpuBlock> { unsafe {
        if slots == 0 || slot_bytes == 0 { return Err(io::Error::new(io::ErrorKind::InvalidInput, "a block needs slots, and bytes in them")) }
        let resource = buffer(device, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_FLAG_SHARED, slots as u64 * slot_bytes, D3D12_RESOURCE_STATE_COMMON)?;
        let handle = device.CreateSharedHandle(&resource, None, GENERIC_ALL.0, &system_name(name)?).map_err(err("a shared handle for the block"))?;
        Ok(GpuBlock { resource, handle: Some(handle), slots, slot_bytes })
    } }
    /// A provider's call, where it writes with Direct3D itself: the device must be on the adapter the host named.
    pub fn open(device: &ID3D12Device, name: &str, slots: u32, slot_bytes: u64) -> io::Result<GpuBlock> { unsafe {
        let handle = device.OpenSharedHandleByName(&system_name(name)?, GENERIC_ALL.0).map_err(err("the block's shared handle"))?;
        let mut resource: Option<ID3D12Resource> = None;
        let opened = device.OpenSharedHandle(handle, &mut resource);
        let _ = CloseHandle(handle);
        opened.map_err(err("the block on this adapter"))?;
        let resource = resource.ok_or_else(|| io::Error::other("no block"))?;
        if resource.GetDesc().Width < slots as u64 * slot_bytes { return Err(io::Error::new(io::ErrorKind::InvalidInput, "the block is smaller than its slots")) }
        Ok(GpuBlock { resource, handle: None, slots, slot_bytes })
    } }
    pub fn slots(&self) -> u32 { self.slots }
    pub fn slot_bytes(&self) -> u64 { self.slot_bytes }
    /// Where slot `n` starts in the buffer.
    pub fn offset(&self, n: u32) -> u64 { assert!(n < self.slots); n as u64 * self.slot_bytes }
}
impl Drop for GpuBlock { fn drop(&mut self) { if let Some(h) = self.handle.take() { unsafe { let _ = CloseHandle(h); } } } }

/// Bytes into and out of a block through host memory, each call waited for: what a provider that has its frames in
/// memory writes with, and what a test reads with. (A provider that decodes on the GPU writes without it.)
pub struct Mover { device: ID3D12Device, queue: ID3D12CommandQueue, alloc: ID3D12CommandAllocator, list: ID3D12GraphicsCommandList, fence: ID3D12Fence, event: HANDLE, mark: u64, staging: Option<(ID3D12Resource, u64, bool)> }
unsafe impl Send for Mover {}
impl Mover {
    pub fn new(device: &ID3D12Device) -> io::Result<Mover> { unsafe {
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).map_err(err("a queue"))?;
        let alloc: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(err("an allocator"))?;
        let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).map_err(err("a list"))?;
        list.Close().map_err(err("close"))?;
        Ok(Mover { device: device.clone(), queue, alloc, list, fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(err("a fence"))?, event: CreateEventW(None, false, false, PCWSTR::null()).map_err(err("an event"))?, mark: 0, staging: None })
    } }
    fn staging(&mut self, bytes: u64, upload: bool) -> io::Result<ID3D12Resource> { unsafe {
        if let Some((r, len, up)) = &self.staging && *len >= bytes && *up == upload { return Ok(r.clone()) }
        let r = if upload { buffer(&self.device, D3D12_HEAP_TYPE_UPLOAD, D3D12_HEAP_FLAG_NONE, bytes, D3D12_RESOURCE_STATE_GENERIC_READ)? } else { buffer(&self.device, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_FLAG_NONE, bytes, D3D12_RESOURCE_STATE_COPY_DEST)? };
        self.staging = Some((r.clone(), bytes, upload));
        Ok(r)
    } }
    unsafe fn run(&mut self, copy: impl FnOnce(&ID3D12GraphicsCommandList)) -> io::Result<()> { unsafe {
        self.alloc.Reset().map_err(err("reset"))?; self.list.Reset(&self.alloc, None).map_err(err("reset"))?;
        copy(&self.list);
        self.list.Close().map_err(err("close"))?;
        self.queue.ExecuteCommandLists(&[Some(self.list.cast().map_err(err("the list"))?)]);
        self.mark += 1;
        self.queue.Signal(&self.fence, self.mark).map_err(err("signal"))?;
        if self.fence.GetCompletedValue() < self.mark { self.fence.SetEventOnCompletion(self.mark, self.event).map_err(err("wait"))?; WaitForSingleObject(self.event, INFINITE); }
        Ok(())
    } }
    /// `bytes` to the block at `offset`.
    pub fn write(&mut self, block: &GpuBlock, offset: u64, bytes: &[u8]) -> io::Result<()> { unsafe {
        let up = self.staging(bytes.len() as u64, true)?;
        let mut p: *mut c_void = std::ptr::null_mut();
        up.Map(0, None, Some(&mut p)).map_err(err("map"))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p as *mut u8, bytes.len());
        up.Unmap(0, None);
        let to = block.resource.clone();
        self.run(|l| l.CopyBufferRegion(&to, offset, &up, 0, bytes.len() as u64))
    } }
    /// `len` bytes of the block from `offset`.
    pub fn read(&mut self, block: &GpuBlock, offset: u64, len: u64) -> io::Result<Vec<u8>> { unsafe {
        let back = self.staging(len, false)?;
        let from = block.resource.clone();
        self.run(|l| l.CopyBufferRegion(&back, 0, &from, offset, len))?;
        let mut p: *mut c_void = std::ptr::null_mut();
        back.Map(0, None, Some(&mut p)).map_err(err("map"))?;
        let out = std::slice::from_raw_parts(p as *const u8, len as usize).to_vec();
        back.Unmap(0, None);
        Ok(out)
    } }
}
impl Drop for Mover { fn drop(&mut self) { unsafe { let _ = CloseHandle(self.event); } } }
