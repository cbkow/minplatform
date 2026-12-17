//! The batches in their order, each kept in a file of its own from the moment its files are dropped, and the workers that
//! make the outputs of those that were started.
use crate::worker::{self, Order, Say};
use mt_task::task::{Output, State, Task, Uses};
use std::{collections::HashMap, io::{BufRead, BufReader, Write}, path::{Path, PathBuf}, process::{Child, ChildStdin, Command, Stdio}, sync::{mpsc, Arc}, time::{Duration, Instant}};

/// How many run side by side. Measured (plan, 8.4): the processor's encoders use all of it alone; Apple's ProRes hardware gains up to four.
pub fn limit(u: Uses) -> usize { match u { Uses::Disk => 2, Uses::Hardware => 3, Uses::Processor => 1 } }
const IDLE: Duration = Duration::from_secs(60);

struct Worker { child: Child, to: ChildStdin, id: u64, /// the output it makes
    on: Option<String>, idle: Instant }
/// A worker ends with whatever it started: on Windows by the job it is in (`worker::fence`), elsewhere by its group.
impl Drop for Worker { fn drop(&mut self) { #[cfg(unix)] unsafe { libc::kill(-(self.child.id() as i32), libc::SIGKILL); } let _ = self.child.kill(); let _ = self.child.wait(); } }
/// An output that runs: frames in all, and since when.
#[derive(Clone, Copy)]
pub struct Running { pub of: i64, pub since: Instant }

pub struct Queue { pub tasks: Vec<Task>, pub running: HashMap<String, Running>, workers: Vec<Worker>, next: u64, dir: Option<PathBuf>, program: Vec<String>, rx: mpsc::Receiver<(u64, Option<Say>)>, tx: mpsc::Sender<(u64, Option<Say>)>, wake: Arc<dyn Fn() + Send + Sync>, awake: crate::awake::Awake, _lock: Option<std::fs::File>, pub date: fn() -> String }

/// The queue's folder is one program's at a time.
pub fn lock(dir: &Path) -> Result<std::fs::File, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("The queue's folder cannot be made: {e}."))?; let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join("lock")).map_err(|e| format!("The queue's folder cannot be used: {e}."))?;
    f.try_lock().map_err(|_| "minTranscode is open already.".to_string())?; Ok(f)
}

impl Queue {
    /// `program`: how a worker is started. What ran when the program ended begins again.
    pub fn open(dir: Option<PathBuf>, lock: Option<std::fs::File>, program: Vec<String>, date: fn() -> String, wake: Arc<dyn Fn() + Send + Sync>) -> Queue {
        let mut tasks: Vec<(u64, Task)> = vec![];
        if let Some(d) = &dir { for e in std::fs::read_dir(d).into_iter().flatten().flatten() { let p = e.path(); if p.extension().is_none_or(|x| x != "json") { continue }
            match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|t| serde_json::from_str::<(u64, Task)>(&t).map_err(|e| e.to_string())) { Ok(t) => tasks.push(t), Err(e) => log::warn!("{}: {e}", p.display()) } } }
        tasks.sort_by_key(|t| t.0); let mut tasks: Vec<Task> = tasks.into_iter().map(|t| t.1).collect();
        for t in &mut tasks { for o in t.outputs.iter().filter(|o| matches!(o.state, State::Running { .. })) { if let (Some(i), Some(d)) = (t.item(&o.item), t.delivery(&o.delivery)) { worker::sweep(&t.place_of(i), &o.id, d); } } t.resume(); }
        let (tx, rx) = mpsc::channel(); let mut q = Queue { tasks, running: HashMap::new(), workers: vec![], next: 0, dir, program, rx, tx, wake, awake: Default::default(), _lock: lock, date }; q.keep_all(); q.pump(); q
    }
    fn keep(&self, i: usize) {
        let (Some(d), Some(t)) = (&self.dir, self.tasks.get(i)) else { return }; let p = d.join(format!("{}.json", t.id)); let tmp = p.with_extension("tmp");
        if let Err(e) = std::fs::write(&tmp, serde_json::to_vec(&(i as u64, t)).expect("plain data")).and_then(|_| std::fs::rename(&tmp, &p)) { log::warn!("the queue could not be kept: {e}"); }
    }
    fn keep_all(&self) { for i in 0..self.tasks.len() { self.keep(i); } }
    pub fn add(&mut self, t: Task) { self.tasks.push(t); self.keep(self.tasks.len() - 1); self.pump(); }
    /// A batch right below another.
    pub fn add_after(&mut self, i: usize, t: Task) { self.tasks.insert((i + 1).min(self.tasks.len()), t); self.keep_all(); self.pump(); }
    pub fn place(&self, id: &str) -> Option<usize> { self.tasks.iter().position(|t| t.id == id) }
    fn find(&self, output: &str) -> Option<(usize, usize)> { self.tasks.iter().enumerate().find_map(|(i, t)| t.outputs.iter().position(|o| o.id == output).map(|k| (i, k))) }

    /// What the workers said since the last look. True: something changed.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((id, said)) = self.rx.try_recv() {
            let Some(w) = self.workers.iter().position(|w| w.id == id) else { continue }; any = true; let on = self.workers[w].on.clone();
            let end = match said {
                Some(Say::Progress { frames, of }) => { if let Some(o) = &on && let Some((i, k)) = self.find(o) { self.tasks[i].outputs[k].state = State::Running { frames }; if let Some(r) = self.running.get_mut(o) { r.of = of; } } continue }
                Some(Say::Done { done, bytes }) => State::Done { file: done, bytes }, Some(Say::Failed { failed }) => State::Failed { why: failed },
                // the pipe closed: the worker is gone
                None => { self.workers.remove(w); let Some(o) = on else { continue }; if let Some((i, _)) = self.find(&o) { self.sweep(i, &o); } self.finish(&o, State::Failed { why: "The encoder ended unexpectedly on this file.".into() }); continue }
            };
            // a worker that failed is not used again: what went wrong may be its own (a graphics card that was lost)
            if matches!(end, State::Failed { .. }) { self.workers.remove(w); if let Some(o) = &on && let Some((i, _)) = self.find(o) { self.sweep(i, o); } } else { self.workers[w].on = None; self.workers[w].idle = Instant::now(); }
            if let Some(o) = on { self.finish(&o, end); }
        }
        if any { self.pump(); } self.workers.retain(|w| w.on.is_some() || w.idle.elapsed() < IDLE); any
    }
    fn finish(&mut self, output: &str, s: State) { self.running.remove(output); if let Some((i, k)) = self.find(output) { let t = &mut self.tasks[i]; t.outputs[k].state = s; if t.is_over() { t.started = false; } self.keep(i); } }
    fn sweep(&self, i: usize, output: &str) { let t = &self.tasks[i]; if let Some((i, d)) = t.outputs.iter().find(|o| o.id == output).and_then(|o| Some((t.item(&o.item)?, t.delivery(&o.delivery)?))) { worker::sweep(&t.place_of(i), output, d); } }

    /// Start what there is room for, in the list's order.
    fn pump(&mut self) {
        loop {
            let busy = |u: Uses| self.tasks.iter().flat_map(|t| &t.outputs).filter(|o| o.uses == u && self.running.contains_key(&o.id)).count();
            let Some((i, o)) = self.tasks.iter().enumerate().find_map(|(i, t)| t.next_for(|u| busy(u) < limit(u)).map(|o| (i, o.clone()))) else { break };
            let state = match self.start(i, &o) { Ok(()) => { self.running.insert(o.id.clone(), Running { of: 0, since: Instant::now() }); State::Running { frames: 0 } } Err(why) => State::Failed { why } };
            if let Some((i, k)) = self.find(&o.id) { self.tasks[i].outputs[k].state = state; self.keep(i); }
        }
        self.awake.set(!self.running.is_empty());
    }
    fn start(&mut self, i: usize, o: &Output) -> Result<(), String> {
        let t = &self.tasks[i]; let (Some(item), Some(d)) = (t.item(&o.item), t.delivery(&o.delivery)) else { return Err("This output's settings are missing.".into()) };
        let order = serde_json::to_string(&Order { item: item.clone(), delivery: d.clone(), own_tail: t.own_tail, folder: t.place_of(item), output: o.id.clone(), date: (self.date)() }).expect("plain data");
        for _ in 0..2 {
            let w = match self.workers.iter().position(|w| w.on.is_none()) { Some(w) => w, None => { self.hire()?; self.workers.len() - 1 } };
            if writeln!(self.workers[w].to, "{order}").and_then(|_| self.workers[w].to.flush()).is_ok() { self.workers[w].on = Some(o.id.clone()); return Ok(()) }
            self.workers.remove(w);   // it had gone while it was idle
        }
        Err("The encoder could not be started.".into())
    }
    fn hire(&mut self) -> Result<(), String> {
        let mut c = Command::new(&self.program[0]); c.args(&self.program[1..]).env_remove("MT_DEMO").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::inherit());
        #[cfg(unix)] { use std::os::unix::process::CommandExt; c.process_group(0); }
        #[cfg(windows)] { use std::os::windows::process::CommandExt; c.creation_flags(0x0800_0000 | 0x0000_4000); }   // no console; below normal priority
        let mut child = c.spawn().map_err(|e| format!("The encoder could not be started: {e}."))?; let (to, out) = (child.stdin.take().expect("piped"), child.stdout.take().expect("piped")); let id = self.next; self.next += 1;
        let (tx, wake) = (self.tx.clone(), self.wake.clone());
        std::thread::spawn(move || { for l in BufReader::new(out).lines() { let Ok(l) = l else { break }; if let Ok(s) = serde_json::from_str(&l) { let _ = tx.send((id, Some(s))); wake(); } } let _ = tx.send((id, None)); wake(); });
        self.workers.push(Worker { child, to, id, on: None, idle: Instant::now() }); Ok(())
    }
    /// End what runs of a task, at once.
    fn end_running(&mut self, i: usize) {
        let ids: Vec<String> = self.tasks[i].outputs.iter().filter(|o| self.running.contains_key(&o.id)).map(|o| o.id.clone()).collect();
        for o in ids { self.workers.retain(|w| w.on.as_deref() != Some(&o)); self.running.remove(&o); self.sweep(i, &o); }
    }
    /// Change a batch, whatever it is doing: an output that is being made and is not wanted any more, or is wanted anew, is ended.
    pub fn edit(&mut self, i: usize, change: impl FnOnce(&mut Task)) {
        let was: Vec<(String, String, Option<mt_task::delivery::Delivery>)> = { let t = &self.tasks[i]; t.outputs.iter().filter(|o| self.running.contains_key(&o.id)).map(|o| (o.id.clone(), t.item(&o.item).map_or(t.folder.clone(), |i| t.place_of(i)), t.delivery(&o.delivery).cloned())).collect() };
        change(&mut self.tasks[i]); self.tasks[i].settle();
        for (o, folder, d) in was { if self.find(&o).is_some_and(|(i, k)| matches!(self.tasks[i].outputs[k].state, State::Running { .. })) { continue } self.workers.retain(|w| w.on.as_deref() != Some(&o)); self.running.remove(&o); if let Some(d) = d { worker::sweep(&folder, &o, &d); } }
        self.keep(i); self.pump();
    }
    pub fn start_batch(&mut self, i: usize) { self.tasks[i].start(); self.keep(i); self.pump(); }
    pub fn stop(&mut self, i: usize) { self.end_running(i); self.tasks[i].stop(); self.keep(i); self.pump(); }
    pub fn remove(&mut self, i: usize) { self.end_running(i); let t = self.tasks.remove(i); if let Some(d) = &self.dir { let _ = std::fs::remove_file(d.join(format!("{}.json", t.id))); } self.keep_all(); self.pump(); }
    pub fn clear_finished(&mut self) { for i in (0..self.tasks.len()).rev() { if self.tasks[i].all_done() { self.remove(i); } } }
    /// Outputs done, and all there are, in the batches that run.
    pub fn count(&self) -> (usize, usize) { self.tasks.iter().filter(|t| t.started).fold((0, 0), |(a, b), t| (a + t.outputs.iter().filter(|o| matches!(o.state, State::Done { .. })).count(), b + t.outputs.len())) }
    pub fn progress(&self, t: &Task) -> f64 { t.progress(|o| self.running.get(&o.id).map(|r| r.of)) }
    /// Seconds an output still needs, once there is something to judge by.
    pub fn left(&self, o: &Output) -> Option<f64> { let (State::Running { frames }, Some(r)) = (&o.state, self.running.get(&o.id)) else { return None }; let s = r.since.elapsed().as_secs_f64(); (*frames > 0 && s > 2.0).then(|| s / *frames as f64 * (r.of - frames).max(0) as f64) }
}
/// The program goes: what runs is ended, its half files removed, and begins again at the next start.
impl Drop for Queue { fn drop(&mut self) { for i in 0..self.tasks.len() { self.end_running(i); } } }

#[cfg(test)]
mod tests {
    use super::*;
    use mt_task::{delivery::{Delivery, Pad}, task::Item};
    /// A worker of shell script: `wrong` in the path fails (no word of hex letters: the identities in an order are made of those), `crash` ends it, `slow` takes its time, the rest is done at once.
    fn queue(dir: Option<PathBuf>) -> Queue {
        let sh = r#"while read -r l; do case "$l" in *crash*) exit 3;; *wrong*) echo '{"failed":"No good."}';; *slow*) echo '{"frames":5,"of":10}'; sleep 30;; *) echo '{"frames":1,"of":2}'; echo '{"done":"/out/x.mov"}';; esac; done"#;
        Queue::open(dir, None, vec!["/bin/sh".into(), "-c".into(), sh.into()], || "2026-12-17".into(), Arc::new(|| {}))
    }
    fn task(paths: &[&str], uses: Uses) -> Task { let mut t = Task::new("t", "/nowhere", paths.iter().map(|p| Item::new(p)).collect(), vec![Delivery::built_in().remove(0)], Pad::NONE); for o in &mut t.outputs { o.uses = uses; } t.start(); t }
    fn until(q: &mut Queue, f: impl Fn(&Queue) -> bool) { let t = Instant::now(); while !f(q) { assert!(t.elapsed() < Duration::from_secs(10), "{:?}", q.tasks.iter().flat_map(|t| &t.outputs).map(|o| &o.state).collect::<Vec<_>>()); q.poll(); std::thread::sleep(Duration::from_millis(5)); } }
    fn states(q: &Queue, i: usize) -> Vec<&'static str> { q.tasks[i].outputs.iter().map(|o| match o.state { State::Waiting => "waiting", State::Running { .. } => "running", State::Done { .. } => "done", State::Failed { .. } => "failed" }).collect() }

    #[cfg(unix)] #[test] fn one_bad_file_stops_nobody() {
        let mut q = queue(None); q.add(task(&["a", "wrong", "crash", "b"], Uses::Processor)); until(&mut q, |q| q.tasks[0].is_over()); assert_eq!(states(&q, 0), ["done", "failed", "failed", "done"]);
        assert!(matches!(&q.tasks[0].outputs[1].state, State::Failed { why } if why == "No good.")); assert!(matches!(&q.tasks[0].outputs[2].state, State::Failed { why } if why.contains("unexpectedly")));
        assert_eq!((q.count(), q.running.len()), ((0, 0), 0)); q.clear_finished(); assert_eq!(q.tasks.len(), 1, "a task with a failure stays");
    }
    #[cfg(unix)] #[test] fn limits_order_and_stop() {
        let mut q = queue(None); q.add(task(&["slow1", "slow2"], Uses::Processor)); q.add(task(&["slow3", "quick"], Uses::Processor)); q.add(task(&["copy"], Uses::Disk));
        until(&mut q, |q| states(q, 2) == ["done"]); assert_eq!((states(&q, 0), states(&q, 1)), (vec!["running", "waiting"], vec!["waiting", "waiting"]), "the processor is one's; a copy passes by");
        until(&mut q, |q| q.progress(&q.tasks[0]) == 0.25); let t = Instant::now(); q.stop(0); assert!(t.elapsed() < Duration::from_secs(2)); assert_eq!((states(&q, 0), states(&q, 1)), (vec!["waiting", "waiting"], vec!["running", "waiting"]));
        q.remove(1); assert_eq!(q.tasks.len(), 2); assert_eq!(states(&q, 0), ["waiting", "waiting"], "stopped is stopped"); q.start_batch(0); assert_eq!(states(&q, 0), ["running", "waiting"]);
    }
    #[cfg(unix)] #[test] fn a_batch_is_changed_while_it_runs() {
        let mut q = queue(None); let mut t = task(&["slow1"], Uses::Processor); t.started = false; q.add(t); assert_eq!(states(&q, 0), ["waiting"], "a batch waits for Start"); q.start_batch(0); assert_eq!(states(&q, 0), ["running"]);
        // a file more goes along; the file that was being made is taken out, and the next one has the place
        q.edit(0, |t| { t.add("quick"); }); assert_eq!(states(&q, 0), ["running", "waiting"]); q.edit(0, |t| { t.items.remove(0); }); until(&mut q, |q| states(q, 0) == ["done"]); assert!(!q.tasks[0].started && q.running.is_empty());
        // after the end: one more waits for Start
        q.edit(0, |t| { t.add("b"); }); assert_eq!((states(&q, 0), q.tasks[0].started), (vec!["done", "waiting"], false)); q.start_batch(0); until(&mut q, |q| q.tasks[0].all_done()); q.clear_finished(); assert!(q.tasks.is_empty());
    }
    #[cfg(unix)] #[test] fn a_restart_goes_on() {
        let d = std::env::temp_dir().join(format!("mt-queue-{}", std::process::id())); let _ = std::fs::remove_dir_all(&d); let l = lock(&d).unwrap(); assert!(lock(&d).unwrap_err().contains("open already"));
        let mut q = queue(Some(d.clone())); q.add(task(&["a", "slow"], Uses::Processor)); q.add(task(&["wrong"], Uses::Disk)); until(&mut q, |q| states(q, 0) == ["done", "running"] && states(q, 1) == ["failed"]);
        let kept = std::fs::read_dir(&d).unwrap().count(); drop(q); std::fs::write(d.join("x.json"), "broken").unwrap();
        let q = queue(Some(d.clone())); assert_eq!((states(&q, 0), states(&q, 1), kept), (vec!["done", "running"], vec!["failed"], 3)); drop(q); drop(l); lock(&d).unwrap(); let _ = std::fs::remove_dir_all(&d);
    }
}
