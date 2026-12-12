//! Measures every line of a subtitle file in the background, nearest to the playhead first.
//!
//! The UI thread never waits for libmpv: it hands over a [`ProbeJob`], tells the worker where the playhead is
//! ([`ProbeWorker::focus`]) and collects finished measurements with [`ProbeWorker::poll`].

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

use crate::{LineInk, SubProbe};

/// One line to measure: its position in the application's list, the time at which it is on screen and its text as mpv reports it.
#[derive(Debug, Clone)]
pub struct ProbeCue {
    pub idx: usize,
    pub time: f64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct ProbeJob {
    /// A UTF-8 copy of the subtitle file (what mpv draws).
    pub sub_file: PathBuf,
    /// Picture aspect ratio (width / height) of the video.
    pub aspect: f32,
    /// Size of the video in pixels.
    pub video_size: (u32, u32),
    /// How the text is drawn (must be the player's).
    pub look: crate::SubLook,
    pub cues: Vec<ProbeCue>,
}

#[derive(Debug, Clone)]
pub struct Measured {
    pub job: u64,
    pub idx: usize,
    /// `None`: libass drew nothing for this line.
    pub ink: Option<LineInk>,
}

enum Msg {
    Job(u64, ProbeJob),
    Stop,
}

pub struct ProbeWorker {
    tx: Sender<Msg>,
    results: Receiver<Result<Measured, String>>,
    next_job: AtomicU64,
    focus: Arc<AtomicUsize>,
    current: Arc<AtomicU64>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl ProbeWorker {
    pub fn spawn() -> ProbeWorker {
        let (tx, rx) = channel::<Msg>();
        let (rtx, results) = channel::<Result<Measured, String>>();
        let focus = Arc::new(AtomicUsize::new(0));
        let current = Arc::new(AtomicU64::new(0));
        let (f, c) = (focus.clone(), current.clone());
        let handle = std::thread::Builder::new().name("sub-probe".into()).spawn(move || run(rx, rtx, f, c)).ok();
        ProbeWorker { tx, results, next_job: AtomicU64::new(1), focus, current, handle }
    }

    /// Replaces the running job. Returns its number (stamped on every [`Measured`]).
    pub fn start(&self, job: ProbeJob) -> u64 {
        let id = self.next_job.fetch_add(1, Ordering::SeqCst);
        self.current.store(id, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Job(id, job));
        id
    }

    /// Where the playhead is: measured next, then onwards and wrapping round.
    pub fn focus(&self, idx: usize) {
        self.focus.store(idx, Ordering::Relaxed);
    }

    /// Finished measurements since the last call; an `Err` is a message for the user (libmpv missing...).
    pub fn poll(&self) -> Vec<Result<Measured, String>> {
        self.results.try_iter().collect()
    }
}

impl Drop for ProbeWorker {
    fn drop(&mut self) {
        self.current.store(u64::MAX, Ordering::SeqCst);
        let _ = self.tx.send(Msg::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn run(rx: Receiver<Msg>, out: Sender<Result<Measured, String>>, focus: Arc<AtomicUsize>, current: Arc<AtomicU64>) {
    let mut probe: Option<(SubProbe, f32, (u32, u32))> = None;
    let mut pending: Option<(u64, ProbeJob)> = None;
    loop {
        let (id, job) = match pending.take() {
            Some(p) => p,
            None => match rx.recv() {
                Ok(Msg::Job(id, job)) => (id, job),
                _ => return,
            },
        };
        // the hidden instance depends on the picture's aspect: restart it when that changes
        if probe.as_ref().is_none_or(|(_, a, sz)| (a - job.aspect).abs() > 0.01 || *sz != job.video_size) {
            probe = None;
            match SubProbe::start(job.aspect, job.video_size, 800) {
                Ok(p) => probe = Some((p, job.aspect, job.video_size)),
                Err(e) => {
                    let _ = out.send(Err(e.to_string()));
                    continue;
                }
            }
        }
        let Some((p, _, _)) = probe.as_ref() else { continue };
        p.set_look(&job.look);
        if let Err(e) = p.load(&job.sub_file) {
            let _ = out.send(Err(e.to_string()));
            continue;
        }
        let mut done: HashSet<usize> = HashSet::new();
        let n = job.cues.len();
        'job: while done.len() < n {
            // a newer job, or the end of the program
            if current.load(Ordering::SeqCst) != id {
                break;
            }
            if let Ok(m) = rx.try_recv() {
                match m {
                    Msg::Job(nid, njob) => {
                        pending = Some((nid, njob));
                        break 'job;
                    }
                    Msg::Stop => return,
                }
            }
            // the first line not measured yet at or after the playhead (wrapping)
            let at = focus.load(Ordering::Relaxed);
            let start = job.cues.iter().position(|c| c.idx >= at).unwrap_or(0);
            let Some(cue) = (0..n).map(|k| &job.cues[(start + k) % n]).find(|c| !done.contains(&c.idx)) else { break };
            done.insert(cue.idx);
            // the middle of the line's time span is safer than its first instant for effects that fade in
            let res = p.measure(cue.time, &cue.text);
            let msg = match res {
                Ok(ink) => Ok(Measured { job: id, idx: cue.idx, ink }),
                Err(e) => Err(e.to_string()),
            };
            if out.send(msg).is_err() {
                return;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}
