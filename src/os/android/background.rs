//! Wake every account on a change of network or when the person returns.
use super::{EnvUnowned, JClass};
use crate::os::{poll, Wake, Watched};
use std::sync::{Arc, Condvar, Mutex, Weak};
use std::time::{Duration, Instant};

static VISIBLE: Mutex<bool> = Mutex::new(false);
static PICTURES: Condvar = Condvar::new();
static LINE: Mutex<Line> = Mutex::new(Line { network: 0, on: false, generation: 0, listeners: Vec::new() });

struct Line {
    network: i64,
    on: bool,
    generation: u64,
    listeners: Vec<Weak<Wake>>,
}

impl Line {
    fn changed(&mut self) {
        self.generation += 1;
        self.listeners.retain(|w| {
            w.upgrade().is_some_and(|w| {
                w.ring();
                true
            })
        });
    }
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Alerts_network(_: EnvUnowned, _: JClass, network: i64) {
    let mut line = LINE.lock().unwrap();
    if line.network != network {
        line.network = network;
        line.changed();
    }
}

pub fn background(visible: bool, stay: bool) {
    let mut showing = VISIBLE.lock().unwrap();
    if visible != *showing {
        *showing = visible;
        if visible {
            PICTURES.notify_all();
        }
    }
    let mut line = LINE.lock().unwrap();
    let on = visible || stay;
    if line.on != on {
        line.on = on;
        line.changed();
    }
}

pub fn wait_picture() {
    drop(PICTURES.wait_while(VISIBLE.lock().unwrap(), |visible| !*visible).unwrap());
}

pub struct Network {
    _ring: Arc<Wake>,
    news: Wake,
    generation: u64,
    pub heartbeat: Duration,
}

impl Network {
    pub fn new() -> std::io::Result<Self> {
        let (ring, news) = Wake::pair()?;
        let ring = Arc::new(ring);
        let mut line = LINE.lock().unwrap();
        line.listeners.retain(|w| w.strong_count() > 0);
        line.listeners.push(Arc::downgrade(&ring));
        Ok(Self { _ring: ring, news, generation: line.generation, heartbeat: Duration::from_secs(60) })
    }

    pub fn watch(&self) -> Watched {
        self.news.watch()
    }

    pub fn changed(&self) -> bool {
        LINE.lock().unwrap().generation != self.generation
    }

    /// Wait without dialing when offline. A change cuts short ordinary backoff.
    pub fn wait(&mut self, wake: &Wake, until: Instant, limited: bool) -> bool {
        let now = Instant::now();
        let until = if until > now && !*VISIBLE.lock().unwrap() { until.max(now + self.heartbeat) } else { until };
        loop {
            self.news.drain();
            if wake.drain() {
                return false;
            }
            let line = LINE.lock().unwrap();
            let online = line.on && line.network != 0;
            let left = until.saturating_duration_since(Instant::now());
            if online && (left.is_zero() || !limited && self.generation != line.generation) {
                self.generation = line.generation;
                return true;
            }
            drop(line);
            poll(&mut [wake.watch(), self.watch()], if online { left } else { Duration::MAX });
        }
    }
}
