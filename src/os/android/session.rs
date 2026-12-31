//! A NativeActivity lasts only as long as its window. Its looper forwards input and
//! surfaces to the one thread that owns the app, even between activities. Winit's
//! Android event loop drops wakeups while paused and can't be created twice.
use super::{start, Ev, KeyIn, Phone, Rect, Win, K};
use crate::app::Screen;
use crate::os;
use ndk::native_window::NativeWindow;
use std::num::NonZeroU32;
use std::sync::{mpsc, Arc, OnceLock};
use std::time::Instant;
use winit::event::TouchPhase;
use winit::platform::android::activity::{
    input::{InputEvent, KeyAction, KeyMapChar, Keycode, MotionAction},
    AndroidApp, InputStatus, MainEvent, PollEvent,
};
use winit::raw_window_handle::DisplayHandle;

enum Event {
    News(Ev),
    Surface(NativeWindow, f32),
    Away(mpsc::Sender<()>),
    Visible(bool),
    Focus(bool),
    Touch(TouchPhase, u64, i32, i32),
    Key(KeyIn),
    Back,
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

type Surface = softbuffer::Surface<DisplayHandle<'static>, NativeWindow>;

fn draw(a: &mut crate::app::App, surface: &mut Surface) {
    if a.dirty.empty() {
        return;
    }
    let (w, h) = a.whole();
    let (Some(width), Some(height)) = (NonZeroU32::new(w as u32), NonZeroU32::new(h as u32)) else { return };
    if surface.resize(width, height).is_err() {
        return;
    }
    let Ok(mut buf) = surface.buffer_mut() else { return };
    if buf.len() != w as usize * h as usize {
        return;
    }
    a.dirty = Rect::default();
    a.motion.kept = false;
    let clip = a.motion.damage(Rect::new(0, -a.band.h, w, h)).down(a.band.h);
    a.paint_whole(&mut buf, w, clip.intersect(&Rect::new(0, 0, w, h)));
    let _ = buf.present();
}

fn run(mut w: Win, rx: mpsc::Receiver<Event>) {
    let ctx = softbuffer::Context::new(DisplayHandle::android()).expect("display");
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
                Event::Surface(win, scale) => {
                    a.resize(win.width(), win.height(), scale);
                    surface = Surface::new(&ctx, win).ok();
                    a.all();
                }
                Event::Away(ack) => {
                    surface = None;
                    w.phone = Phone::default();
                    let _ = ack.send(());
                }
                Event::Visible(on) => {
                    visible = on;
                    settings = None;
                    a.video_hidden(!on);
                    if on {
                        a.all();
                    } else {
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
                a.settled();
                w.settle_phone();
                draw(&mut w.app, s);
            }
        }
    }
}
