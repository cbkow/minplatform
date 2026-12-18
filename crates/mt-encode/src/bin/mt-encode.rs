//! The engine from the command line, for its tests.
//!   mt-encode probe FILE
//!   mt-encode make FILE FOLDER DELIVERY [in=N] [out=N] [head=N] [tail=N] [sound=as_is|stereo|mix] [size=WxH] [color=NAME | lut=FILE | ocio=CONFIG|INPUT|VIEW[|LOOK]] [leave=1] [dither=0]
//! DELIVERY: a built-in's identity (prores-422hq, h264 ...) or a delivery's JSON file. Frames from 0; `out` is the last one kept.
use mt_task::{delivery::{Delivery, Pad, Size}, sound::SoundChoice, task::{Item, Trim}};
fn main() { mt_encode::av::quiet(); if let Err(e) = go() { eprintln!("{e}"); std::process::exit(1) } }
fn go() -> Result<(), String> {
    let a: Vec<String> = std::env::args().skip(1).collect(); let a: Vec<&str> = a.iter().map(String::as_str).collect();
    match a[..] {
        ["probe", file] => { let f = mt_encode::probe(file)?; println!("{:#?}\n{:#?}\n{:#?}\n{:?}", f.source, f.tracks, f.sounds, f.timecode); Ok(()) }
        ["make", file, folder, delivery, ref rest @ ..] => {
            let mut d = match Delivery::built_in().into_iter().find(|d| d.id == format!("builtin-{delivery}")) { Some(d) => d, None => Delivery::from_json(&std::fs::read_to_string(delivery).map_err(|e| format!("{delivery}: {e}"))?)? };
            let (mut item, mut first, mut end) = (Item::new(file), None, None);
            for r in rest { let (k, v) = r.split_once('=').ok_or(format!("{r}?"))?; let n = v.parse::<i64>(); match k { "in" => first = n.ok(), "out" => end = n.ok().map(|n| n + 1), "head" => item.head = n.ok().map(|n| Pad::Frames(n as u32)), "tail" => item.tail = n.ok().map(|n| Pad::Frames(n as u32)),
                "size" => { let (w, h) = v.split_once('x').ok_or("size=WxH")?; d.size = Size::Fixed { width: w.parse().map_err(|_| "size")?, height: h.parse().map_err(|_| "size")? } }, "dither" => d.dither = v != "0",
                "color" => item.color = Some(mt_encode::color::built_in().into_iter().find(|p| p.name == v).ok_or("no such color")?), "lut" => item.color = Some(mt_task::task::Look::lut(v)), "leave" => d.color = v != "1", "faster" => d.faster = v != "0",
                "ocio" => { let p: Vec<&str> = v.split('|').collect(); if p.len() < 3 { return Err("ocio=CONFIG|INPUT|VIEW[|LOOK]".into()) } let chain = serde_json::json!({ "engine": "ocio", "config": p[0], "input": p[1], "view": p[2], "look": p.get(3).unwrap_or(&"") }); item.color = Some(mt_task::task::Look { name: p[2].into(), chain: chain.as_object().cloned().expect("an object") }) }
                "sound" => d.sound = match v { "stereo" => SoundChoice::Stereo, "mix" => SoundChoice::MixDown51, _ => SoundChoice::AsIs }, "most" => d = d.aimed(mt_task::delivery::Aim::Size((v.parse::<f64>().map_err(|_| "most=MB")? * 1000.0) as u32)), "alpha" => d.alpha = Some(if v == "keep" { mt_task::delivery::Alpha::Keep } else { mt_task::delivery::Alpha::Flatten }), "options" => d.options = v.into(), _ => return Err(format!("{r}?")) } }
            if first.is_some() || end.is_some() { let n = mt_encode::probe(file)?.source.frames; item.trim = Some(Trim { first: first.unwrap_or(0), end: end.unwrap_or(n) }); }
            let t = std::time::Instant::now(); let id = item.id.clone();
            let r = mt_encode::run(&mt_encode::Job { item: &item, delivery: &d, own_tail: Pad::NONE, folder: folder.into(), output: &id, date: "2026-12-17" }, &std::sync::atomic::AtomicBool::new(false), &mut |_, _| {})?;
            println!("{}\t{} frames\t{:?}\t{}\t{:.2} s", r.file.display(), r.frames, r.picked.way, r.encoder, t.elapsed().as_secs_f64()); for w in r.picked.not_copied { println!("  not copied: {w}"); } Ok(())
        }
        // a line of FFmpeg as a delivery, or as a command of its own: written to a file
        ["paste", to, line] => { let p = mt_task::options::paste(line)?; println!("used {:?}\nours {:?}\nlost {:?}\nstarts {:?}", p.used, p.ours, p.lost, mt_encode::try_encoder(&p.delivery)); std::fs::write(to, p.delivery.to_json()).map_err(|e| e.to_string()) }
        ["settings", to, ending, text] => { let t = mt_task::options::typed(text)?; if !t.left_out.is_empty() { println!("left out {:?}", t.left_out); } let extension = t.extension.unwrap_or(ending.into());
            match mt_encode::command::try_settings(&t.text, &extension, &std::sync::atomic::AtomicBool::new(false)) { Ok(()) => println!("starts"), Err(e) => println!("does not start: {e}") } std::fs::write(to, Delivery::new("Settings", mt_task::delivery::Codec::Command { lines: t.text, extension }).to_json()).map_err(|e| e.to_string()) }
        ["command", to, text] => { let (lines, extension) = mt_task::options::command(text)?; std::fs::write(to, Delivery::new("Command", mt_task::delivery::Codec::Command { lines, extension }).to_json()).map_err(|e| e.to_string()) }
        _ => Err("mt-encode probe FILE | make FILE FOLDER DELIVERY [in=N] [out=N] [head=N] [tail=N] [sound=as_is|stereo|mix] [size=WxH] [color=NAME | lut=FILE | ocio=CONFIG|INPUT|VIEW[|LOOK]] [leave=1] [dither=0]".into()),
    }
}
