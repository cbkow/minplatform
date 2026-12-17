//! A file's color (`mt_task::task::Look`) as the pass that makes it: QCView's minColor chain, an OCIO chain, or a LUT alone.
//! The window's player runs the same pass, so what is seen is what is made. A file is made for an SDR screen, Rec.709 video:
//! a chain that ends in HDR is taken at its SDR twin, as QCView takes it for a screenshot (minColor at 100 nits, OCIO's
//! nearest SDR view).
use min_present::ColorPass;
use mt_task::task::Look;
use qcv_color::{model::{ClipChain, OcioChain, Stored}, ocio};
use std::{collections::HashMap, path::PathBuf, sync::{Arc, Mutex}};

pub enum Color { Min(qcv_color::Chain), Ocio(OcioChain), Lut(String) }

/// What a look asks for. The error is a sentence.
pub fn of(look: &Look) -> Result<Color, String> {
    if look.chain.get("engine").and_then(|v| v.as_str()) == Some("lut") { return match look.chain.get("path").and_then(|v| v.as_str()) { Some(p) if !p.is_empty() => Ok(Color::Lut(p.into())), _ => Err(format!("The color \u{201c}{}\u{201d} names no LUT file.", look.name)) } }
    match Stored::from_map(&look.chain).map(|s| s.chain) {
        Some(ClipChain::MinColor(mut c)) => { c.peak_nits = 100.0; c.agx_peak = 100.0; Ok(Color::Min(c)) }
        Some(ClipChain::Ocio(o)) => Ok(Color::Ocio(o)), None => Err(format!("The color \u{201c}{}\u{201d} cannot be read.", look.name)),
    }
}
/// Two looks with the same key are the same pass.
pub fn key(look: &Look) -> String { serde_json::to_string(&look.chain).unwrap_or_default() }

/// Where the OCIO configs that come with the application are: `MT_OCIO_CONFIGS`, beside the program, in the bundle, else
/// this workspace's copy (QCView's).
pub fn configs_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("MT_OCIO_CONFIGS") { return d.into() }
    let exe = std::env::current_exe().unwrap_or_default(); let dir = exe.parent().unwrap_or(std::path::Path::new(""));
    let c = [dir.join("assets/OCIO"), dir.join("../Resources/assets/OCIO"), exe.ancestors().nth(3).map(|r| r.join("apps/qcv/assets/OCIO")).unwrap_or_default(), concat!(env!("CARGO_MANIFEST_DIR"), "/../../apps/qcv/assets/OCIO").into()];
    c.iter().find(|p| p.is_dir()).cloned().unwrap_or_else(|| c[0].clone())
}
/// A config by its key: a folder that comes with the application (`ACES_2.0`), or a file's path. Read once.
pub fn config(key: &str) -> Result<Arc<ocio::Config>, String> {
    static KEPT: Mutex<Option<HashMap<String, Arc<ocio::Config>>>> = Mutex::new(None);
    let mut k = KEPT.lock().unwrap_or_else(|e| e.into_inner()); let k = k.get_or_insert_with(HashMap::new); if let Some(c) = k.get(key) { return Ok(c.clone()) }
    let name = if key == "Blender5.2" { "Blender5.3" } else { key };
    let path = if name.contains('/') || name.contains('\\') || name.ends_with(".ocio") { native(name) } else { configs_dir().join(name).join("config.ocio").to_string_lossy().into_owned() };
    if !std::path::Path::new(&path).is_file() { return Err(format!("The OCIO config is not there: {path}.")) }
    let c = ocio::Config::open(&path).map_err(|e| format!("The OCIO config cannot be read: {}.", e.trim_end_matches('.')))?; k.insert(key.into(), c.clone()); Ok(c)
}
fn native(p: &str) -> String { min_paths::map::to_native(p, min_paths::Os::current()) }

/// The pass, set up: OCIO's shader is generated and compiled here, which takes a moment (seconds on Windows the first time).
pub fn pass(device: &wgpu::Device, queue: &wgpu::Queue, c: &Color) -> Result<Box<dyn ColorPass + Send>, String> {
    match c {
        Color::Min(chain) => Ok(Box::new(qcv_color::MinColorPass::new(device, queue, *chain))),
        Color::Lut(p) => { let p = native(p); if !std::path::Path::new(&p).is_file() { return Err(format!("The LUT is not there: {p}.")) } Ok(Box::new(ocio::OcioPass::lut(device, queue, &p).map_err(|e| format!("The LUT cannot be used: {}.", e.trim_end_matches('.')))?)) }
        Color::Ocio(o) => {
            let cfg = config(&o.config)?; let view = ocio::sdr_view(&cfg.views(), &o.view).unwrap_or_else(|| o.view.clone());
            let spec = ocio::Spec { input: o.input.clone(), look: o.look.clone(), view, scene_lut: if o.scene_lut.is_empty() { String::new() } else { native(&o.scene_lut) }, ccc_id: o.ccc_id.clone() };
            Ok(Box::new(ocio::OcioPass::new(device, queue, &cfg, spec, o.knee).map_err(|e| format!("The OCIO color cannot be set up: {}.", e.trim_end_matches('.')))?))
        }
    }
}

/// The colors that come with the application: QCView's.
pub fn built_in() -> Vec<Look> { qcv_color::model::builtins().into_iter().map(|p| Look { name: p.name, chain: Stored { preset: String::new(), ..p.stored }.to_map() }).collect() }
/// The colors a person saved in QCView, by its settings file. None when there are none, or they cannot be read from here.
pub fn saved(settings_file: &std::path::Path) -> Vec<Look> { qcv_color::model::Library::load(Some(settings_file)).user.into_iter().map(|p| Look { name: p.name, chain: p.stored.to_map() }).collect() }
