//! Files dragged onto the window under Wayland. winit does not do that there, so
//! this listens beside it: an event queue of its own on winit's connection, on a
//! thread that sleeps until the compositor sends something.

use crate::attach::{uri_paths, Drag, HUGE};
use crate::net::{Ev, Tx};
use std::ffi::c_void;
use std::io::Read;
use std::os::fd::{AsFd, AsRawFd};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;
use wayland_client::backend::Backend;
use wayland_client::protocol::wl_callback::WlCallback;
use wayland_client::protocol::wl_data_device::{self, WlDataDevice};
use wayland_client::protocol::wl_data_device_manager::{DndAction, WlDataDeviceManager};
use wayland_client::protocol::wl_data_offer::{self, WlDataOffer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::WlSeat;
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};

const URIS: &str = "text/uri-list";
const PICTURES: [(&str, &str); 4] =
    [("image/png", "png"), ("image/jpeg", "jpg"), ("image/gif", "gif"), ("image/webp", "webp")];

pub struct Dnd {
    conn: Connection,
    qh: QueueHandle<State>,
    stop: Arc<AtomicBool>,
    done: mpsc::Receiver<()>,
}

/// The kinds of data an offer comes in.
#[derive(Default)]
struct Types(Mutex<Vec<String>>);

impl Types {
    fn has(&self, t: &str) -> bool {
        self.0.lock().is_ok_and(|v| v.iter().any(|x| x == t))
    }

    fn picture(&self) -> Option<(&'static str, &'static str)> {
        PICTURES.into_iter().find(|p| self.has(p.0))
    }
}

struct State {
    tx: Tx,
    /// Our window's `wl_surface`.
    surface: usize,
    seat: Option<WlSeat>,
    manager: Option<WlDataDeviceManager>,
    device: Option<WlDataDevice>,
    /// What is being dragged over the window, if it is something we take.
    over: Option<WlDataOffer>,
    /// The compositor agreed to a copy, so the drag may be reported finished.
    copy: bool,
}

impl Dnd {
    /// # Safety
    /// `display` and `surface` must be the live `wl_display` and `wl_surface` of the
    /// window, and `stop` must be called before either goes away.
    pub unsafe fn start(display: NonNull<c_void>, surface: NonNull<c_void>, tx: Tx) -> Option<Dnd> {
        // SAFETY: the caller keeps the display alive until `stop` returns.
        let conn = Connection::from_backend(unsafe { Backend::from_foreign_display(display.as_ptr().cast()) });
        let mut queue = conn.new_event_queue::<State>();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = State {
            tx,
            surface: surface.as_ptr() as usize,
            seat: None,
            manager: None,
            device: None,
            over: None,
            copy: false,
        };
        let stop = Arc::new(AtomicBool::new(false));
        let (finished, done) = mpsc::channel();
        let stopped = stop.clone();
        std::thread::Builder::new()
            .name("drag".into())
            .stack_size(256 << 10)
            .spawn(move || {
                while !stopped.load(Ordering::Relaxed) && queue.blocking_dispatch(&mut state).is_ok() {}
                let _ = finished.send(());
            })
            .ok()?;
        Some(Dnd { conn, qh, stop, done })
    }

    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        // The answer to this wakes the thread.
        self.conn.display().sync(&self.qh, ());
        let _ = self.conn.flush();
        let _ = self.done.recv_timeout(Duration::from_millis(500));
    }
}

/// Reads what the other program writes, giving up if it stalls or goes on for ever.
fn drain(mut r: std::io::PipeReader, most: u64) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 << 10];
    loop {
        let mut p = libc::pollfd { fd: r.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, 5000) } <= 0 {
            return None;
        }
        match r.read(&mut chunk) {
            Ok(0) => return Some(out),
            Ok(n) if (out.len() + n) as u64 <= most => out.extend_from_slice(&chunk[..n]),
            _ => return None,
        }
    }
}

fn receive(conn: &Connection, offer: &WlDataOffer, mime: &str, most: u64) -> Option<Vec<u8>> {
    let (r, w) = std::io::pipe().ok()?;
    offer.receive(mime.into(), w.as_fd());
    conn.flush().ok()?;
    drop(w);
    drain(r, most)
}

impl State {
    fn say(&self, d: Drag) {
        (self.tx)(Ev::Drag(d));
    }

    fn dropped(&mut self, conn: &Connection) {
        let Some(offer) = self.over.take() else { return };
        let Some(types) = offer.data::<Types>() else { return };
        let files = types.has(URIS).then(|| receive(conn, &offer, URIS, 1 << 20)).flatten();
        let paths = files.as_deref().map(|b| uri_paths(&String::from_utf8_lossy(b))).unwrap_or_default();
        let got = if !paths.is_empty() {
            Some(Drag::Files(paths))
        } else if let Some((mime, ext)) = types.picture() {
            receive(conn, &offer, mime, HUGE).map(|data| Drag::Data { name: format!("image.{ext}"), data })
        } else {
            files.is_some().then_some(Drag::Elsewhere)
        };
        if offer.version() >= 3 && self.copy {
            offer.finish();
        }
        offer.destroy();
        match got {
            Some(d) => self.say(d),
            None => {
                self.say(Drag::Left);
                (self.tx)(Ev::Failed("What was dropped could not be read.".into()));
            }
        }
    }
}

impl Dispatch<WlRegistry, ()> for State {
    fn event(s: &mut Self, reg: &WlRegistry, e: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = e else { return };
        match interface.as_str() {
            "wl_seat" if s.seat.is_none() => s.seat = Some(reg.bind(name, version.min(5), qh, ())),
            "wl_data_device_manager" => s.manager = Some(reg.bind(name, version.min(3), qh, ())),
            _ => return,
        }
        if let (None, Some(m), Some(seat)) = (&s.device, &s.manager, &s.seat) {
            s.device = Some(m.get_data_device(seat, qh, ()));
        }
    }
}

impl Dispatch<WlDataDevice, ()> for State {
    fn event(
        s: &mut Self,
        _: &WlDataDevice,
        e: wl_data_device::Event,
        _: &(),
        conn: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_data_device::Event::Enter { serial, surface, id: Some(offer), .. } => {
                let ours = surface.id().as_ptr() as usize == s.surface;
                let mime = offer.data::<Types>().and_then(|t| match t.has(URIS) {
                    true => Some(URIS),
                    false => t.picture().map(|p| p.0),
                });
                let Some(mime) = mime.filter(|_| ours) else {
                    offer.accept(serial, None);
                    return offer.destroy();
                };
                offer.accept(serial, Some(mime.into()));
                if offer.version() >= 3 {
                    offer.set_actions(DndAction::Copy, DndAction::Copy);
                }
                s.copy = false;
                s.over = Some(offer);
                s.say(Drag::Over);
            }
            wl_data_device::Event::Leave => {
                if let Some(offer) = s.over.take() {
                    offer.destroy();
                    s.say(Drag::Left);
                }
            }
            wl_data_device::Event::Drop => s.dropped(conn),
            // The clipboard is not read here.
            wl_data_device::Event::Selection { id: Some(offer) } => offer.destroy(),
            _ => {}
        }
    }

    event_created_child!(State, WlDataDevice, [
        wl_data_device::EVT_DATA_OFFER_OPCODE => (WlDataOffer, Types::default()),
    ]);
}

impl Dispatch<WlDataOffer, Types> for State {
    fn event(
        s: &mut Self,
        _: &WlDataOffer,
        e: wl_data_offer::Event,
        types: &Types,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            wl_data_offer::Event::Offer { mime_type } => {
                if let Ok(mut v) = types.0.lock() {
                    v.push(mime_type);
                }
            }
            wl_data_offer::Event::Action { dnd_action } => s.copy = dnd_action == WEnum::Value(DndAction::Copy),
            _ => {}
        }
    }
}

delegate_noop!(State: ignore WlSeat);
delegate_noop!(State: ignore WlCallback);
delegate_noop!(State: WlDataDeviceManager);
