//! StatusNotifierItem and the small subset of DBusMenu needed by a flat menu.
use super::{Command, Ev, State, Tx};
use crate::os::bus::{check, Bus, Message, Peer, Result, S};
use std::ffi::{c_char, CStr};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

const WATCHER: &CStr = c"org.kde.StatusNotifierWatcher";
const WATCH_PATH: &CStr = c"/StatusNotifierWatcher";
const ITEM: &CStr = c"/StatusNotifierItem";
const MENU: &CStr = c"/Menu";

pub(super) struct Item {
    live: Arc<AtomicBool>,
    latest: Arc<Mutex<State>>,
    wake: UnixStream,
}

impl Item {
    pub fn new(state: State, tx: Tx) -> Option<Self> {
        let (wake, reader) = UnixStream::pair().ok()?;
        wake.set_nonblocking(true).ok()?;
        let live = Arc::new(AtomicBool::new(false));
        let latest = Arc::new(Mutex::new(state));
        let item = Self { live: live.clone(), latest: latest.clone(), wake };
        std::thread::Builder::new()
            .name("tray".into())
            .stack_size(512 << 10)
            .spawn(move || {
                let _ = serve(&tx, &live, reader, &latest);
                live.store(false, Ordering::Release);
                tx(Ev::Tray(Command::Changed));
            })
            .ok()?;
        Some(item)
    }

    pub fn ready(&self) -> bool {
        self.live.load(Ordering::Acquire)
    }

    pub fn update(&self, s: State) {
        if let Ok(mut state) = self.latest.lock() {
            *state = s;
            let _ = (&self.wake).write(&[1]);
        }
    }
}

enum Panel<P> {
    Tracked(P),
    Watcher,
}

impl<P> Panel<P> {
    fn after_icon(peer: Result<P>, has_host: impl FnOnce() -> bool) -> Option<Self> {
        match peer {
            Ok(peer) => Some(Self::Tracked(peer)),
            Err(()) => has_host().then_some(Self::Watcher),
        }
    }
}

impl Panel<Peer<'_>> {
    fn gone(&self) -> bool {
        matches!(self, Self::Tracked(peer) if peer.gone())
    }
}

fn has_host(b: &Bus) -> Result<bool> {
    b.boolean(WATCHER, WATCH_PATH, c"IsStatusNotifierHostRegistered")
}

fn register(b: &Bus) -> Result<()> {
    if !has_host(b)? {
        return Err(());
    }
    // SAFETY: the watcher accepts our exported path as one string. A
    // synchronous call without a reply pointer consumes the method result.
    unsafe {
        check((b.call)(
            b.raw,
            WATCHER.as_ptr(),
            WATCH_PATH.as_ptr(),
            WATCHER.as_ptr(),
            c"RegisterStatusNotifierItem".as_ptr(),
            null_mut(),
            null_mut(),
            c"s".as_ptr(),
            ITEM.as_ptr(),
        ))?;
    }
    Ok(())
}

fn serve(tx: &Tx, live: &AtomicBool, mut reader: UnixStream, latest: &Mutex<State>) -> Result<()> {
    let b = Bus::open()?;
    b.watch(c"type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.kde.StatusNotifierWatcher'")?;
    b.watch(c"type='signal',sender='org.kde.StatusNotifierWatcher',interface='org.kde.StatusNotifierWatcher',member='StatusNotifierHostRegistered'")?;
    b.watch(c"type='signal',sender='org.kde.StatusNotifierWatcher',interface='org.kde.StatusNotifierWatcher',member='StatusNotifierHostUnregistered'")?;
    let ready = |on| {
        if live.swap(on, Ordering::AcqRel) != on {
            tx(Ev::Tray(Command::Changed));
        }
    };
    let mut registered = register(&b).is_ok();
    if !registered {
        tx(Ev::Tray(Command::Changed));
    }
    let mut panel = None;
    let mut revision = 1u32;
    let mut state = *latest.lock().map_err(|_| ())?;
    loop {
        let next = *latest.lock().map_err(|_| ())?;
        if !next.menu().eq(state.menu()) {
            revision = revision.wrapping_add(1);
            if registered {
                // SAFETY: the layout signal takes an unsigned revision and a signed parent id.
                unsafe {
                    check((b.emit)(
                        b.raw,
                        MENU.as_ptr(),
                        c"com.canonical.dbusmenu".as_ptr(),
                        c"LayoutUpdated".as_ptr(),
                        c"ui".as_ptr(),
                        revision,
                        0i32,
                    ))?;
                }
            }
        }
        if registered {
            for (changed, signal) in [
                (next.icon_changed(state), c"NewIcon"),
                (next != state && next.tooltip() != state.tooltip(), c"NewToolTip"),
            ] {
                if changed {
                    // SAFETY: these signals take no arguments.
                    unsafe {
                        check((b.emit)(
                            b.raw,
                            ITEM.as_ptr(),
                            c"org.kde.StatusNotifierItem".as_ptr(),
                            signal.as_ptr(),
                            null(),
                        ))?;
                    }
                }
            }
        }
        state = next;
        let mut retry = false;
        while let Some(m) = b.next()? {
            if panel.as_ref().is_some_and(Panel::gone) {
                panel = None;
                ready(false);
            }
            #[allow(clippy::collapsible_match)]
            match (m.kind(), m.member()) {
                (4, b"NameOwnerChanged" | b"StatusNotifierHostUnregistered") => {
                    panel = None;
                    ready(false);
                    registered = false;
                    retry = true;
                }
                (4, b"StatusNotifierHostRegistered") => retry |= !registered,
                (1, _) => {
                    // The panel may crash independently of the watcher.
                    // Track the connection that asks for the icon itself.
                    if answer(&m, state, revision, tx)? && registered && panel.is_none() {
                        // The bus proxy can hide the panel's name. Then the
                        // watcher's owner and host signals tell us when it goes.
                        panel = Panel::after_icon(m.follow(), || has_host(&b).unwrap_or(false));
                        ready(panel.is_some());
                    }
                }
                _ => {}
            }
        }
        if panel.as_ref().is_some_and(Panel::gone) {
            panel = None;
            ready(false);
        }
        if retry {
            registered = register(&b).is_ok();
            // A synchronous call can already have queued messages.
            continue;
        }
        if b.wait(reader.as_raw_fd())? && reader.read(&mut [0; 256]).map_err(|_| ())? == 0 {
            return Ok(());
        }
    }
}

enum Value<'a> {
    Text(&'a CStr),
    Object(&'a CStr),
    Boolean(bool),
    Version,
    Icon(State),
    Tip(State),
}

impl Message<'_> {
    fn open(&self, kind: u8, sig: &CStr) -> Result<()> {
        // SAFETY: one live writable reply and a NUL-terminated signature.
        unsafe { check((self.1.begin)(self.0, kind as c_char, sig.as_ptr())) }
    }
    fn close(&self) -> Result<()> {
        // SAFETY: closes the innermost open container.
        unsafe { check((self.1.end)(self.0)) }
    }
    fn text(&self, key: &CStr) -> Result<()> {
        // SAFETY: append copies the string before returning.
        unsafe { check((self.1.append)(self.0, c"s".as_ptr(), key.as_ptr())) }
    }

    fn prop(&self, name: &CStr, value: Value<'_>, dict: bool) -> Result<()> {
        if dict {
            self.open(b'e', c"sv")?;
            self.text(name)?;
        }
        let m = self.0;
        let b = self.1;
        // SAFETY: each variant is followed by its signature and exactly
        // the corresponding C arguments. Icon bytes are network-order ARGB.
        unsafe {
            match value {
                Value::Text(s) => check((b.append)(m, c"v".as_ptr(), c"s".as_ptr(), s.as_ptr()))?,
                Value::Object(s) => check((b.append)(m, c"v".as_ptr(), c"o".as_ptr(), s.as_ptr()))?,
                Value::Boolean(v) => check((b.append)(m, c"v".as_ptr(), c"b".as_ptr(), i32::from(v)))?,
                Value::Version => check((b.append)(m, c"v".as_ptr(), c"u".as_ptr(), 3u32))?,
                Value::Icon(s) => {
                    self.open(b'v', c"a(iiay)")?;
                    self.open(b'a', c"(iiay)")?;
                    // Panels make one that fits smaller or larger, which blurs it.
                    let sizes = [16, 18, 20, 22, 24, 32, 48, 64];
                    for size in sizes {
                        let px = super::pixels(s, size).ok_or(())?;
                        let bytes: Vec<_> = px.into_iter().flat_map(u32::to_be_bytes).collect();
                        self.open(b'r', c"iiay")?;
                        check((b.append)(m, c"ii".as_ptr(), size as i32, size as i32))?;
                        check((b.bytes)(m, b'y' as c_char, bytes.as_ptr().cast(), bytes.len()))?;
                        self.close()?;
                    }
                    self.close()?;
                    self.close()?;
                }
                Value::Tip(s) => {
                    let tip = std::ffi::CString::new(s.tooltip()).map_err(|_| ())?;
                    self.open(b'v', c"(sa(iiay)ss)")?;
                    self.open(b'r', c"sa(iiay)ss")?;
                    self.text(c"")?;
                    self.open(b'a', c"(iiay)")?;
                    self.close()?;
                    self.text(&tip)?;
                    self.text(c"")?;
                    self.close()?;
                    self.close()?;
                }
            }
        }
        if dict {
            self.close()?;
        }
        Ok(())
    }

    fn layout(&self, id: i32, state: State) -> Result<()> {
        self.open(b'r', c"ia{sv}av")?;
        // SAFETY: a single signed item id.
        unsafe {
            check((self.1.append)(self.0, c"i".as_ptr(), id))?;
        }
        self.open(b'a', c"{sv}")?;
        if id == 0 {
            self.prop(c"children-display", Value::Text(c"submenu"), true)?;
        } else if let Some((_, label)) = state.menu().find(|(i, _)| *i == id) {
            let label = std::ffi::CString::new(label).map_err(|_| ())?;
            self.prop(c"label", Value::Text(&label), true)?;
        }
        self.close()?;
        self.open(b'a', c"v")?;
        if id == 0 {
            for (child, _) in state.menu() {
                self.open(b'v', c"(ia{sv}av)")?;
                self.layout(child, state)?;
                self.close()?;
            }
        }
        self.close()?;
        self.close()
    }
}

fn answer(m: &Message<'_>, state: State, revision: u32, tx: &Tx) -> Result<bool> {
    let mut icon = false;
    let b = m.1;
    let mut reply = Message(null_mut(), b);
    let menu = m.path() == MENU.to_bytes();
    // SAFETY: inputs are read only when the signature matches. Strings
    // borrow the incoming message. The reply owns one reference until sent.
    unsafe {
        check((b.reply)(m.0, &mut reply.0))?;
        let r = reply.0;
        match (menu, m.member()) {
            (_, b"Get" | b"GetAll") => {
                let mut key: S = null();
                let mut interface: S = null();
                let all = m.member() == b"GetAll";
                if all {
                    reply.open(b'a', c"{sv}")?;
                } else if (b.read)(m.0, c"ss".as_ptr(), &mut interface as *mut S, &mut key as *mut S) <= 0 {
                    return Ok(false);
                }
                let add = |name: &CStr, val: Value<'_>| {
                    if all || CStr::from_ptr(key) == name {
                        reply.prop(name, val, all)?;
                    }
                    Ok::<_, ()>(())
                };
                if menu {
                    add(c"Version", Value::Version)?;
                    add(c"TextDirection", Value::Text(c"ltr"))?;
                    add(c"Status", Value::Text(c"normal"))?;
                } else {
                    add(c"Category", Value::Text(c"Communications"))?;
                    add(c"Id", Value::Text(c"nyxr"))?;
                    add(c"Title", Value::Text(c"nyxr"))?;
                    add(c"Status", Value::Text(c"Active"))?;
                    add(c"IconName", Value::Text(c""))?;
                    icon = m.path() == ITEM.to_bytes() && (all || CStr::from_ptr(key) == c"IconPixmap");
                    add(c"IconPixmap", Value::Icon(state))?;
                    add(c"ToolTip", Value::Tip(state))?;
                    add(c"Menu", Value::Object(MENU))?;
                    add(c"ItemIsMenu", Value::Boolean(false))?;
                }
                if all {
                    reply.close()?;
                }
            }
            (true, b"GetLayout") => {
                let mut parent = 0i32;
                if (b.read)(m.0, c"i".as_ptr(), &mut parent as *mut i32) <= 0 {
                    return Ok(false);
                }
                check((b.append)(r, c"u".as_ptr(), revision))?;
                reply.layout(parent, state)?;
            }
            (true, b"AboutToShow") => check((b.append)(r, c"b".as_ptr(), 0i32))?,
            (true, b"Event") => {
                let mut id = 0i32;
                let mut event: S = null();
                if (b.read)(m.0, c"is".as_ptr(), &mut id as *mut i32, &mut event as *mut S) > 0
                    && CStr::from_ptr(event) == c"clicked"
                {
                    State::click(id, tx);
                }
            }
            (false, b"Activate" | b"SecondaryActivate") => State::click(1, tx),
            _ => {}
        }
        check((b.send)(b.raw, r, null_mut()))?;
        Ok(icon)
    }
}

#[test]
fn a_hidden_panel_name_can_use_the_watchers_host_state() {
    assert!(matches!(Panel::<()>::after_icon(Err(()), || true), Some(Panel::Watcher)));
    assert!(Panel::<()>::after_icon(Err(()), || false).is_none());
    assert!(matches!(Panel::after_icon(Ok(7), || unreachable!()), Some(Panel::Tracked(7))));
}

#[test]
#[ignore = "needs dbus-run-session, python3-dbus and python3-gi"]
fn losing_the_panel_restores_the_window() {
    use std::sync::mpsc;
    use std::time::Duration;

    if std::env::var_os("NYXR_TEST_TRAY").is_none() {
        let status = std::process::Command::new("/usr/bin/python3")
            .arg("tests/tray.py")
            .arg(std::env::current_exe().unwrap())
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let (send, events) = mpsc::channel();
    let tx: Tx = Arc::new(move |e| drop(send.send(e)));
    let mut tray = super::Tray::default();
    tray.update(Some(State::default()), &tx);
    let next = || events.recv_timeout(Duration::from_secs(5));
    assert!(matches!(next(), Ok(Ev::Tray(Command::Changed))));
    assert!(tray.can_hide(true));
    assert!(matches!(next(), Ok(Ev::Tray(Command::Mute))));
    tray.update(
        Some(State {
            call: Some(super::CallAudio::default()),
            muted: true,
            deafened: true,
            unread: true,
            color: 0xffe85776,
        }),
        &tx,
    );
    for ready in [false, true, false] {
        assert!(matches!(next(), Ok(Ev::Tray(Command::Changed))));
        assert_eq!(tray.can_hide(true), ready);
    }
}
