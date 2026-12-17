//! What people who know FFmpeg write. Three things, from the safest on:
//! - **options** of the encoder, as FFmpeg writes them (`-tune film -x264-params keyint=48`): names and values given to the
//!   encoder and to nothing else. What would read or write files, and what the application does itself, is refused in words.
//! - a **pasted command** ([`paste`]), taken apart into a delivery: what was used, what the application does itself, what
//!   finds no place.
//! - a **command** of its own ([`Command lines`](expand)): FFmpeg's program run as written, with places for the file and the output.
use crate::{delivery::{Aim, Codec, Container, Delivery, ProRes, Size, Speed}, sound::SoundChoice};

/// Words as a shell splits them: quotes keep spaces, a backslash keeps the next sign - except before a letter or a digit, where
/// it is part of a Windows path. A backslash or a `^` at a line's end joins the next line.
pub fn words(line: &str) -> Result<Vec<String>, String> {
    let (mut out, mut cur, mut quote, mut begun) = (vec![], String::new(), None, false); let mut it = line.chars().peekable();
    while let Some(c) = it.next() {
        match (c, quote) {
            (q, Some(x)) if q == x => quote = None,
            ('\\', None | Some('"')) if it.peek().is_some_and(|n| !n.is_alphanumeric() && *n != '\\') => { let n = it.next().expect("looked at"); if n != '\n' { cur.push(n); begun = true; } }
            (_, Some(_)) => cur.push(c),
            ('"' | '\'', None) => { quote = Some(c); begun = true; }
            (c, None) if c.is_whitespace() => if std::mem::take(&mut begun) { out.push(std::mem::take(&mut cur)); },
            _ => { cur.push(c); begun = true; }
        }
    }
    if quote.is_some() { return Err("A quotation mark is not closed.".into()) } if begun { out.push(cur); } Ok(out)
}
fn quoted(w: &str) -> String { if !w.is_empty() && !w.chars().any(|c| c.is_whitespace() || "\"'".contains(c)) { w.into() } else if !w.contains('"') { format!("\"{w}\"") } else { format!("'{w}'") } }

/// The stream named after a colon is always ours: `b:v` is `b`.
fn plain(k: &str) -> &str { let k = k.trim_start_matches('-'); k.strip_suffix(":v:0").or(k.strip_suffix(":v")).unwrap_or(k) }
/// What the application does, by FFmpeg's names.
fn ours(k: &str) -> Option<&'static str> {
    Some(match k {
        "i" | "y" | "n" | "map" | "f" | "movflags" | "pass" | "hide_banner" | "loglevel" | "v" | "stats" | "nostats" | "nostdin" | "stdin" | "progress" | "video_track_timescale" | "map_metadata" | "dn" | "sn" => "reading and writing the files", "ss" | "t" | "to" | "frames" | "vframes" | "sseof" => "the trim",
        "r" | "fps_mode" | "vsync" => "the frame rate, which stays the file's", "s" | "aspect" => "the size", "color_primaries" | "color_trc" | "colorspace" | "color_range" | "chroma_sample_location" => "the color tags", "timecode" => "the timecode", "c" | "codec" | "vcodec" => "the format", "hwaccel" | "init_hw_device" | "hwaccel_output_format" | "filter_hw_device" => "decoding", _ => return None })
}
fn filter(k: &str) -> bool { matches!(k, "vf" | "filter" | "filter_complex" | "lavfi" | "af" | "filter:a" | "filter_script" | "filter_complex_script") }
/// Options of x264 and x265, inside their parameters, that name files.
const FILES: [&str; 22] = ["stats", "qpfile", "cqmfile", "cqm", "dump-yuv", "dump_yuv", "tcfile-in", "tcfile-out", "opencl-clbin", "csv", "csv-log-level", "recon", "analysis-save", "analysis-load", "analysis-reuse-file", "lambda-file", "zonefile", "scaling-list", "dhdr10-info", "nalu-file", "svt-hdr", "log-file"];

/// The encoder's options, in the order they were written. The error is a sentence for the user.
pub fn parse(text: &str) -> Result<Vec<(String, String)>, String> {
    let w = words(text)?; let mut v = vec![]; let mut i = 0;
    while i < w.len() {
        let Some(k) = w[i].strip_prefix('-').filter(|k| k.starts_with(|c: char| c.is_ascii_alphabetic())) else { return Err(format!("\u{201c}{}\u{201d} is not an option: options are written -name value.", w[i])) }; let k = plain(k).to_string();
        if let Some(what) = ours(&k) { return Err(format!("-{k} is not the encoder's: the application takes care of {what}.")) } if filter(&k) { return Err(format!("-{k} is a filter. A filter needs a command of its own.")) }
        if k.contains(':') { return Err(format!("-{k} is for another stream. Only the picture's encoder takes options here.")) } if k == "passlogfile" { return Err("-passlogfile names a file, which options here cannot.".into()) }
        let Some(x) = w.get(i + 1) else { return Err(format!("-{k} has no value.")) };
        if k.ends_with("-params") || k.ends_with("opts") || k == "stats" { for p in x.split(':') { let n = p.split('=').next().unwrap_or(""); if FILES.contains(&n.trim_start_matches("no-")) { return Err(format!("{n} in -{k} names a file, which options here cannot.")) } } }
        v.push((k, x.clone())); i += 2;
    }
    Ok(v)
}

/// A pasted command, taken apart.
#[derive(Clone, Debug, PartialEq)]
pub struct Pasted { pub delivery: Delivery, pub used: Vec<String>, pub ours: Vec<String>, /// not possible as a delivery of this kind: a command of its own can do it
    pub lost: Vec<String> }
pub fn paste(text: &str) -> Result<Pasted, String> {
    let mut w = words(text.trim())?; if w.first().is_some_and(|f| { let n = f.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase(); n == "ffmpeg" || n == "ffmpeg.exe" }) { w.remove(0); } if !w.iter().any(|x| x.starts_with('-')) { return Err("This is not an FFmpeg command.".into()) }
    let (mut codec, mut crf, mut preset, mut bitrate, mut max, mut profile, mut kbps, mut size, mut sound, mut out) = (None::<String>, None::<u8>, None, None, None, None, None, None, SoundChoice::AsIs, None::<String>); let (mut rest, mut used, mut mine, mut lost) = (vec![], vec![], vec![], vec![]); let mut i = 0;
    const FLAGS: [&str; 12] = ["y", "n", "an", "vn", "sn", "dn", "hide_banner", "nostats", "stats", "nostdin", "shortest", "copyts"];
    while i < w.len() {
        let Some(k) = w[i].strip_prefix('-').filter(|k| k.starts_with(|c: char| c.is_ascii_alphabetic())) else { out = Some(w[i].clone()); i += 1; continue }; let name = k.to_string(); let k = plain(&name).to_string();
        if FLAGS.contains(&k.as_str()) { i += 1; if k == "an" { sound = SoundChoice::Silent; used.push("No sound".into()); } else if ours(&k).is_none() { lost.push(format!("-{k}")); } continue }
        let Some(x) = w.get(i + 1).cloned() else { return Err(format!("-{name} has no value.")) }; i += 2; let said = format!("-{name} {}", quoted(&x));
        match k.as_str() {
            "c" | "codec" | "vcodec" => if x == "copy" { mine.push(format!("{said} (ProRes is copied by itself where nothing changes)")); } else { codec = Some(x) },
            "crf" => match x.parse::<f64>() { Ok(q) if q.fract() == 0.0 && (1.0..=51.0).contains(&q) => crf = Some(q as u8), _ => rest.push(("crf".to_string(), x)) }, "preset" => preset = Some(x), "b" | "vb" => bitrate = Some(x), "maxrate" => max = Some(x), "bufsize" => rest.push((k, x)), "profile" => profile = Some(x),
            "c:a" | "codec:a" | "acodec" => match x.as_str() { "copy" | "aac" => mine.push(format!("{said} (kept as it is, or AAC in an MP4)")), a if a.starts_with("pcm_") => mine.push(format!("{said} (kept as it is)")), _ => lost.push(said) },
            "b:a" | "ab" => match rate(&x) { Some(b) => { kbps = Some((b / 1000) as u32); used.push(format!("Sound at {} kbps", b / 1000)); } None => lost.push(said) }, "ac" | "ar" | "channel_layout" | "q:a" => lost.push(said),
            "vf" | "filter" => for f in x.split(',') { let (n, a) = f.split_once('=').unwrap_or((f, "")); match n.trim() {
                "scale" => { let p: Vec<&str> = a.split(':').map(|p| p.rsplit('=').next().unwrap_or(p)).collect(); match (p.first().and_then(|v| v.parse::<i64>().ok()), p.get(1).and_then(|v| v.parse::<i64>().ok())) { (Some(a), Some(b)) if a > 0 && b > 0 => { size = Some((a as u32, b as u32)); used.push(format!("Size {a} x {b}")); } _ => lost.push(format!("{f} (choose the size)")) } }
                "pad" | "setsar" | "setdar" | "format" => mine.push(format!("{f} (bars and pixels)")), _ => lost.push(format!("{f} (a filter)")) } },
            "s" => match x.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?))) { Some((a, b)) => { size = Some((a, b)); used.push(format!("Size {a} x {b}")); } None => lost.push(said) },
            _ if filter(&k) => lost.push(format!("{said} (a filter)")), _ if k == "pass" || k == "passlogfile" => lost.push(format!("{said} (two passes)")), _ if ours(&k).is_some() => mine.push(format!("{said} ({})", ours(&k).expect("looked at"))), _ if k.contains(':') => lost.push(said), _ => rest.push((k, x)),
        }
    }
    let ext = out.as_deref().and_then(|o| o.rsplit(['/', '\\']).next()).and_then(|o| o.rsplit_once('.')).map(|e| e.1.to_lowercase()); let place = ext.as_deref().and_then(Container::of);
    let speeds = [("ultrafast", Speed::Faster), ("superfast", Speed::Faster), ("veryfast", Speed::Faster), ("faster", Speed::Faster), ("fast", Speed::Fast), ("medium", Speed::Medium), ("slow", Speed::Slow), ("slower", Speed::Slower)];
    let enc = codec.unwrap_or_else(|| { mine.push("No format was named: H.264, as FFmpeg would".into()); "libx264".into() });
    let mut speed = Speed::Medium; let aim = |q: u8| match &bitrate { Some(b) if crf.is_none() => match rate(b) { Some(a) => { let m = max.as_deref().and_then(rate).unwrap_or(a * 2); Aim::Bitrate { average: (a / 1000) as u32, max: (m / 1000).max(a / 1000) as u32 } } None => Aim::Quality(q) }, _ => Aim::Quality(crf.unwrap_or(q)) };
    let x26 = matches!(enc.as_str(), "libx264" | "h264" | "libx265" | "hevc"); if x26 { if let Some(p) = &preset { match speeds.iter().find(|s| s.0 == p) { Some(s) if s.0 == p && !["ultrafast", "superfast", "veryfast"].contains(&p.as_str()) => speed = s.1, _ => rest.insert(0, ("preset".into(), p.clone())) } } if crf.is_some() && let Some(m) = &max { rest.push(("maxrate".into(), m.clone())); } if let Some(p) = &profile { rest.push(("profile".into(), p.clone())); } }
    let encode = match enc.as_str() {
        "libx264" | "h264" => Codec::H264 { aim: aim(23), speed }, "libx265" | "hevc" => Codec::Hevc { aim: aim(28), speed },
        "prores" | "prores_ks" | "prores_aw" | "prores_videotoolbox" => { let p = profile.as_deref().unwrap_or("2"); let p = match p { "0" | "proxy" => ProRes::Proxy, "1" | "lt" => ProRes::Lt, "3" | "hq" => ProRes::Hq, "4" | "4444" => ProRes::P4444, "5" | "4444xq" | "xq" => ProRes::P4444Xq, _ => ProRes::Standard }; rest.retain(|r| { let keep = !matches!(r.0.as_str(), "pix_fmt" | "vendor" | "qscale" | "q" | "bits_per_mb" | "alpha_bits"); if !keep { mine.push(format!("-{} {} (ProRes has its own)", r.0, r.1)); } keep }); Codec::Prores { profile: p } }
        _ => { for (k, v) in [("crf", crf.map(|c| c.to_string())), ("preset", preset.clone()), ("b", bitrate.clone()), ("maxrate", max.clone()), ("profile", profile.clone())] { if let Some(v) = v { rest.push((k.into(), v)); } } Codec::Other { encoder: enc.clone(), container: place.unwrap_or(Container::Mkv) } }
    };
    if let (Codec::H264 { aim, .. } | Codec::Hevc { aim, .. }, n) = (&encode, if matches!(encode, Codec::H264 { .. }) { "H.264" } else { "HEVC" }) { used.insert(0, match aim { Aim::Quality(q) => format!("{n}, quality {q}"), Aim::Bitrate { average, max } => format!("{n}, {average} kbps, at most {max}") }); if preset.is_some() { used.insert(1, format!("Speed {}", preset.as_deref().unwrap_or(""))); } } else { used.insert(0, match &encode { Codec::Prores { profile } => format!("ProRes {profile:?}"), _ => enc.clone() }); }
    let options = rest.iter().map(|(k, v)| format!("-{k} {}", quoted(v))).collect::<Vec<_>>(); let mut good = vec![]; for o in options { match parse(&o) { Ok(_) => { used.push(o.clone()); good.push(o) } Err(e) => lost.push(format!("{o} ({e})")) } }
    let mut d = Delivery::new("From FFmpeg", encode); if let Some(p) = place && p != d.container() && !matches!(d.encode, Codec::Other { .. }) { if matches!(d.encode, Codec::Prores { .. }) { mine.push(format!(".{} (ProRes is kept in a .mov)", p.extension())); } else { d.holder = Some(p); } } if let Some((width, height)) = size { d.size = Size::Fixed { width, height }; } d.options = good.join(" "); d.sound = sound; d.sound_kbps = kbps;
    d.check()?; Ok(Pasted { delivery: d, used, ours: mine, lost })
}
/// `20M`, `320k`, `8000000`.
fn rate(s: &str) -> Option<u64> { let (n, k) = match s.chars().last()? { 'k' | 'K' => (&s[..s.len() - 1], 1e3), 'm' | 'M' => (&s[..s.len() - 1], 1e6), _ => (s, 1.0) }; n.parse::<f64>().ok().filter(|v| *v > 0.0).map(|v| (v * k) as u64) }

/// The places a command may name, beside `{input}` and `{output}`.
pub const PLACES: [&str; 9] = ["input", "output", "temp", "name", "start", "duration", "first", "last", "frames"];
/// A pasted line as a command of its own: its first input and its output become places.
pub fn command(text: &str) -> Result<(String, String), String> {
    let mut lines = vec![]; let mut ext = None;
    for l in logical(text) {
        let mut w = words(&l)?; if w.first().is_some_and(|f| f.rsplit(['/', '\\']).next().unwrap_or("").to_lowercase().trim_end_matches(".exe") == "ffmpeg") { w.remove(0); } if w.is_empty() { continue }
        if !w.iter().any(|x| x.contains("{input}")) { if let Some(i) = w.iter().position(|x| x == "-i") && i + 1 < w.len() { w[i + 1] = "{input}".into(); } }
        if !w.iter().any(|x| x.contains("{output}")) && let Some(o) = w.last_mut() && !o.starts_with('-') && !["/dev/null", "nul", "-"].contains(&o.to_lowercase().as_str()) { if let Some((_, e)) = o.rsplit(['/', '\\']).next().unwrap_or("").rsplit_once('.') { ext = Some(e.to_lowercase()); } *o = "{output}".into(); }
        lines.push(w.iter().map(|x| quoted(x)).collect::<Vec<_>>().join(" "));
    }
    let t = lines.join("\n"); let e = ext.unwrap_or("mov".into()); check_command(&t, &e)?; Ok((t, e))
}
/// Lines, those joined that end in a backslash or a `^`.
fn logical(text: &str) -> Vec<String> { let mut v: Vec<String> = vec![]; let mut open = false; for l in text.lines() { let t = l.trim_end(); let more = t.ends_with('\\') || t.ends_with('^'); let part = if more { &t[..t.len() - 1] } else { t }; if open { let last = v.last_mut().expect("one is open"); last.push(' '); last.push_str(part); } else if !part.trim().is_empty() { v.push(part.trim().to_string()); } else { continue } open = more; } v }
pub fn check_command(text: &str, extension: &str) -> Result<(), String> {
    let l = logical(text); if l.is_empty() { return Err("The command is empty.".into()) } let mut outs = 0;
    for x in &l { for w in words(x)? { let mut r = w.as_str(); while let Some(a) = r.find('{') { let Some(n) = r[a..].find('}') else { break }; let p = &r[a + 1..a + n]; if !p.is_empty() && p.chars().all(|c| c.is_ascii_lowercase()) && !PLACES.contains(&p) { return Err(format!("{{{p}}} is not a place a command can name.")) } if p == "output" { outs += 1; } r = &r[a + n + 1..]; } } }
    if !l.iter().any(|x| x.contains("{input}")) { return Err("The command has to read {input}.".into()) } if outs != 1 { return Err("The command has to write {output}, once.".into()) }
    if extension.is_empty() || extension.len() > 5 || !extension.chars().all(|c| c.is_ascii_alphanumeric()) { return Err(format!("\u{201c}{extension}\u{201d} is not a file's ending.")) } Ok(())
}
/// The runs of a command, with its places filled in. A value is put into a word that was split before, so a space or a quote in
/// a path is only that.
pub fn expand(text: &str, value: impl Fn(&str) -> String) -> Result<Vec<Vec<String>>, String> {
    logical(text).iter().map(|l| Ok(words(l)?.into_iter().map(|w| { let mut out = String::new(); let mut r = w.as_str(); while let Some(a) = r.find('{') { let Some(n) = r[a..].find('}') else { break }; let p = &r[a + 1..a + n]; out += &r[..a]; if PLACES.contains(&p) { out += &value(p); } else { out += &r[a..=a + n]; } r = &r[a + n + 1..]; } out + r }).collect())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn words_as_a_shell_has_them() { for (a, b) in [(r#"-a "b c" 'd e'"#, vec!["-a", "b c", "d e"]), (r"C:\Media\x.mov a\ b", vec![r"C:\Media\x.mov", "a b"]), ("a \"\" b", vec!["a", "", "b"]), ("a \\\n b", vec!["a", "b"])] { assert_eq!(words(a).unwrap(), b, "{a}"); } assert!(words("a 'b").is_err()); }
    #[test] fn options_for_the_encoder_only() {
        assert_eq!(parse("-tune film -profile:v high -x264-params keyint=48:bframes=3").unwrap(), [("tune".into(), "film".into()), ("profile".into(), "high".into()), ("x264-params".to_string(), "keyint=48:bframes=3".to_string())]); assert_eq!(parse("-qmin -1").unwrap()[0].1, "-1");
        for (t, w) in [("-ss 5", "the trim"), ("-vf scale=2", "filter"), ("-x264-params stats=/tmp/x", "names a file"), ("-x265-params crf=2:csv=a", "names a file"), ("-passlogfile x", "names a file"), ("-tune", "no value"), ("film", "not an option"), ("-b:a 3", "another stream"), ("-y 1", "files")] { let e = parse(t).unwrap_err(); assert!(e.contains(w), "{t}: {e}"); }
    }
    #[test] fn a_pasted_command_is_taken_apart() {
        let p = paste("ffmpeg -i in.mov -ss 2 -c:v libx264 -crf 17 -preset slow -x264-params keyint=48 -vf scale=1920:1080 -c:a aac -b:a 320k -movflags +faststart out.mp4").unwrap(); let d = &p.delivery;
        assert_eq!((d.encode.clone(), d.size, d.sound_kbps, d.options.as_str()), (Codec::H264 { aim: Aim::Quality(17), speed: Speed::Slow }, Size::Fixed { width: 1920, height: 1080 }, Some(320), "-x264-params keyint=48")); assert!(p.lost.is_empty() && p.ours.iter().any(|o| o.contains("the trim")), "{p:?}");
        let p = paste("ffmpeg -y -i a.mov -c:v libx265 -b:v 20M -maxrate 30M -pix_fmt yuv422p10le -tag:v hvc1 -an b.mkv").unwrap(); assert_eq!((p.delivery.encode.clone(), p.delivery.container(), p.delivery.sound), (Codec::Hevc { aim: Aim::Bitrate { average: 20_000, max: 30_000 }, speed: Speed::Medium }, Container::Mkv, SoundChoice::Silent)); assert_eq!(p.delivery.pixels().as_deref(), Some("yuv422p10le")); assert_eq!(p.delivery.bits(), 10);
        let p = paste("ffmpeg -i a.mov -c:v prores_ks -profile:v 3 -vendor apl0 -pix_fmt yuv422p10le out.mov").unwrap(); assert_eq!((p.delivery.encode.clone(), p.delivery.options.as_str()), (Codec::Prores { profile: ProRes::Hq }, ""));
        let p = paste("ffmpeg -i a.mov -c:v dnxhd -profile:v dnxhr_hq -pix_fmt yuv422p out.mxf").unwrap(); assert_eq!(p.delivery.encode, Codec::Other { encoder: "dnxhd".into(), container: Container::Mxf }); assert!(p.delivery.options.contains("-profile dnxhr_hq"));
        let p = paste("ffmpeg -i a.mov -vf 'yadif,scale=1280:-2' -preset veryfast -crf 20.5 out.mp4").unwrap(); assert_eq!(p.lost.len(), 2, "{p:?}"); assert!(p.delivery.options.contains("-preset veryfast") && p.delivery.options.contains("-crf 20.5")); assert!(paste("hello there").is_err());
    }
    #[test] fn a_command_of_its_own() {
        let (t, e) = command("ffmpeg -i \"my file.mov\" -vf \"yadif, hue=s=0\" \\\n  -c:v libx264 'out dir/x.mkv'").unwrap(); assert_eq!((t.as_str(), e.as_str()), ("-i {input} -vf \"yadif, hue=s=0\" -c:v libx264 {output}", "mkv"));
        let two = command("ffmpeg -i a.mov -c:v libx264 -b:v 5M -pass 1 -passlogfile {temp}/p -f null /dev/null\nffmpeg -i a.mov -c:v libx264 -b:v 5M -pass 2 -passlogfile {temp}/p out.mp4").unwrap(); assert_eq!(two.0.lines().count(), 2);
        let r = expand(&two.0, |p| match p { "input" => "/a b/\"x\" {output}.mov".into(), "output" => "/o.mp4".into(), _ => format!("<{p}>") }).unwrap(); assert_eq!((r.len(), r[0][1].as_str(), r[1].last().unwrap().as_str()), (2, "/a b/\"x\" {output}.mov", "/o.mp4")); assert!(r[0].contains(&"<temp>/p".to_string()));
        for (t, w) in [("-i {input} x.mov", "{output}"), ("{output}", "{input}"), ("-i {input} {output} {output}", "once"), ("-i {input} {outptu}", "{outptu}"), ("", "empty")] { assert!(check_command(t, "mov").unwrap_err().contains(w), "{t}"); } assert!(check_command("-i {input} {output}", "m/v").is_err());
    }
}
