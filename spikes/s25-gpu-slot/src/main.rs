//! Spike S25 - see `docs/spikes/S25-gpu-slot.md`. Windows and an NVIDIA card only.
//!
//!   s25-gpu-slot host [FRAMES] [WIDTH HEIGHT]     makes a shared buffer on the card, starts the writer, counts
//!   s25-gpu-slot writer NAME BYTES                (started by the host) fills the buffer through CUDA when told
//!
//! The HOST stands for a viewer: a Direct3D 12 device, a buffer of one frame's size made shareable under a name, and
//! each frame a copy of it on the card into a buffer of its own (where a viewer would copy into its texture) plus a
//! look at a few of its bytes. The WRITER stands for a provider that decodes on the card: it knows nothing of
//! Direct3D, imports the named buffer into CUDA as external memory, and copies each "decoded" frame into it card to
//! card. For comparison it can also bring the same frame to host memory, the trip the spike is about avoiding.
#[cfg(not(windows))]
fn main() { eprintln!("s25-gpu-slot runs on Windows") }

#[cfg(windows)]
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let r = match a.get(1).map(String::as_str) {
        Some("host") => win::host(a.get(2).and_then(|v| v.parse().ok()).unwrap_or(240), a.get(3).and_then(|v| v.parse().ok()).unwrap_or(6144), a.get(4).and_then(|v| v.parse().ok()).unwrap_or(3456)),
        Some("writer") => win::writer(&a[2], a[3].parse().expect("bytes")),
        _ => Err("s25-gpu-slot host [FRAMES] [WIDTH HEIGHT]".into()),
    };
    if let Err(e) = r { eprintln!("s25: {e}"); std::process::exit(1) }
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::io::{BufRead, BufReader, Write};
    use std::time::Instant;
    use windows::core::{s, w, Interface, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, GENERIC_ALL, HANDLE};
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
    use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, IDXGIAdapter1, IDXGIFactory6, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE};
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

    type R<T> = Result<T, String>;
    fn e<T, E: std::fmt::Display>(what: &str) -> impl FnOnce(E) -> R<T> + '_ { move |err| Err(format!("{what}: {err}")) }
    /// The value every 32-bit word of frame `n` holds.
    fn word(n: u32) -> u32 { 0x5a00_0000 | n }

    // ------------------------------------------------------------------------------------------------ the host
    unsafe fn buffer(dev: &ID3D12Device, heap: D3D12_HEAP_TYPE, flags: D3D12_HEAP_FLAGS, bytes: u64, state: D3D12_RESOURCE_STATES) -> R<ID3D12Resource> {
        let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, Alignment: 0, Width: bytes, Height: 1, DepthOrArraySize: 1, MipLevels: 1, Format: DXGI_FORMAT_UNKNOWN, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR, Flags: D3D12_RESOURCE_FLAG_NONE };
        let mut out: Option<ID3D12Resource> = None;
        unsafe { dev.CreateCommittedResource(&props, flags, &desc, state, None, &mut out) }.or_else(e("a buffer on the card"))?;
        out.ok_or_else(|| "no buffer".to_string())
    }

    pub fn host(frames: u32, width: u64, height: u64) -> R<()> { unsafe {
        let bytes = width * height * 8;   // RGBA, half floats
        let factory: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).or_else(e("DXGI"))?;
        let (mut dev, mut card) = (None, String::new());
        for i in 0.. {
            let Ok(adapter) = factory.EnumAdapterByGpuPreference::<IDXGIAdapter1>(i, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE) else { break };
            let d = adapter.GetDesc1().or_else(e("the adapter"))?;
            // (S25_HOST_CARD=other puts the host on a card that is NOT NVIDIA's: the two-card case, where the import must be refused)
            let other = std::env::var("S25_HOST_CARD").is_ok_and(|v| v == "other");
            if (d.VendorId == 0x10DE) == other || d.VendorId == 0x1414 /* the software adapter */ { continue }
            card = String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string();
            let mut made: Option<ID3D12Device> = None;
            D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut made).or_else(e("a Direct3D 12 device"))?;
            dev = made; break
        }
        let dev = dev.ok_or("no such card with Direct3D 12 here")?;
        println!("host: Direct3D 12 on {card}; one frame is {width} x {height} half-float RGBA = {:.0} MB", bytes as f64 / 1048576.0);

        // the slot: made here, shareable, under a name the writer is told
        let name = format!("Local\\s25-slot-{}", std::process::id());
        let slot = buffer(&dev, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_FLAG_SHARED, bytes, D3D12_RESOURCE_STATE_COMMON)?;
        let shared: HANDLE = dev.CreateSharedHandle(&slot, None, GENERIC_ALL.0, &HSTRING::from(name.as_str())).or_else(e("a shared handle for the slot"))?;
        // the viewer's own buffer (its texture's stand-in) and a few bytes brought back to look at
        let mine = buffer(&dev, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_FLAG_NONE, bytes, D3D12_RESOURCE_STATE_COMMON)?;
        let look = buffer(&dev, D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_FLAG_NONE, 8192, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let queue: ID3D12CommandQueue = dev.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() }).or_else(e("a queue"))?;
        let alloc: ID3D12CommandAllocator = dev.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).or_else(e("an allocator"))?;
        let list: ID3D12GraphicsCommandList = dev.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).or_else(e("a list"))?;
        list.Close().or_else(e("close"))?;
        let fence: ID3D12Fence = dev.CreateFence(0, D3D12_FENCE_FLAG_NONE).or_else(e("a fence"))?;
        let event = CreateEventW(None, false, false, PCWSTR::null()).or_else(e("an event"))?;
        let mut mark = 0u64;
        // on the card: the slot into the viewer's buffer, and its first and last 4 KB to where they can be read
        let mut take = |check: Option<u32>| -> R<()> {
            alloc.Reset().or_else(e("reset"))?; list.Reset(&alloc, None).or_else(e("reset"))?;
            list.CopyResource(&mine, &slot);
            list.CopyBufferRegion(&look, 0, &slot, 0, 4096);
            list.CopyBufferRegion(&look, 4096, &slot, bytes - 4096, 4096);
            list.Close().or_else(e("close"))?;
            queue.ExecuteCommandLists(&[Some(list.cast().or_else(e("list"))?)]);
            mark += 1;
            queue.Signal(&fence, mark).or_else(e("signal"))?;
            if fence.GetCompletedValue() < mark { fence.SetEventOnCompletion(mark, event).or_else(e("wait"))?; WaitForSingleObject(event, INFINITE); }
            if let Some(want) = check {
                let mut p: *mut c_void = std::ptr::null_mut();
                look.Map(0, None, Some(&mut p)).or_else(e("map"))?;
                let words = std::slice::from_raw_parts(p as *const u32, 2048);
                let wrong = words.iter().filter(|v| **v != want).count();
                look.Unmap(0, None);
                if wrong != 0 { return Err(format!("the slot does not hold the frame: {wrong} of 2048 words looked at are not {want:#x} (the first is {:#x})", words[0])) }
            }
            Ok(())
        };

        let mut child = std::process::Command::new(std::env::current_exe().or_else(e("this program"))?).args(["writer", &name, &bytes.to_string()])
            .stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).spawn().or_else(e("the writer"))?;
        let (mut to, mut from) = (child.stdin.take().unwrap(), BufReader::new(child.stdout.take().unwrap()));
        let mut ask = |line: &str| -> R<String> { writeln!(to, "{line}").or_else(e("the writer's input"))?; let mut s = String::new(); from.read_line(&mut s).or_else(e("the writer's answer"))?; if s.starts_with("ok") { Ok(s.trim().to_string()) } else { Err(format!("the writer said: {}", s.trim())) } };
        println!("host: {}", ask("hello")?);

        // 1. frames into the slot on the card, each looked at
        for n in 0..8 { ask(&format!("card {n}"))?; take(Some(word(n)))?; }
        println!("host: 8 frames written through CUDA are what Direct3D reads in the slot");
        let t = Instant::now();
        for n in 0..frames { ask(&format!("card {n}"))?; take(if n % 16 == 0 { Some(word(n)) } else { None })?; }
        let card = frames as f64 / t.elapsed().as_secs_f64();
        // 2. the writer's part alone, and the viewer's part alone
        let t = Instant::now(); for n in 0..frames { ask(&format!("card {n}"))?; } let write_only = frames as f64 / t.elapsed().as_secs_f64();
        let t = Instant::now(); for _ in 0..frames { take(None)?; } let take_only = frames as f64 / t.elapsed().as_secs_f64();
        // 3. the trip being avoided: the same frame brought to host memory in the writer
        let t = Instant::now(); for n in 0..frames { ask(&format!("memory {n}"))?; } let memory = frames as f64 / t.elapsed().as_secs_f64();
        println!("host: {frames} frames each way");
        println!("  on the card, writer to slot to the viewer's buffer : {card:.0} a second");
        println!("    the writer's copy into the slot alone            : {write_only:.0} a second");
        println!("    the viewer's copy out of the slot alone          : {take_only:.0} a second");
        println!("  to host memory in the writer (no viewer upload)    : {memory:.0} a second");
        let _ = ask("bye");
        let _ = child.wait();
        let _ = CloseHandle(shared); let _ = CloseHandle(event);
        Ok(())
    } }

    // ---------------------------------------------------------------------------------------------- the writer
    // CUDA's driver interface as its public documentation states it, found at run time in the driver the machine has.
    // Nothing of NVIDIA's is in this repository or linked into this program.
    #[repr(C)] struct MemoryHandle { kind: u32, handle: *mut c_void, name: *const c_void, size: u64, flags: u32, reserved: [u32; 16] }
    #[repr(C)] struct MemoryBuffer { offset: u64, size: u64, flags: u32, reserved: [u32; 16] }
    const D3D12_RESOURCE: u32 = 5; const DEDICATED: u32 = 1;
    struct Cuda {
        init: unsafe extern "system" fn(u32) -> i32, device_get: unsafe extern "system" fn(*mut i32, i32) -> i32, device_name: unsafe extern "system" fn(*mut u8, i32, i32) -> i32,
        ctx_create: unsafe extern "system" fn(*mut *mut c_void, u32, i32) -> i32, alloc: unsafe extern "system" fn(*mut u64, usize) -> i32, memset32: unsafe extern "system" fn(u64, u32, usize) -> i32,
        d_to_d: unsafe extern "system" fn(u64, u64, usize) -> i32, d_to_h: unsafe extern "system" fn(*mut c_void, u64, usize) -> i32, sync: unsafe extern "system" fn() -> i32,
        import: unsafe extern "system" fn(*mut *mut c_void, *const MemoryHandle) -> i32, mapped: unsafe extern "system" fn(*mut u64, *mut c_void, *const MemoryBuffer) -> i32,
    }
    unsafe fn cuda() -> R<Cuda> { unsafe {
        let lib = LoadLibraryW(w!("nvcuda.dll")).or_else(e("the NVIDIA driver's CUDA library"))?;
        macro_rules! f { ($n:literal) => { std::mem::transmute(GetProcAddress(lib, s!($n)).ok_or(concat!("the driver has no ", $n))?) } }
        Ok(Cuda { init: f!("cuInit"), device_get: f!("cuDeviceGet"), device_name: f!("cuDeviceGetName"), ctx_create: f!("cuCtxCreate_v2"), alloc: f!("cuMemAlloc_v2"), memset32: f!("cuMemsetD32_v2"),
            d_to_d: f!("cuMemcpyDtoD_v2"), d_to_h: f!("cuMemcpyDtoH_v2"), sync: f!("cuCtxSynchronize"), import: f!("cuImportExternalMemory"), mapped: f!("cuExternalMemoryGetMappedBuffer") })
    } }
    fn ok(what: &str, code: i32) -> R<()> { if code == 0 { Ok(()) } else { Err(format!("CUDA: {what} failed with {code}")) } }

    pub fn writer(name: &str, bytes: usize) -> R<()> { unsafe {
        let cu = cuda()?;
        ok("init", (cu.init)(0))?;
        let mut device = 0; ok("the first device", (cu.device_get)(&mut device, 0))?;
        let mut label = [0u8; 128]; ok("the device's name", (cu.device_name)(label.as_mut_ptr(), 128, device))?;
        let mut ctx = std::ptr::null_mut(); ok("a context", (cu.ctx_create)(&mut ctx, 0, device))?;
        // the slot, by its name alone: the writer has no Direct3D of its own
        let wide: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
        let desc = MemoryHandle { kind: D3D12_RESOURCE, handle: std::ptr::null_mut(), name: wide.as_ptr() as *const c_void, size: bytes as u64, flags: DEDICATED, reserved: [0; 16] };
        let mut memory = std::ptr::null_mut(); ok("importing the named Direct3D 12 buffer", (cu.import)(&mut memory, &desc))?;
        let mut slot = 0u64; ok("mapping it", (cu.mapped)(&mut slot, memory, &MemoryBuffer { offset: 0, size: bytes as u64, flags: 0, reserved: [0; 16] }))?;
        // a "decoded frame" on the card, and host memory for the comparison
        let mut frame = 0u64; ok("card memory for a frame", (cu.alloc)(&mut frame, bytes))?;
        let mut host = vec![0u8; bytes];
        let (input, output) = (std::io::stdin(), std::io::stdout());
        let say = |s: &str| { let mut o = output.lock(); let _ = writeln!(o, "{s}"); let _ = o.flush(); };
        for line in input.lock().lines() {
            let line = line.or_else(e("input"))?;
            let mut part = line.split_whitespace();
            let (what, n) = (part.next().unwrap_or(""), part.next().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0));
            let done = match what {
                "hello" => { say(&format!("ok CUDA on {}", String::from_utf8_lossy(&label).trim_end_matches('\0'))); continue }
                // the frame is "decoded" on the card (filled), then copied card to card into the slot, and the card has finished
                "card" => ok("fill", (cu.memset32)(frame, word(n), bytes / 4)).and_then(|_| ok("card to card", (cu.d_to_d)(slot, frame, bytes))).and_then(|_| ok("sync", (cu.sync)())),
                "memory" => ok("fill", (cu.memset32)(frame, word(n), bytes / 4)).and_then(|_| ok("card to memory", (cu.d_to_h)(host.as_mut_ptr() as *mut c_void, frame, bytes))).and_then(|_| ok("sync", (cu.sync)())),
                "bye" => { say("ok"); break }
                other => Err(format!("what is {other}?")),
            };
            match done { Ok(()) => say("ok"), Err(why) => say(&format!("no: {why}")) }
        }
        Ok(())
    } }
}
