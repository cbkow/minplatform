//! A host that asks a provider for frames in a block on the GPU (canon row 633), Windows:
//!
//!   gpu_host DESCRIPTION.json CLIP [FRAME] [SCALE]
//!
//! It starts the provider the description names, opens CLIP, and asks for FRAME twice: into a memory block, and into
//! a Direct3D 12 buffer made here - then reads that buffer back and says whether the two frames are the same. It
//! counts frames a second into the block on the GPU, four under way, and into memory; and it tries a block the
//! provider must refuse (an adapter that is not there), to see that a refusal is an answer and not an end.
#[cfg(not(windows))]
fn main() { eprintln!("gpu_host runs on Windows") }

#[cfg(windows)]
fn main() {
    use min_framelink::d3d12::{card, GpuBlock, Mover};
    use min_framelink::host::Provider;
    use min_framelink::msg::*;
    use min_framelink::shm::Block;
    use std::time::{Duration, Instant};
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 3 { eprintln!("gpu_host DESCRIPTION.json CLIP [FRAME] [SCALE]"); std::process::exit(2) }
    let d: min_framelink::described::Described = serde_json::from_str(&std::fs::read_to_string(&a[1]).expect("the description")).expect("a description");
    let (frame, scale): (u64, u32) = (a.get(3).and_then(|v| v.parse().ok()).unwrap_or(0), a.get(4).and_then(|v| v.parse().ok()).unwrap_or(1));
    let (p, answers) = Provider::start(&d.executable, &d.args, "gpu-host").expect("the provider");
    let next = || -> ToHost { match answers.recv_timeout(Duration::from_secs(30)) { Ok((_, Some(m))) => m, other => panic!("the provider is gone or silent: {other:?}") } };
    let ToHost::Hello { provider, page, gpu, .. } = next() else { panic!("no hello") };
    println!("{provider}: blocks on the GPU it writes: {gpu:?}");
    if !gpu.iter().any(|g| g == "d3d12") { println!("it writes none of the kind made here: nothing to try"); return }
    p.send(&ToProvider::Open { id: p.id(), path: a[2].clone(), gamut: None, encoding: None }).unwrap();
    let ToHost::Clip(clip) = next() else { panic!("the clip did not open") };
    let size = clip.picture.sizes.iter().find(|s| s.scale == scale).expect("that size").clone();
    let (w, h, row, pitch) = (size.width, size.height, size.width as usize * 8, gpu_row_bytes(size.width) as usize);
    println!("clip: {} x {}, {} frames; asked at {w} x {h}: rows of {row} bytes, {pitch} in a block on the GPU", clip.width, clip.height, clip.frames);

    // the frame in memory, as every host gets it today
    let pid = std::process::id();
    let mem_bytes = (size.bytes.div_ceil(page.max(1)) * page.max(1)) as usize;
    let mem = Block::create(&format!("/gpuhost-m-{pid}"), 4, mem_bytes).expect("a memory block");
    p.send(&ToProvider::Attach { id: p.id(), block: 1, name: format!("/gpuhost-m-{pid}"), slots: 4, slot_bytes: mem_bytes as u64, purpose: Purpose::Frames, gpu: None }).unwrap();
    assert!(matches!(next(), ToHost::Attached { .. }), "the memory block");
    let ask = |block: u32, slot: u32, f: u64| p.send(&ToProvider::Frame { id: p.id(), clip: clip.clip, frame: f, scale, generation: 0, block, slot }).unwrap();
    ask(1, 0, frame);
    assert!(matches!(next(), ToHost::FrameDone { result: FrameResult::Made, .. }), "the frame in memory");
    let in_memory = unsafe { mem.bytes(0) }[..row * h as usize].to_vec();

    // the same frame into a block on the GPU
    let card = card(None).expect("a GPU");
    let slot_bytes = (pitch * h as usize) as u64;
    let block = GpuBlock::create(&card.device, &format!("/gpuhost-g-{pid}"), 4, slot_bytes).expect("a block on the GPU");
    let t = Instant::now();
    p.send(&ToProvider::Attach { id: p.id(), block: 2, name: format!("/gpuhost-g-{pid}"), slots: 4, slot_bytes, purpose: Purpose::GpuFrames, gpu: Some(GpuPlace { api: "d3d12".into(), adapter: card.adapter.clone() }) }).unwrap();
    match next() { ToHost::Attached { .. } => println!("a block of 4 slots of {:.0} MB on {} taken by the provider in {:.0} ms", slot_bytes as f64 / 1048576.0, card.name, t.elapsed().as_secs_f64() * 1e3), ToHost::Error { message, .. } => { println!("the provider refused the block on the GPU: {message}"); return } other => panic!("{other:?}") }
    ask(2, 0, frame);
    assert!(matches!(next(), ToHost::FrameDone { result: FrameResult::Made, .. }), "the frame on the GPU");
    let mut mover = Mover::new(&card.device).expect("a way to read the block");
    let on_gpu = mover.read(&block, block.offset(0), slot_bytes).expect("the slot read back");
    let differ: usize = (0..h as usize).map(|y| on_gpu[y * pitch..y * pitch + row].iter().zip(&in_memory[y * row..(y + 1) * row]).filter(|(a, b)| a != b).count()).sum();
    // (a provider may make the two with different machinery - a GPU for one, the CPU for the other - whose results agree
    // without being equal: the values are compared too, colour only, each difference against the larger of the pair)
    let half = |b: &[u8]| -> f32 { let v = u16::from_le_bytes([b[0], b[1]]); let (s, e, m) = (if v & 0x8000 != 0 { -1.0f32 } else { 1.0 }, ((v >> 10) & 31) as i32, (v & 1023) as f32); s * if e == 0 { m * 2f32.powi(-24) } else if e == 31 { f32::MAX } else { (1.0 + m / 1024.0) * 2f32.powi(e - 15) } };
    let (mut far, mut worst, mut values) = (0usize, 0f32, 0usize);
    for y in 0..h as usize { for x in 0..w as usize { for c in 0..3 {
        let (a, b) = (half(&on_gpu[y * pitch + x * 8 + c * 2..]), half(&in_memory[y * row + x * 8 + c * 2..]));
        let d = (a - b).abs() / a.abs().max(b.abs()).max(0.01);
        values += 1; if d > 0.01 { far += 1 } worst = worst.max(d);
    } } }
    println!("frame {frame} on the GPU against the same frame in memory: {differ} of {} bytes differ; {far} of {values} colour values are more than 1 % apart (the worst {:.2} %)  -> {}", row * h as usize, worst * 100.0,
        if differ == 0 { "THE SAME" } else if (far as f64) < values as f64 * 0.001 { "AGREE (99.9 % of values within 1 %)" } else { "DIFFERENT" });

    // and the frame into memory once more, now that the provider has written this clip to the GPU: a provider that
    // changes its machinery for the GPU is expected to give memory the same picture from then on
    ask(1, 1, frame);
    assert!(matches!(next(), ToHost::FrameDone { result: FrameResult::Made, .. }), "the frame in memory again");
    let again = &unsafe { mem.bytes(1) }[..row * h as usize];
    let differ: usize = (0..h as usize).map(|y| on_gpu[y * pitch..y * pitch + row].iter().zip(&again[y * row..(y + 1) * row]).filter(|(a, b)| a != b).count()).sum();
    println!("the frame asked into memory again: {differ} bytes differ from the GPU's  -> {}", if differ == 0 { "THE SAME" } else { "not the same" });

    // frames a second, four under way, each way
    let run = |which: u32| -> f64 {
        const FRAMES: u64 = 240;
        let t = Instant::now();
        for s in 0..4 { ask(which, s, s as u64 % clip.frames) }
        let (mut sent, mut back, mut free) = (4u64, 0u64, 0u32);
        while back < FRAMES { match next() { ToHost::FrameDone { result: FrameResult::Made, .. } => { back += 1; if sent < FRAMES { ask(which, free % 4, sent % clip.frames); sent += 1; free += 1 } } other => panic!("{other:?}") } }
        FRAMES as f64 / t.elapsed().as_secs_f64()
    };
    let (gpu_rate, mem_rate) = (run(2), run(1));
    println!("240 frames, four under way: {gpu_rate:.0} a second into the block on the GPU, {mem_rate:.0} into memory");

    // a block the provider cannot have (nothing was made under that name): it says so, and goes on
    p.send(&ToProvider::Attach { id: p.id(), block: 3, name: format!("/gpuhost-nothing-{pid}"), slots: 1, slot_bytes, purpose: Purpose::GpuFrames, gpu: Some(GpuPlace { api: "d3d12".into(), adapter: card.adapter.clone() }) }).unwrap();
    match next() { ToHost::Error { message, .. } => println!("a block that is not there is refused (\"{message}\")"), other => panic!("a block that cannot be had was answered with {other:?}") }
    ask(1, 0, frame);
    assert!(matches!(next(), ToHost::FrameDone { result: FrameResult::Made, .. }), "the provider goes on after a refusal");
    println!("and the provider goes on: a frame into memory after the refusal");
    for b in [2, 1] { p.send(&ToProvider::Detach { id: p.id(), block: b }).unwrap(); assert!(matches!(next(), ToHost::Detached { .. })); }
    p.send(&ToProvider::Bye).unwrap();
}
