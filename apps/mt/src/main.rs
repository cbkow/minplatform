//! minTranscode. Stage 1: files in, one trim, several deliveries out, on one computer (canon rows 670 on).
//! `MT_SETTINGS_DIR` moves its settings; `MT_DEMO` runs a script of its own commands (`ui.rs`, `demo`; `wait 0.5`, `quit`).
mod awake; mod clipboard; mod editor; mod shelf; mod model; mod player; mod queue; mod settings; mod ui; mod worker;
use std::{collections::VecDeque, sync::{mpsc, Arc}, time::{Duration, Instant}};
use winit31 as winit;
use winit::{application::ApplicationHandler, data_transfer::TypeHint, event::{ButtonSource, ElementState, MouseButton, MouseScrollDelta, WindowEvent}, event_loop::{ActiveEventLoop, ControlFlow, DndAction, EventLoop, EventLoopProxy}, window::{Window, WindowAttributes, WindowId}};

enum Picked { Files(Vec<String>, Option<String>), Folder(Option<std::path::PathBuf>, String, bool), Presets(Vec<String>), Lut(String), SceneLut(String), Config(String), Said(String) }
struct Shell { /// a dialog is open, and what comes back from it
    asking: bool, picked: (mpsc::Sender<Picked>, mpsc::Receiver<Picked>), ui: Option<ui::Ui>, /// the batch the last drop was for
    target: Option<String>, /// the queue's folder and the hold on it, until the window has them
    place: Option<(std::path::PathBuf, std::fs::File)>, proxy: EventLoopProxy, files: Vec<String>, demo: VecDeque<String>, demo_at: Instant }
impl Shell {
    /// The system's dialogs run beside the window, never inside one of its events: workers speak while one is open, and a loop
    /// within the loop cannot take that. What was picked comes back like any other message.
    fn asks(&mut self) {
        let Some(u) = self.ui.as_mut() else { return };
        for a in std::mem::take(&mut u.asks) {
            if a == ui::Ask::Fullscreen { u.fullscreen = !u.fullscreen; u.window.set_fullscreen(u.fullscreen.then_some(winit::monitor::Fullscreen::Borderless(None))); u.dirty = true; continue }
            if self.asking || std::env::var_os("MT_DEMO").is_some() { continue } self.asking = true; let (tx, wake) = (self.picked.0.clone(), self.proxy.clone()); let into = u.drop_target(); let d = rfd::AsyncFileDialog::new().set_parent(&**u.window);
            match a {
                // into the batch whose player is open, else a batch of their own
                ui::Ask::AddFiles => { let f = d.set_title("Add Files").add_filter("Video files", &model::VIDEO).pick_files(); std::thread::spawn(move || { let p = pollster::block_on(f).unwrap_or_default(); let _ = tx.send(Picked::Files(p.iter().map(|p| p.path().to_string_lossy().into_owned()).collect(), into)); wake.wake_up(); }); }
                ui::Ask::AddFolder => { let f = d.set_title("Add Folder").pick_folders(); std::thread::spawn(move || { let p = pollster::block_on(f).unwrap_or_default(); let _ = tx.send(Picked::Files(p.iter().map(|p| p.path().to_string_lossy().into_owned()).collect(), into)); wake.wake_up(); }); }
                ui::Ask::ChooseFolder { batch, start } => { let f = d.set_title("Where the files go").pick_folder(); std::thread::spawn(move || { let p = pollster::block_on(f).map(|p| p.path().to_path_buf()); let _ = tx.send(Picked::Folder(p, batch, start)); wake.wake_up(); }); }
                ui::Ask::ImportPreset => { let f = d.set_title("Import Presets").add_filter("Presets", &[shelf::ENDING, "json"]).pick_files(); std::thread::spawn(move || { let p = pollster::block_on(f).unwrap_or_default(); let _ = tx.send(Picked::Presets(p.iter().map(|p| p.path().to_string_lossy().into_owned()).collect())); wake.wake_up(); }); }
                ui::Ask::ExportPreset { name, text } => { let f = d.set_title("Export Preset").set_file_name(name).save_file(); std::thread::spawn(move || { let r = pollster::block_on(f).map(|p| std::fs::write(p.path(), text)); let _ = tx.send(Picked::Said(match r { Some(Err(e)) => format!("The preset could not be exported: {e}."), _ => String::new() })); wake.wake_up(); }); }
                ui::Ask::ChooseLut => { let f = d.set_title("Choose a LUT").add_filter("LUT files", &ui::LUTS).pick_file(); std::thread::spawn(move || { let p = pollster::block_on(f).map(|p| p.path().to_string_lossy().into_owned()).unwrap_or_default(); let _ = tx.send(Picked::Lut(p)); wake.wake_up(); }); }
                ui::Ask::SceneLut => { let f = d.set_title("Choose LUT").add_filter("LUT / CDL files", &["cube", "3dl", "csp", "cc", "ccc", "cdl"]).pick_file(); std::thread::spawn(move || { let p = pollster::block_on(f).map(|p| p.path().to_string_lossy().into_owned()).unwrap_or_default(); let _ = tx.send(Picked::SceneLut(p)); wake.wake_up(); }); }
                ui::Ask::OcioConfig => { let f = d.set_title("Open OCIO config").add_filter("OCIO config", &["ocio"]).pick_file(); std::thread::spawn(move || { let p = pollster::block_on(f).map(|p| p.path().to_string_lossy().into_owned()).unwrap_or_default(); let _ = tx.send(Picked::Config(p)); wake.wake_up(); }); }
                ui::Ask::Fullscreen => {}
            }
        }
    }
    fn take_picked(&mut self) { while let Ok(p) = self.picked.1.try_recv() { self.asking = false; let Some(u) = self.ui.as_mut() else { return }; match p { Picked::Files(f, into) => if !f.is_empty() { u.add_files(f, into); }, Picked::Folder(Some(p), b, start) => u.set_folder(p, &b, start), Picked::Presets(p) => u.import(p), Picked::SceneLut(p) => if !p.is_empty() { u.set_scene_lut(&p); }, Picked::Config(p) => if !p.is_empty() { u.set_ocio_config(&p); }, Picked::Lut(p) => if !p.is_empty() { u.set_color(Some(mt_task::task::Look::lut(&p))); }, Picked::Said(e) if !e.is_empty() => u.say(&e, min_ui::ToastKind::Negative), _ => {} } } }
    fn run_demo(&mut self, el: &dyn ActiveEventLoop) {
        while Instant::now() >= self.demo_at { let Some(l) = self.demo.pop_front() else { return }; if let Some(s) = l.strip_prefix("wait ") { self.demo_at = Instant::now() + Duration::from_secs_f64(s.parse().unwrap_or(0.5)); return } if l == "quit" { self.ui = None; el.exit(); return } if let Some(u) = self.ui.as_mut() { u.demo(&l); } }
    }
}
impl ApplicationHandler for Shell {
    fn can_create_surfaces(&mut self, el: &dyn ActiveEventLoop) {
        if self.ui.is_some() { return }
        // Windows shows a window white until something is drawn in it: a frame first, then the window
        let attrs = WindowAttributes::default().with_title("minTranscode").with_surface_size(winit::dpi::LogicalSize::new(1440.0, 900.0)).with_min_surface_size(winit::dpi::LogicalSize::new(1100.0, 680.0)).with_theme(Some(winit::window::Theme::Dark)).with_visible(!cfg!(windows));
        let w: Arc<Box<dyn Window>> = match el.create_window(attrs) { Ok(w) => Arc::new(w), Err(e) => { eprintln!("minTranscode: no window ({e})"); el.exit(); return } };
        let p = self.proxy.clone(); let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || p.wake_up()); let (dir, lock) = self.place.take().map_or((None, None), |(d, l)| (Some(d), Some(l)));
        let me = std::env::current_exe().map_or("minTranscode".into(), |p| p.to_string_lossy().into_owned()); let line = queue::Queue::open(dir, lock, vec![me, "--worker".into()], today, wake.clone());
        self.ui = ui::Ui::new(w.clone(), line, wake); let Some(u) = self.ui.as_mut() else { eprintln!("minTranscode: the window's content could not be set up (no graphics card)"); el.exit(); return };
        u.redraw(); w.set_visible(true); let f = std::mem::take(&mut self.files); if !f.is_empty() { u.add_files(f, None); } w.request_redraw();
    }
    fn window_event(&mut self, el: &dyn ActiveEventLoop, _id: WindowId, e: WindowEvent) {
        let Some(u) = self.ui.as_mut() else { return };
        match e {
            WindowEvent::CloseRequested => { self.ui = None; el.exit(); return }
            WindowEvent::RedrawRequested => { u.redraw(); if u.animating() { u.window.request_redraw(); } return }
            WindowEvent::SurfaceResized(z) => u.resize(z.width, z.height), WindowEvent::ScaleFactorChanged { .. } => u.dirty = true,
            WindowEvent::ModifiersChanged(m) => { let m = m.state(); u.mods = min_ui::Mods { shift: m.shift_key(), cmd: if cfg!(target_os = "macos") { m.meta_key() } else { m.control_key() } }; u.alt = m.alt_key(); }
            WindowEvent::MouseWheel { delta, .. } => { let s = u.window.scale_factor(); let dy = match delta { MouseScrollDelta::LineDelta(_, y) => y as f64 * 60.0 * s, MouseScrollDelta::PixelDelta(p) => p.y, _ => 0.0 }; u.wheel(dy); }
            WindowEvent::PointerMoved { position: p, .. } => u.pointer_event(&min_ui::Event::Move { x: p.x, y: p.y }), WindowEvent::PointerLeft { .. } => u.pointer_event(&min_ui::Event::Leave),
            WindowEvent::PointerButton { state, position: p, button: ButtonSource::Mouse(b), .. } => { let button = match b { MouseButton::Left => min_ui::Button::Primary, MouseButton::Right => min_ui::Button::Secondary, MouseButton::Middle => min_ui::Button::Middle, _ => return }; u.pointer_event(&if state == ElementState::Pressed { min_ui::Event::Down { x: p.x, y: p.y, button } } else { min_ui::Event::Up { x: p.x, y: p.y, button } }); }
            WindowEvent::KeyboardInput { event, .. } => {
                use min_ui::{Key as K, Named as N}; use qcv_player::Key as Q; use winit::keyboard::{Key, NamedKey as M};
                let (key, raw) = match &event.logical_key {
                    Key::Named(M::ArrowUp) => (K::Named(N::Up), Some(Q::Up)), Key::Named(M::ArrowDown) => (K::Named(N::Down), Some(Q::Down)), Key::Named(M::ArrowLeft) => (K::Named(N::Left), Some(Q::Left)), Key::Named(M::ArrowRight) => (K::Named(N::Right), Some(Q::Right)), Key::Named(M::Home) => (K::Named(N::Home), Some(Q::Home)), Key::Named(M::End) => (K::Named(N::End), Some(Q::End)),
                    Key::Named(M::Escape) => (K::Named(N::Escape), None), Key::Named(M::Enter) => (K::Named(N::Enter), None), Key::Named(M::Tab) => (K::Named(N::Tab), None), Key::Named(M::Delete) => (K::Named(N::Delete), None), Key::Named(M::Backspace) => (K::Named(N::Backspace), None),
                    Key::Character(c) if c.as_str() == " " => (K::Char(" ".into()), Some(Q::Space)), Key::Character(c) => (K::Char(c.to_string()), c.chars().next().map(Q::Char)), _ => return };
                u.key(&min_ui::KeyEvent { key, text: event.text.as_ref().map(|t| t.to_string()).filter(|_| !u.mods.cmd), shift: u.mods.shift, cmd: u.mods.cmd }, raw, event.state == ElementState::Pressed, event.repeat);
            }
            WindowEvent::DragEntered { id, .. } | WindowEvent::DragPosition { id, .. } => { let ok = el.data_transfer(id).map(|d| d.has_type(&TypeHint::UriList)).unwrap_or(false); let at = match &e { WindowEvent::DragPosition { position: p, .. } => (p.x, p.y), WindowEvent::DragEntered { position: Some(p), .. } => (p.x, p.y), _ => u.pointer }; u.set_drop(ok.then_some(at)); el.set_valid_dnd_actions(id, if ok { &[DndAction::Copy] } else { &[] }).ok(); }
            WindowEvent::DragLeft { .. } => u.set_drop(None), WindowEvent::DragDropped { id, .. } => { self.target = u.drop_target(); u.set_drop(None); let _ = el.fetch_data_transfer(id, &TypeHint::UriList); }
            WindowEvent::DataTransferReceived { value, .. } => if let Ok(uris) = value.try_as_uris() { let p: Vec<String> = uris.iter().filter_map(|u| min_paths::url::file_url_to_path(u)).collect(); if !p.is_empty() { u.add_files(p, self.target.take()); } },
            _ => return,
        }
        u.window.request_redraw();
    }
    fn proxy_wake_up(&mut self, _el: &dyn ActiveEventLoop) { self.take_picked(); if let Some(u) = self.ui.as_mut() { u.work(); u.window.request_redraw(); } }
    fn about_to_wait(&mut self, el: &dyn ActiveEventLoop) {
        self.asks(); if !self.demo.is_empty() { self.run_demo(el); } let Some(u) = &self.ui else { return }; if u.dirty || u.animating() { u.window.request_redraw(); }
        el.set_control_flow(if self.demo.is_empty() { ControlFlow::Wait } else { ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(15)) });
    }
}
fn today() -> String { jiff::Zoned::now().date().to_string() }
fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init(); mt_encode::av::quiet(); if std::env::args().nth(1).as_deref() == Some("--worker") { return worker::run() }
    let place = match settings::folder().map(|d| d.join("queue")) { Some(d) => match queue::lock(&d) { Ok(l) => Some((d, l)), Err(e) => { eprintln!("{e}"); if std::env::var_os("MT_DEMO").is_none() { rfd::MessageDialog::new().set_title("minTranscode").set_description(&e).show(); } return } }, None => None };

    let demo = std::env::var("MT_DEMO").map(|d| d.split(';').map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect()).unwrap_or_default();
    let el = EventLoop::new().expect("the event loop"); let proxy = el.create_proxy(); let files = std::env::args().skip(1).collect();
    let _ = el.run_app(Shell { asking: false, picked: mpsc::channel(), ui: None, target: None, place, proxy, files, demo, demo_at: Instant::now() }); qcv_player::wait_retired(Duration::from_secs(3));
}
