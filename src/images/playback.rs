//! Keep playback decoders off the window thread. One request at a time bounds
//! the decoded pictures waiting for the window to paint them.

use super::{delay, fit, frames, Anim, Img, Source, LATE};
use crate::net::{spawn, Ev, Tx};
use image::Frames;
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Weak};
use std::time::{Duration, Instant};

pub(super) struct Request {
    key: u64,
    visible: Weak<()>,
    file: Source,
    size: (u32, u32),
    at: Instant,
    due: Instant,
    count: u32,
}

pub struct Ready {
    pub(super) key: u64,
    visible: Weak<()>,
    image: Option<Img>,
    next: Instant,
}

impl Request {
    pub(super) fn new(key: u64, a: &mut Anim, at: Instant, count: u32) -> Self {
        Self {
            key,
            visible: Arc::downgrade(a.visible.get_or_insert_default()),
            file: a.file.clone(),
            size: (a.w, a.h),
            at,
            due: a.next,
            count,
        }
    }
}

impl Ready {
    pub(super) fn show(self, a: &mut Anim) -> bool {
        // It might even be back on screen already, with a different decoder.
        if self.visible.strong_count() == 0 {
            return false;
        }
        a.next = self.next;
        let Some(image) = self.image else {
            a.visible = None;
            return false;
        };
        a.cur = image;
        true
    }
}

#[derive(Default)]
pub(super) struct Decoders(HashMap<u64, (Weak<()>, Frames<'static>)>);

impl Decoders {
    fn advance(&mut self, r: &Request) -> Option<(Img, Duration)> {
        let (w, h) = r.size;
        if r.visible.strong_count() == 0 {
            return None;
        }
        if let std::collections::hash_map::Entry::Vacant(slot) = self.0.entry(r.key) {
            let mut all = frames(&r.file)?;
            // The first picture has already been shown for its full delay.
            all.by_ref().take(9).find_map(Result::ok)?;
            slot.insert((r.visible.clone(), all));
        }
        let (_, all) = self.0.get_mut(&r.key)?;
        for _ in 0..2 {
            if let Some(Ok(f)) = all.next() {
                if r.visible.strong_count() == 0 {
                    return None;
                }
                return Some((fit(f.buffer(), w, h), delay(&f)));
            }
            *all = frames(&r.file)?;
        }
        None
    }

    pub(super) fn step(&mut self, r: Request) -> Ready {
        self.prune();
        let start = Instant::now();
        let frame = self.advance(&r).filter(|_| r.visible.strong_count() != 0);
        let due = if (r.due..r.due + LATE).contains(&r.at) { r.due } else { r.at };
        let next = frame.as_ref().map_or_else(
            || r.at + Duration::from_secs(3600),
            // Leave half the time to the rest of the program.
            |(_, wait)| (due + *wait).max(r.at + start.elapsed() * 2 * r.count),
        );
        Ready { key: r.key, visible: r.visible, next, image: frame.map(|f| f.0) }
    }

    fn prune(&mut self) {
        self.0.retain(|_, (visible, _)| visible.strong_count() != 0);
    }
}

pub(super) struct Worker {
    send: mpsc::SyncSender<Option<Request>>,
    pending: Option<Weak<()>>,
}

impl Worker {
    pub(super) fn start(tx: Tx) -> Self {
        // Room for a request and a notice that a picture has gone out of sight.
        let (send, receive) = mpsc::sync_channel(2);
        spawn("animation", move || {
            let mut decoders = Decoders::default();
            for job in receive {
                match job {
                    Some(r) => tx(Ev::Frame(decoders.step(r))),
                    None => decoders.prune(),
                }
            }
        });
        Self { send, pending: None }
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn prune(&self) {
        let _ = self.send.try_send(None);
    }

    pub(super) fn request(&mut self, job: Request) -> bool {
        let visible = job.visible.clone();
        if self.send.try_send(Some(job)).is_err() {
            return false;
        }
        self.pending = Some(visible);
        true
    }

    pub(super) fn accept(&mut self, r: &Ready) -> bool {
        if !self.pending.as_ref().is_some_and(|p| p.ptr_eq(&r.visible)) {
            return false;
        }
        self.pending = None;
        true
    }
}
