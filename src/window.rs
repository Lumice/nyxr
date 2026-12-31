//! The window: turns system events into `App` calls and copies what changed to
//! the screen. It sleeps until something happens.

mod placement;
mod popout;

use crate::app::{App, Config, KeyIn, Sz, K};
use crate::attach::Drag;
use crate::canvas::Rect;
use crate::net::Ev;
use crate::os::tray::{Command, State, Tray};
use std::num::NonZeroU32;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;
use winit::application::ApplicationHandler;
use winit::event::{ElementState, Ime, MouseButton, MouseScrollDelta, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, OwnedDisplayHandle};
use winit::keyboard::{Key, ModifiersState, NamedKey, PhysicalKey};
#[cfg(target_os = "linux")]
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use winit::window::{CursorIcon, Window, WindowId};

type Surface = softbuffer::Surface<OwnedDisplayHandle, Rc<Window>>;

/// The shortcut key people expect here: Command on a Mac, Ctrl elsewhere.
fn primary(mods: ModifiersState) -> bool {
    if cfg!(target_os = "macos") {
        mods.super_key() || mods.control_key()
    } else {
        mods.control_key()
    }
}

/// What the keys that move through text and pages do on a Mac, as the app knows them.
#[cfg(any(target_os = "macos", test))]
fn mac_key(mut e: KeyIn, cmd: bool) -> KeyIn {
    match e.k {
        // Option types letters of its own, such as @ on a German keyboard.
        K::Char => {}
        K::Left if cmd => (e.k, e.ctrl) = (K::Home, false),
        K::Right if cmd => (e.k, e.ctrl) = (K::End, false),
        K::Left | K::Right | K::Back | K::Del => e.ctrl |= e.alt,
        _ => {}
    }
    // One line takes a word for Option and everything for Cmd.
    e.alt = e.alt && !cmd && e.k == K::Back;
    e
}

struct Win {
    app: App,
    placement: placement::Placement,
    notice: Option<crate::notify::Notice>,
    replies: Vec<(crate::notify::Notice, String)>,
    link: String,
    win: Option<(Rc<Window>, Surface)>,
    pop: Option<popout::VideoWindow>,
    #[cfg(target_os = "macos")]
    menu: Option<crate::os::mac_menu::Menu>,
    mods: ModifiersState,
    /// Damage of the previous frame, for buffers that are two frames old.
    last: Rect,
    title: String,
    badge: crate::os::Badge,
    tray: Tray,
    hidden: bool,
    wait_tray: Option<Instant>,
    /// Whether the frame of the window was asked to be dark.
    dark: Option<bool>,
    private_input: bool,
    following: bool,
    #[cfg(target_os = "linux")]
    scheme: Option<crate::os::Wake>,
    cursor: CursorIcon,
    down: bool,
    #[cfg(target_os = "android")]
    phone: Phone,
    /// The left button counts as the right one until it is let go: Ctrl+click on a Mac.
    other: bool,
    /// Ctrl+wheel travel that has not become a zoom step yet.
    turn: f32,
    /// Files dropped on an X11 or Windows window, which arrive one by one.
    dropped: Vec<std::path::PathBuf>,
    /// The same for Wayland, which winit leaves to us.
    #[cfg(target_os = "linux")]
    dnd: Option<crate::dnd::Dnd>,
}

/// What Android was told last.
#[cfg(target_os = "android")]
#[derive(Default)]
struct Phone {
    typing: bool,
    /// The keyboard is on the screen.
    shown: bool,
    text: bool,
    /// The keyboard's last change.
    count: i32,
    dark: Option<(bool, bool)>,
    display: crate::os::Display,
}

pub fn run(link: String, login: bool) {
    let mut builder = EventLoop::<Ev>::with_user_event();
    #[cfg(target_os = "android")]
    winit::platform::android::EventLoopBuilderExtAndroid::with_android_app(&mut builder, crate::os::app());
    let Ok(el) = builder.build() else {
        crate::os::complain("No display to open a window on.");
        std::process::exit(1);
    };
    let proxy = el.create_proxy();
    let tx: crate::net::Tx = Arc::new(move |e| drop(proxy.send_event(e)));
    let _instance = match crate::os::instance::start(tx.clone(), &link) {
        Ok(None) => return,
        Ok(first) => first,
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return crate::os::complain(&e.to_string()),
        Err(_) => None,
    };
    let cfg = Config::load();
    crate::os::startup::init(cfg.autostart);
    let wait_tray = (login && cfg.autostart && cfg.tray && cfg.start_hidden)
        .then(|| Instant::now() + std::time::Duration::from_secs(3));
    crate::os::hear_clicks(tx.clone());
    #[cfg(target_os = "android")]
    crate::os::listen(tx.clone());
    let mut app = App::startup(cfg, tx);
    app.ask_motion();
    app.touch.on = cfg!(target_os = "android");
    app.updates = crate::updates::Updates::start(app.cfg.auto_update);
    let mut w = Win {
        app,
        placement: placement::Placement::load(),
        notice: None,
        replies: vec![],
        link,
        win: None,
        pop: None,
        #[cfg(target_os = "macos")]
        menu: None,
        mods: ModifiersState::empty(),
        last: Rect::default(),
        title: String::new(),
        badge: crate::os::Badge::default(),
        tray: Tray::default(),
        hidden: false,
        wait_tray,
        dark: None,
        private_input: false,
        following: false,
        #[cfg(target_os = "linux")]
        scheme: None,
        cursor: CursorIcon::Default,
        down: false,
        #[cfg(target_os = "android")]
        phone: Phone::default(),
        other: false,
        turn: 0.0,
        dropped: Vec::new(),
        #[cfg(target_os = "linux")]
        dnd: None,
    };
    if let Err(e) = el.run_app(&mut w) {
        eprintln!("nyxr: {e}");
    }
}

#[cfg(target_os = "linux")]
fn listen_for_drops(el: &ActiveEventLoop, win: &Window, tx: crate::net::Tx) -> Option<crate::dnd::Dnd> {
    let display = el.display_handle().ok()?.as_raw();
    let surface = win.window_handle().ok()?.as_raw();
    let (RawDisplayHandle::Wayland(d), RawWindowHandle::Wayland(s)) = (display, surface) else { return None };
    // SAFETY: both belong to the open window, and `exiting` stops the listener first.
    unsafe { crate::dnd::Dnd::start(d.display, s.surface, tx) }
}

impl Win {
    /// Keeps the keyboard on the screen and the bars of the system up to date.
    #[cfg(target_os = "android")]
    fn settle_phone(&mut self) {
        let (a, p) = (&mut self.app, &mut self.phone);
        let (top, foot) = a.edge_colors();
        let dark = (crate::tint::pole(top) == 0xffff_ffff, crate::tint::pole(foot) == 0xffff_ffff);
        if p.dark.replace(dark) != Some(dark) {
            crate::os::bars(dark.0, dark.1);
        }
        if a.text_menu() {
            return;
        }
        let now = if a.touch.typing { a.in_field() } else { None };
        let text = now.is_some();
        let changed = a.touch.typing && (!p.typing || text != p.text);
        if changed || !a.touch.typing && p.typing {
            crate::os::keyboard(a.touch.typing, text, a.in_messages());
            (p.typing, p.text) = (a.touch.typing, text);
            a.touch.known = Default::default();
        }
        if let Some(now) = now.filter(|now| changed || *now != a.touch.known) {
            crate::os::field(&now.0, now.1, now.2, p.count);
            a.touch.known = now;
        }
    }

    #[cfg(target_os = "android")]
    fn told(&mut self, t: crate::os::Told) {
        use crate::os::Told;
        match t {
            Told::Frame => {
                self.phone.display.waiting = false;
                if let Some((win, _)) = &self.win {
                    if self.app.motion.at.is_some() {
                        self.app.motion_step(Instant::now());
                    }
                    if !self.app.dirty.empty() {
                        // Posting a buffer can take until the next refresh. Ask for
                        // that refresh now. A clean frame won't be drawn.
                        self.phone.display.schedule();
                        win.request_redraw();
                    }
                }
            }
            Told::Edges(left, right, font) => {
                let d = &mut self.phone.display;
                if (d.left, d.right, d.font) != (left, right, font) {
                    (d.left, d.right, d.font) = (left, right, font);
                    if let Some((win, _)) = &self.win {
                        let s = win.inner_size();
                        d.resize(&mut self.app, s.width as i32, s.height as i32, win.scale_factor() as f32);
                    }
                }
            }
            Told::Covers(top, foot, keys) => {
                self.app.covered(top, foot);
                // The person put it away.
                if std::mem::replace(&mut self.phone.shown, keys) && !keys {
                    (self.app.touch.typing, self.phone.typing) = (false, false);
                }
            }
            Told::Field(s, at, from, count) => {
                self.phone.count = count;
                if self.app.touch.typing && !self.app.text_menu() {
                    self.app.rewrite(s.to_string(), at, from);
                }
            }
            Told::Enter => {
                // Messages have a button to send them with, so there it begins a new line.
                let shift = self.app.in_messages();
                let e = KeyIn { k: K::Enter, text: String::new(), ctrl: false, shift, alt: false };
                self.app.key(e);
            }
        }
    }

    fn hide(&mut self) {
        self.hidden = true;
        self.app.close_verification();
        self.app.focus(false);
        self.app.video_hidden(true);
        self.down = false;
        self.mods = ModifiersState::empty();
        let Some((win, _)) = &self.win else { return };
        // Wayland cannot hide a mapped surface through winit. Drop it and
        // its clipboard listener, keeping the account and call alive.
        #[cfg(target_os = "linux")]
        if self.app.motion.paced {
            if let Some(d) = self.dnd.take() {
                if let Some(data) = d.stop() {
                    crate::net::spawn("clipboard", move || {
                        if let Some(mut child) = crate::os::hand_over(&data) {
                            let _ = child.wait();
                        }
                    });
                }
            }
            let _ = self.placement.save(win);
            self.placement = placement::Placement::load();
            self.win = None;
            self.title.clear();
            self.dark = None;
            self.last = Rect::default();
            return;
        }
        win.set_visible(false);
    }

    fn show(&mut self, el: &ActiveEventLoop) {
        if self.wait_tray.take().is_some() || self.hidden {
            self.hidden = false;
            self.app.video_hidden(false);
            if let Some((win, _)) = &self.win {
                win.set_visible(true);
            } else {
                self.resumed(el);
            }
        }
        if let Some((win, _)) = &self.win {
            crate::os::raise(win);
        }
    }

    #[cfg(target_os = "android")]
    fn draw(&mut self) {
        self.phone.display.draw(&mut self.app);
    }

    #[cfg(not(target_os = "android"))]
    fn draw(&mut self) {
        let Some((win, surf)) = &mut self.win else { return };
        let ((w, h), top) = (self.app.whole(), self.app.band.h);
        let (Some(nw), Some(nh)) = (NonZeroU32::new(w as u32), NonZeroU32::new(h as u32)) else { return };
        if surf.resize(nw, nh).is_err() {
            return;
        }
        let Ok(mut buf) = surf.buffer_mut() else { return };
        self.app.motion.kept = matches!(buf.age(), 1 | 2);
        let full = Rect::new(0, 0, w, h);
        let dirty = std::mem::take(&mut self.app.dirty).down(top).intersect(&full);
        let clip = match buf.age() {
            1 => dirty,
            2 => dirty.union(&self.last),
            _ => full,
        };
        let clip = self.app.motion.damage(clip.down(-top)).down(top).intersect(&full);
        if clip.empty() {
            return;
        }
        self.app.paint_whole(&mut buf, w, clip);
        #[cfg(any(windows, target_os = "macos"))]
        self.app.ime.position(win, top);
        self.last = dirty.union(&if buf.age() == 0 { full } else { Rect::default() });
        win.pre_present_notify();
        let r = softbuffer::Rect {
            x: clip.x as u32,
            y: clip.y as u32,
            width: NonZeroU32::new(clip.w as u32).unwrap(),
            height: NonZeroU32::new(clip.h as u32).unwrap(),
        };
        let _ = buf.present_with_damage(&[r]);
    }

    /// Called after every batch of events: repaint if needed, then sleep.
    fn settle(&mut self, el: &ActiveEventLoop) {
        if matches!(self.app.screen, crate::app::Screen::Server { .. }) {
            self.link.clear();
            self.notice = None;
            self.replies.clear();
            self.dropped.clear();
        }
        if !self.dropped.is_empty() {
            self.app.file_drag(Drag::Files(std::mem::take(&mut self.dropped)));
        }
        if self.app.quit {
            return el.exit();
        }
        self.app.change_over();
        self.app.beside_sync();
        self.app.settled();
        self.settle_pop(el);
        #[cfg(target_os = "android")]
        self.settle_phone();
        let (t, count) = self.app.title();
        let voice = &self.app.voice;
        let state = self.app.cfg.tray.then(|| State {
            call: voice.call.as_ref().map(|_| (voice.muted, voice.deaf)),
            unread: count > 0,
            color: self.app.theme.colors.danger,
        });
        self.tray.update(state, &self.app.net.desktop);
        if let Some(deadline) = self.wait_tray {
            if self.tray.ready() {
                self.wait_tray = None;
                self.hide();
            } else if Instant::now() >= deadline {
                return self.show(el);
            }
        }
        if self.hidden && !self.tray.ready() {
            self.show(el);
        }
        if let Some((win, _)) = &self.win {
            let m = &self.app.motion;
            if !self.hidden && (!self.app.dirty.empty() || m.paced && m.at.is_some()) {
                #[cfg(target_os = "android")]
                self.phone.display.schedule();
                #[cfg(not(target_os = "android"))]
                win.request_redraw();
            }
            let private = matches!(self.app.popup, Some(crate::app::Popup::Verify(_)));
            if private != self.private_input {
                use winit::window::ImePurpose;
                win.set_ime_purpose(if private { ImePurpose::Password } else { ImePurpose::Normal });
                self.private_input = private;
            }
            let follow = self.app.cfg.follow_system || self.app.first_look.is_some();
            if follow != self.following {
                self.following = follow;
                #[cfg(target_os = "linux")]
                {
                    self.scheme = if follow { crate::os::watch_scheme(self.app.net.desktop.clone()) } else { None };
                }
                if follow {
                    self.dark = None;
                    win.set_theme(None);
                    if let Some(mode) = el.system_theme() {
                        self.app.system_scheme(Some(mode == winit::window::Theme::Dark));
                        win.request_redraw();
                    }
                }
            }
            let dark = self.app.theme.dark();
            if !follow && self.dark != Some(dark) {
                win.set_theme(Some(if dark { winit::window::Theme::Dark } else { winit::window::Theme::Light }));
                self.dark = Some(dark);
            }
            self.badge.update(win, count, &self.app.theme.colors);
            if t != self.title {
                win.set_title(&t);
                self.title = t;
            }
        }
        let wake = self.app.next_wake().into_iter().chain(self.wait_tray).min();
        el.set_control_flow(wake.map_or(ControlFlow::Wait, ControlFlow::WaitUntil));
    }
}

impl ApplicationHandler<Ev> for Win {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.hidden || self.win.is_some() {
            return;
        }
        if self.wait_tray.is_some() {
            return self.settle(el);
        }
        let attrs = self.placement.attributes(el);
        #[cfg(windows)]
        let attrs = crate::os::dress(attrs, self.app.theme.dark());
        #[cfg(not(windows))]
        let attrs = crate::os::dress(attrs);
        let win = Rc::new(el.create_window(attrs).expect("could not open a window"));
        win.set_ime_allowed(cfg!(not(target_os = "android")));
        #[cfg(target_os = "macos")]
        {
            self.menu = crate::os::mac_menu::install(self.app.net.desktop.clone());
        }
        let ctx = softbuffer::Context::new(el.owned_display_handle()).expect("display");
        let surf = Surface::new(&ctx, win.clone()).expect("window surface");
        let s = win.inner_size();
        #[cfg(target_os = "android")]
        {
            self.app.motion.paced = true;
            crate::os::refresh_insets();
            self.phone.display.resize(&mut self.app, s.width as i32, s.height as i32, win.scale_factor() as f32);
        }
        #[cfg(not(target_os = "android"))]
        self.app.resize(s.width as i32, s.height as i32, win.scale_factor() as f32);
        #[cfg(target_os = "linux")]
        {
            self.dnd = listen_for_drops(el, &win, self.app.net.desktop.clone());
        }
        // Only Wayland says when it wants the next picture. Elsewhere a clock runs as fast as the screen.
        #[cfg(target_os = "linux")]
        {
            self.app.motion.paced = matches!(win.window_handle().map(|h| h.as_raw()), Ok(RawWindowHandle::Wayland(_)));
        }
        self.app.motion.refresh(win.current_monitor().and_then(|m| m.refresh_rate_millihertz()));
        self.app.video_hidden(false);
        self.win = Some((win, surf));
        self.settle(el);
    }

    /// Android takes the window away while something else is in front.
    fn suspended(&mut self, _: &ActiveEventLoop) {
        self.app.focus(false);
        self.app.video_hidden(true);
        self.app.save_drafts();
        #[cfg(target_os = "android")]
        {
            self.phone.display = Default::default();
            self.phone.dark = None;
        }
        self.win = None;
        self.title.clear();
        self.dark = None;
        self.last = Rect::default();
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        #[cfg(windows)]
        crate::updates::exiting();
        self.pop = None;
        self.app.save_drafts();
        self.app.upload_finish();
        if let Some((win, _)) = &self.win {
            let _ = self.placement.save(win);
        }
        // It reads from the connection, which closes with the event loop.
        #[cfg(target_os = "linux")]
        if let Some(d) = self.dnd.take() {
            if let Some(text) = d.stop() {
                crate::os::hand_over(&text);
            }
        }
    }

    fn new_events(&mut self, _: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. })
            || self.app.next_wake().is_some_and(|t| t <= Instant::now())
        {
            self.app.tick();
        }
    }

    fn user_event(&mut self, el: &ActiveEventLoop, e: Ev) {
        let e = match e {
            Ev::From(scope, event) if scope.strong_count() != 0 => *event,
            Ev::From(..) => return,
            #[cfg(target_os = "android")]
            Ev::Android(t) => return self.told(t),
            e => e,
        };
        match &e {
            // The app says whose it was, if that account is signed in here.
            Ev::Notice(n) | Ev::ReplyNotice(n, _)
                if n.server != self.app.notice_server() && self.app.cfg.accounts.whose(n).is_none() =>
            {
                return
            }
            Ev::Launch(_) | Ev::Tray(Command::Open) | Ev::Notice(crate::notify::Notice { read: false, .. }) => {
                self.show(el)
            }
            Ev::Tray(Command::Changed) if self.app.cfg.tray && !self.tray.ready() => {
                if self.wait_tray.is_some() {
                    self.show(el);
                }
                self.app.say("No tray is available. Closing the window will quit nyxr.");
            }
            _ => {}
        }
        // A notification or a launch from another program can precede READY.
        if self.app.screen != crate::app::Screen::Main {
            match e {
                Ev::ReplyNotice(n, text) => {
                    self.replies.push((n, text));
                    return;
                }
                Ev::Notice(n) => {
                    self.notice = Some(n);
                    return;
                }
                Ev::Launch(link) => {
                    if !link.is_empty() {
                        self.link = link;
                    }
                    return;
                }
                _ => {}
            }
        }
        let ready = matches!(e, Ev::Ready(_));
        self.app.on_ev(e);
        if ready {
            if !self.link.is_empty() {
                self.app.on_ev(Ev::Launch(std::mem::take(&mut self.link)));
            }
            for (n, text) in self.replies.drain(..) {
                self.app.on_ev(Ev::ReplyNotice(n, text));
            }
            if let Some(n) = self.notice.take() {
                self.app.clicked_notice(n);
            }
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        self.settle(el);
    }

    fn window_event(&mut self, el: &ActiveEventLoop, id: WindowId, e: WindowEvent) {
        if let Some(video) = self.pop.as_mut().filter(|v| v.id() == id) {
            video.event(&mut self.app, e);
            return;
        }
        if self.hidden || self.win.as_ref().is_none_or(|(w, _)| w.id() != id) {
            return;
        }
        let a = &mut self.app;
        if !a.motion.paced
            && matches!(e, WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Focused(true))
        {
            if let Some((win, _)) = &self.win {
                a.motion.refresh(win.current_monitor().and_then(|m| m.refresh_rate_millihertz()));
            }
        }
        match e {
            WindowEvent::CloseRequested if self.tray.can_hide(a.cfg.tray && a.cfg.close_to_tray) => self.hide(),
            WindowEvent::CloseRequested => el.exit(),
            WindowEvent::RedrawRequested => {
                if !a.touch.on && a.motion.paced && a.motion.at.is_some() {
                    a.motion_step(Instant::now());
                    // Without a new picture the screen would not ask for the next one.
                    if a.dirty.empty() {
                        a.dirty = Rect::new(0, 0, 1, 1);
                    }
                }
                if a.dirty.empty() {
                    a.all();
                }
                self.draw();
            }
            WindowEvent::Occluded(hidden) => a.video_hidden(hidden),
            // Windows says this of a window that is put away.
            WindowEvent::Resized(s) if s.width == 0 || s.height == 0 => a.video_hidden(true),
            WindowEvent::Resized(s) => {
                a.video_hidden(false);
                #[cfg(target_os = "android")]
                self.phone.display.resize(
                    a,
                    s.width as i32,
                    s.height as i32,
                    self.win.as_ref().unwrap().0.scale_factor() as f32,
                );
                #[cfg(not(target_os = "android"))]
                a.resize(s.width as i32, s.height as i32, a.base);
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                let (w, h) = a.whole();
                #[cfg(target_os = "android")]
                self.phone.display.resize(
                    a,
                    w + self.phone.display.left + self.phone.display.right,
                    h,
                    scale_factor as f32,
                );
                #[cfg(not(target_os = "android"))]
                a.resize(w, h, scale_factor as f32);
            }
            WindowEvent::HoveredFile(_) => a.file_drag(Drag::Over),
            WindowEvent::HoveredFileCancelled => a.file_drag(Drag::Left),
            WindowEvent::DroppedFile(path) => self.dropped.push(path),
            WindowEvent::Focused(on) => {
                #[cfg(any(windows, target_os = "macos"))]
                if !on {
                    a.compose_input(Ime::Disabled);
                }
                a.focus(on);
            }
            WindowEvent::ThemeChanged(mode) if a.cfg.follow_system || a.first_look.is_some() => {
                a.system_scheme(Some(mode == winit::window::Theme::Dark));
            }
            WindowEvent::ModifiersChanged(m) => {
                self.mods = m.state();
                a.shift_to(self.mods.shift_key());
            }
            WindowEvent::CursorMoved { position: p, .. } => {
                let (x, y) = (p.x as i32, p.y as i32);
                let tab = a.band_point(x, y);
                let hand = if let Some(tab) = tab {
                    a.pointer(-1, -1);
                    tab
                } else {
                    let y = y - a.band.h;
                    let hand = a.pointer(x, y);
                    if self.down {
                        a.drag(x, y);
                    }
                    a.pull();
                    hand
                };
                let icon = match (a.over_text(), hand) {
                    _ if a.motion.steer.is_some() => CursorIcon::AllScroll,
                    _ if a.grip_icon().is_some() => a.grip_icon().unwrap_or_default(),
                    (true, _) => CursorIcon::Text,
                    (_, true) => CursorIcon::Pointer,
                    _ => CursorIcon::Default,
                };
                if icon != self.cursor {
                    self.cursor = icon;
                    if let Some((w, _)) = &self.win {
                        w.set_cursor(icon);
                    }
                }
            }
            WindowEvent::Touch(t) => {
                let (x, y) = (t.location.x as i32, t.location.y as i32);
                #[cfg(target_os = "android")]
                let x = x - self.phone.display.left;
                let tab = t.phase == winit::event::TouchPhase::Started && a.band_point(x, y).is_some();
                if tab {
                    a.band_click(true, true);
                    a.band_click(true, false);
                    a.band_point(-1, -1);
                } else {
                    a.finger(t.phase, t.id, (x, y - a.band.h));
                }
            }
            #[cfg(target_os = "android")]
            WindowEvent::KeyboardInput { event, .. } if event.logical_key == Key::Named(NamedKey::BrowserBack) => {
                if event.state == ElementState::Pressed && !event.repeat && !a.step_back() {
                    crate::os::leave();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                a.band_point(-1, -1);
                a.pointer(-1, -1);
            }
            WindowEvent::MouseInput { state, button, .. } => {
                let press = state == ElementState::Pressed;
                if button == MouseButton::Left && press {
                    self.other = cfg!(target_os = "macos") && self.mods.control_key();
                }
                let button = if button == MouseButton::Left && self.other { MouseButton::Right } else { button };
                if a.band_click(button == MouseButton::Left, press) {
                    return;
                }
                match button {
                    MouseButton::Middle if press => return a.steer(),
                    MouseButton::Middle => return a.unsteer(),
                    // The click that ends it does nothing else.
                    _ if press && a.steer_end() => return,
                    _ => {}
                }
                if button == MouseButton::Left {
                    self.down = press && a.on_text();
                }
                match button {
                    MouseButton::Back if press => a.travel(-1),
                    MouseButton::Forward if press => a.travel(1),
                    _ => {}
                }
                match (button, press) {
                    (MouseButton::Left, true) if primary(self.mods) && a.tab_mouse(false) => {}
                    (MouseButton::Left, true) => a.down(),
                    (MouseButton::Left, false) => a.up(),
                    (MouseButton::Right, true) => a.click(true),
                    _ => {}
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                a.steer_end();
                let notches = matches!(delta, MouseScrollDelta::LineDelta(..));
                let dy = match delta {
                    MouseScrollDelta::LineDelta(_, y) => y * 60.0 * a.scale,
                    MouseScrollDelta::PixelDelta(p) => p.y as f32,
                };
                if primary(self.mods) && !a.zooming() {
                    self.turn += dy;
                    let step = 60.0 * a.scale;
                    if self.turn.abs() >= step {
                        a.set_size(Sz::Zoom, self.turn.signum() as i32);
                        self.turn = 0.0;
                    }
                } else if notches {
                    a.notch(dy);
                } else {
                    a.stop_wheel();
                    a.wheel(dy);
                }
                let dx = match delta {
                    MouseScrollDelta::LineDelta(x, _) => x * 60.0 * a.scale,
                    MouseScrollDelta::PixelDelta(p) => p.x as f32,
                };
                if dx != 0.0 {
                    a.sideways(dx);
                }
            }
            #[cfg(any(windows, target_os = "macos"))]
            WindowEvent::Ime(event) => a.compose_input(event),
            #[cfg(not(any(windows, target_os = "macos")))]
            WindowEvent::Ime(Ime::Commit(s)) => a.typed(&zeroize::Zeroizing::new(s)),
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. }
                if matches!(event.physical_key, PhysicalKey::Code(k)
                    if !event.repeat && a.hold_key(&format!("{k:?}"), event.state == ElementState::Pressed)) => {}
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. } if event.state == ElementState::Pressed => {
                let (ctrl, shift, alt) = (primary(self.mods), self.mods.shift_key(), self.mods.alt_key());
                let k = match &event.logical_key {
                    Key::Named(n) => match n {
                        NamedKey::Enter => K::Enter,
                        NamedKey::Escape => K::Esc,
                        NamedKey::Backspace => K::Back,
                        NamedKey::Delete => K::Del,
                        NamedKey::ArrowLeft => K::Left,
                        NamedKey::ArrowRight => K::Right,
                        NamedKey::ArrowUp => K::Up,
                        NamedKey::ArrowDown => K::Down,
                        NamedKey::Home => K::Home,
                        NamedKey::End => K::End,
                        NamedKey::PageUp => K::PgUp,
                        NamedKey::PageDown => K::PgDn,
                        NamedKey::Tab => K::Tab,
                        NamedKey::Space => K::Char,
                        _ => return,
                    },
                    _ => K::Char,
                };
                if event.repeat && matches!(k, K::Enter | K::Esc) {
                    return;
                }
                let text = match (&event.logical_key, ctrl) {
                    (Key::Character(c), true) => c.to_string(),
                    _ => event.text.as_ref().map(|t| t.to_string()).unwrap_or_default(),
                };
                if k != K::Char || !text.is_empty() && !text.chars().all(char::is_control) {
                    let e = KeyIn { k, text, ctrl, shift, alt };
                    if matches!(a.popup, Some(crate::app::Popup::Verify(_))) {
                        return a.verify_key(e);
                    }
                    #[cfg(target_os = "macos")]
                    {
                        use cosmic_text::Edit;
                        let cmd = self.mods.super_key();
                        if cmd && k == K::Char && !shift && !alt && e.text == "m" {
                            if let Some((w, _)) = &self.win {
                                w.set_minimized(true);
                            }
                            return;
                        }
                        // Shortcuts are the keys as pressed, before they are put in the app's words.
                        if a.hot_key(&e) {
                            return;
                        }
                        if cmd && k == K::Back && a.ed.copy_selection().is_none() {
                            // Everything before the cursor in this line.
                            a.plain_key(KeyIn {
                                k: K::Home,
                                text: String::new(),
                                ctrl: false,
                                shift: true,
                                alt: false,
                            });
                        }
                        a.plain_key(mac_key(e, cmd));
                    }
                    #[cfg(not(target_os = "macos"))]
                    a.key(e);
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mac_keys_do_what_they_do_in_other_mac_programs() {
        let press = |k, text: &str, cmd: bool, alt: bool| {
            let e = mac_key(KeyIn { k, text: text.into(), ctrl: cmd, shift: false, alt }, cmd);
            (e.k, e.text, e.ctrl, e.alt)
        };
        let none = String::new;
        assert!(press(K::Left, "", true, false) == (K::Home, none(), false, false));
        assert!(press(K::Right, "", true, false) == (K::End, none(), false, false));
        assert!(press(K::Left, "", false, true) == (K::Left, none(), true, false));
        assert!(press(K::Back, "", false, true) == (K::Back, none(), true, true));
        let rub = |alt: bool| {
            let mut q = "two words ".to_string();
            let e = KeyIn { k: K::Back, text: none(), ctrl: !alt, shift: false, alt };
            crate::app::edit_line(&mut q, &mac_key(e, !alt));
            q
        };
        assert_eq!((rub(true).as_str(), rub(false).as_str()), ("two ", ""));
        assert!(press(K::Char, "@", false, true) == (K::Char, "@".into(), false, false));
        assert!(press(K::Char, "[", false, true) == (K::Char, "[".into(), false, false));
        assert!(press(K::Char, "k", true, false) == (K::Char, "k".into(), true, false));
    }
}
