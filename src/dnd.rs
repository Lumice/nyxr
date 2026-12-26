//! Files dragged onto the window under Wayland, and the clipboard. winit does neither
//! there, so this listens beside it: an event queue of its own on winit's connection,
//! on a thread that sleeps until the compositor sends something.

use crate::attach::{uri_paths, Drag, HUGE};
use crate::net::{Ev, Tx};
use crate::os::Selection;
use std::ffi::c_void;
use std::fs::File;
use std::io::{Read, Write};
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
use wayland_client::protocol::wl_data_source::{self, WlDataSource};
use wayland_client::protocol::wl_keyboard::{self, WlKeyboard};
use wayland_client::protocol::wl_pointer::{self, WlPointer};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::protocol::wl_seat::{self, WlSeat};
use wayland_client::{delegate_noop, event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};

const URIS: &str = "text/uri-list";
const PICTURES: [(&str, &str); 4] =
    [("image/png", "png"), ("image/jpeg", "jpg"), ("image/gif", "gif"), ("image/webp", "webp")];

/// The names that programs know text by, the best first.
const TEXTS: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "TEXT", "STRING"];

/// The clipboard, while there is a Wayland window.
static CLIP: Mutex<Option<Board>> = Mutex::new(None);

struct Board {
    conn: Connection,
    qh: QueueHandle<State>,
    manager: WlDataDeviceManager,
    device: WlDataDevice,
    /// The last key or click. Only who was just used may set the clipboard.
    serial: u32,
    /// What another program has copied.
    offer: Option<WlDataOffer>,
    /// What we have copied, until another program copies something.
    ours: Option<(WlDataSource, Selection)>,
}

/// Does something with the clipboard, if there is one.
fn board<T>(f: impl FnOnce(&mut Board) -> T) -> Option<T> {
    CLIP.lock().unwrap_or_else(|e| e.into_inner()).as_mut().map(f)
}

/// False when the window isn't a Wayland one.
pub fn copy(data: &Selection) -> bool {
    board(|b| {
        let source = b.manager.create_data_source(&b.qh, data.clone());
        let types: &[&str] = match data {
            Selection::Text(_) => &TEXTS,
            Selection::Png(_) => &["image/png"],
        };
        for &t in types {
            source.offer(t.into());
        }
        b.device.set_selection(Some(&source), b.serial);
        // The old one is cancelled by the compositor, and goes then.
        b.ours = Some((source, data.clone()));
        b.conn.flush().is_ok()
    })
    .unwrap_or(false)
}

/// What can be pasted.
pub enum Held {
    Ours(Selection),
    /// Something of another program, in these kinds.
    Theirs(Vec<String>),
}

/// None when the window isn't a Wayland one.
pub fn held() -> Option<Held> {
    board(|b| match (&b.ours, &b.offer) {
        (Some((_, data)), _) => Held::Ours(data.clone()),
        (None, Some(o)) => {
            Held::Theirs(o.data::<Types>().and_then(|t| t.0.lock().ok().map(|v| v.clone())).unwrap_or_default())
        }
        (None, None) => Held::Theirs(Vec::new()),
    })
}

pub fn text_pipe(types: &[String]) -> Option<std::io::PipeReader> {
    let mime = TEXTS.iter().find(|t| types.iter().any(|s| s == **t))?;
    board(|b| ask(&b.conn, b.offer.as_ref()?, mime))?
}

/// Reads what another program has copied.
pub fn read(mime: &str) -> Option<Vec<u8>> {
    // Only asks while the clipboard is locked, and waits for the answer after that.
    let r = board(|b| ask(&b.conn, b.offer.as_ref()?, mime))??;
    drain(r, HUGE)
}

/// Hands our selection to another program, giving up if it stops reading.
fn give(mut to: File, data: &[u8]) {
    for part in data.chunks(4096) {
        let mut p = libc::pollfd { fd: to.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
        // A pipe that is ready has room for this much.
        // SAFETY: one valid pollfd.
        if unsafe { libc::poll(&mut p, 1, 5000) } <= 0 || to.write_all(part).is_err() {
            return;
        }
    }
}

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
    keys: Option<WlKeyboard>,
    pointer: Option<WlPointer>,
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
            keys: None,
            pointer: None,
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

    /// Says what we had on the clipboard, which goes with us.
    pub fn stop(self) -> Option<Selection> {
        let board = CLIP.lock().unwrap_or_else(|e| e.into_inner()).take();
        self.stop.store(true, Ordering::Relaxed);
        // The answer to this wakes the thread.
        self.conn.display().sync(&self.qh, ());
        let _ = self.conn.flush();
        let _ = self.done.recv_timeout(Duration::from_millis(500));
        board?.ours.map(|o| o.1)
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

fn ask(conn: &Connection, offer: &WlDataOffer, mime: &str) -> Option<std::io::PipeReader> {
    let (r, w) = std::io::pipe().ok()?;
    offer.receive(mime.into(), w.as_fd());
    conn.flush().ok()?;
    Some(r)
}

fn receive(conn: &Connection, offer: &WlDataOffer, mime: &str, most: u64) -> Option<Vec<u8>> {
    drain(ask(conn, offer, mime)?, most)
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
    fn event(s: &mut Self, reg: &WlRegistry, e: wl_registry::Event, _: &(), conn: &Connection, qh: &QueueHandle<Self>) {
        let wl_registry::Event::Global { name, interface, version } = e else { return };
        match interface.as_str() {
            "wl_seat" if s.seat.is_none() => s.seat = Some(reg.bind(name, version.min(5), qh, ())),
            "wl_data_device_manager" => s.manager = Some(reg.bind(name, version.min(3), qh, ())),
            _ => return,
        }
        if let (None, Some(m), Some(seat)) = (&s.device, &s.manager, &s.seat) {
            let device = m.get_data_device(seat, qh, ());
            *CLIP.lock().unwrap_or_else(|e| e.into_inner()) = Some(Board {
                conn: conn.clone(),
                qh: qh.clone(),
                manager: m.clone(),
                device: device.clone(),
                serial: 0,
                offer: None,
                ours: None,
            });
            s.device = Some(device);
        }
    }
}

impl Dispatch<WlSeat, ()> for State {
    fn event(s: &mut Self, seat: &WlSeat, e: wl_seat::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
        let wl_seat::Event::Capabilities { capabilities: WEnum::Value(can) } = e else { return };
        // Both only tell when something was pressed.
        match (can.contains(wl_seat::Capability::Keyboard), s.keys.take()) {
            (true, None) => s.keys = Some(seat.get_keyboard(qh, ())),
            (false, Some(k)) if k.version() >= 3 => k.release(),
            (_, k) => s.keys = k,
        }
        match (can.contains(wl_seat::Capability::Pointer), s.pointer.take()) {
            (true, None) => s.pointer = Some(seat.get_pointer(qh, ())),
            (false, Some(p)) if p.version() >= 3 => p.release(),
            (_, p) => s.pointer = p,
        }
    }
}

impl Dispatch<WlKeyboard, ()> for State {
    fn event(_: &mut Self, _: &WlKeyboard, e: wl_keyboard::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_keyboard::Event::Enter { serial, .. } | wl_keyboard::Event::Key { serial, .. } = e {
            board(|b| b.serial = serial);
        }
    }
}

impl Dispatch<WlPointer, ()> for State {
    fn event(_: &mut Self, _: &WlPointer, e: wl_pointer::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {
        if let wl_pointer::Event::Button { serial, .. } = e {
            board(|b| b.serial = serial);
        }
    }
}

impl Dispatch<WlDataSource, Selection> for State {
    fn event(
        _: &mut Self,
        source: &WlDataSource,
        e: wl_data_source::Event,
        data: &Selection,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            // On a thread of its own, because the reader may be slow.
            wl_data_source::Event::Send { fd, .. } => {
                let data = data.clone();
                crate::net::spawn("copied", move || give(fd.into(), data.bytes()));
            }
            wl_data_source::Event::Cancelled => {
                board(|b| b.ours.take_if(|o| o.0 == *source));
                source.destroy();
            }
            _ => {}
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
            // Only remembered. It is read when something is pasted.
            wl_data_device::Event::Selection { id } => {
                if let Some(old) = board(|b| std::mem::replace(&mut b.offer, id)).flatten() {
                    old.destroy();
                }
            }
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

delegate_noop!(State: ignore WlCallback);
delegate_noop!(State: WlDataDeviceManager);
