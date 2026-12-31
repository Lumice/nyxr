//! A NativeActivity lasts only as long as its window. Its looper forwards input and
//! surfaces to the one thread that owns the app, even between activities. Winit's
//! Android event loop drops wakeups while paused and can't be created twice.
use super::{start, Ev, KeyIn, Phone, Win, K};
use crate::app::Screen;
use crate::os;
use jni::{objects::JClass, EnvUnowned};
use ndk::native_window::NativeWindow;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::Instant;
use winit::event::TouchPhase;
use winit::platform::android::activity::{
    input::{InputEvent, KeyAction, KeyMapChar, Keycode, MotionAction},
    AndroidApp, InputStatus, MainEvent, PollEvent,
};

enum Event {
    News(Ev),
    Surface(NativeWindow, f32),
    Away(mpsc::Sender<()>),
    Visible(bool),
    Focus(bool),
    Touch(TouchPhase, u64, i32, i32),
    Key(KeyIn),
    Back,
    Frame,
    Edges(i32, i32, f32),
}

static EVENTS: OnceLock<mpsc::Sender<Event>> = OnceLock::new();

pub fn activity(app: AndroidApp) {
    let tx = EVENTS.get_or_init(|| {
        let (send, receive) = mpsc::channel();
        let other = send.clone();
        std::thread::Builder::new()
            .name("nyxr".into())
            .spawn(move || {
                let tx = Arc::new(move |e| drop(other.send(Event::News(e))));
                run(start(tx, String::new(), false), receive);
            })
            .expect("start session");
        send
    });
    let send = |e| drop(tx.send(e));
    let mut done = false;
    while !done {
        app.poll_events(None, |event| {
            let PollEvent::Main(event) = event else { return };
            match event {
                MainEvent::InitWindow { .. }
                | MainEvent::WindowResized { .. }
                | MainEvent::ConfigChanged { .. }
                | MainEvent::RedrawNeeded { .. } => {
                    if let Some(win) = app.native_window() {
                        send(Event::Surface(win, app.config().density().unwrap_or(160) as f32 / 160.0));
                    }
                }
                MainEvent::TerminateWindow { .. } | MainEvent::Destroy => {
                    done = matches!(event, MainEvent::Destroy);
                    // Android must not reclaim a buffer still being drawn into.
                    let (ack, wait) = mpsc::channel();
                    send(Event::Away(ack));
                    let _ = wait.recv();
                }
                MainEvent::Resume { .. } => send(Event::Visible(true)),
                MainEvent::Pause => send(Event::Visible(false)),
                MainEvent::GainedFocus => send(Event::Focus(true)),
                MainEvent::LostFocus => send(Event::Focus(false)),
                MainEvent::InputAvailable => {
                    if let Ok(mut input) = app.input_events_iter() {
                        while input.next(|e| handle(&app, e, &send)) {}
                    }
                }
                _ => {}
            }
        });
    }
}

fn handle(app: &AndroidApp, event: &InputEvent, send: &impl Fn(Event)) -> InputStatus {
    match event {
        InputEvent::MotionEvent(m) => {
            let phase = match m.action() {
                MotionAction::Down | MotionAction::PointerDown => TouchPhase::Started,
                MotionAction::Up | MotionAction::PointerUp => TouchPhase::Ended,
                MotionAction::Move => TouchPhase::Moved,
                MotionAction::Cancel => TouchPhase::Cancelled,
                _ => return InputStatus::Unhandled,
            };
            for p in m.pointers() {
                if matches!(phase, TouchPhase::Moved | TouchPhase::Cancelled) || p.pointer_index() == m.pointer_index()
                {
                    send(Event::Touch(phase, p.pointer_id() as u64, p.x() as i32, p.y() as i32));
                }
            }
        }
        InputEvent::KeyEvent(e) => {
            if matches!(e.key_code(), Keycode::VolumeUp | Keycode::VolumeDown | Keycode::VolumeMute) {
                return InputStatus::Unhandled;
            }
            if e.action() != KeyAction::Down {
                return InputStatus::Handled;
            }
            let meta = e.meta_state();
            let mut text = String::new();
            let k = match e.key_code() {
                Keycode::Back => {
                    if e.repeat_count() == 0 {
                        send(Event::Back);
                    }
                    return InputStatus::Handled;
                }
                Keycode::Enter | Keycode::NumpadEnter => K::Enter,
                Keycode::Escape => K::Esc,
                Keycode::Del => K::Back,
                Keycode::ForwardDel => K::Del,
                Keycode::DpadLeft => K::Left,
                Keycode::DpadRight => K::Right,
                Keycode::DpadUp => K::Up,
                Keycode::DpadDown => K::Down,
                Keycode::MoveHome => K::Home,
                Keycode::MoveEnd => K::End,
                Keycode::PageUp => K::PgUp,
                Keycode::PageDown => K::PgDn,
                Keycode::Tab => K::Tab,
                code => {
                    let Ok(map) = app.device_key_character_map(e.device_id()) else { return InputStatus::Unhandled };
                    let Ok(KeyMapChar::Unicode(c)) = map.get(code, meta) else { return InputStatus::Unhandled };
                    text.push(c);
                    K::Char
                }
            };
            if e.repeat_count() == 0 || !matches!(k, K::Enter | K::Esc) {
                send(Event::Key(KeyIn { k, text, ctrl: meta.ctrl_on(), shift: meta.shift_on(), alt: meta.alt_on() }));
            }
        }
        _ => return InputStatus::Unhandled,
    }
    InputStatus::Handled
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Look_frame(_: EnvUnowned<'_>, _: JClass<'_>) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(Event::Frame);
    }
}

#[no_mangle]
extern "system" fn Java_io_github_lumice_nyxr_Look_edges(
    _: EnvUnowned<'_>,
    _: JClass<'_>,
    left: i32,
    right: i32,
    font: f32,
) {
    if let Some(tx) = EVENTS.get() {
        let _ = tx.send(Event::Edges(left, right, font));
    }
}

fn run(mut w: Win, rx: mpsc::Receiver<Event>) {
    let mut display = os::Display::default();
    let mut scale = 1.;
    let mut frame = false;
    w.app.motion.paced = true;
    let mut surface = None;
    let mut visible = false;
    let mut settings = None;
    let mut reading = false;
    loop {
        let drawing = visible && surface.is_some();
        let wake = if drawing { w.app.next_wake() } else { w.app.voice_wake() };
        let event = match wake {
            Some(at) => rx.recv_timeout(at.saturating_duration_since(Instant::now())).ok(),
            None => rx.recv().ok(),
        };
        if wake.is_some_and(|t| t <= Instant::now()) {
            if drawing {
                w.app.tick();
            } else {
                w.app.voice_tick(Instant::now());
            }
        }
        for e in event.into_iter().chain(rx.try_iter()).take(128) {
            let a = &mut w.app;
            match e {
                Event::Surface(win, density) => {
                    scale = density;
                    display.resize(a, win.width(), win.height(), scale);
                    surface = Some(win);
                    frame = true;
                }
                Event::Edges(left, right, font) => {
                    if (display.left, display.right, display.font) != (left, right, font) {
                        (display.left, display.right, display.font) = (left, right, font);
                        if let Some(win) = &surface {
                            display.resize(a, win.width(), win.height(), scale);
                        }
                    }
                }
                Event::Frame => {
                    display.waiting = false;
                    frame = true;
                }
                Event::Away(ack) => {
                    surface = None;
                    display = Default::default();
                    frame = false;
                    w.phone = Phone::default();
                    let _ = ack.send(());
                }
                Event::Visible(on) => {
                    visible = on;
                    settings = None;
                    a.video_hidden(!on);
                    if on {
                        os::refresh_insets();
                        frame = true;
                        display.waiting = false;
                        a.all();
                    } else {
                        a.stop_camera();
                        if a.recorder.is_some() {
                            a.record_click(crate::audio::Record::Stop);
                        }
                        a.focus(false);
                        a.save_drafts();
                    }
                }
                Event::Focus(on) => {
                    a.focus(on);
                    a.all();
                }
                Event::Key(key) => a.key(key),
                Event::Back => {
                    if !a.step_back() {
                        os::leave();
                    }
                }
                Event::Touch(phase, id, x, y) => {
                    let x = x - display.left;
                    if phase == TouchPhase::Started && a.band_point(x, y).is_some() {
                        a.band_click(true, true);
                        a.band_click(true, false);
                        a.band_point(-1, -1);
                    } else {
                        a.finger(phase, id, (x, y - a.band.h));
                    }
                }
                Event::News(Ev::Android(t)) => w.told(t),
                Event::News(Ev::From(scope, event)) => {
                    if scope.strong_count() > 0 {
                        w.deliver(*event);
                    }
                }
                Event::News(e) => w.deliver(e),
            }
        }
        w.app.change_over();
        w.app.beside_sync();
        let a = &mut w.app;
        let signed = a.screen == Screen::Main || a.cfg.accounts.list.iter().any(|l| !l.ended);
        w.calls.update(a);
        let current = (signed, a.cfg.notify, os::stay() || a.voice.call.is_some());
        if settings != Some(current) {
            settings = Some(current);
            os::background(visible, signed && current.2);
            if visible || !signed {
                os::signed_in(signed, a.cfg.notify);
            }
        }
        if a.reading_chat() != reading {
            reading = !reading;
            if reading {
                a.want_ack();
            }
        }
        os::dismiss_read(a);
        if visible {
            if let Some(s) = &mut surface {
                if frame && a.motion.at.is_some() {
                    a.motion_step(Instant::now());
                }
                a.settled();
                w.settle_phone();
                let a = &mut w.app;
                if !a.dirty.empty() || a.motion.at.is_some() {
                    // Posting the buffer can take until the following refresh.
                    // Ask before drawing, so the two waits don't add up.
                    display.schedule();
                }
                if std::mem::take(&mut frame) && !a.dirty.empty() {
                    display.draw(a, s);
                }
            }
        }
    }
}
