//! Drives the client without a window, for tests and screenshots.
//! One command per line: size W H, wait MS, hold and pull (at X Y, or in the middle of TEXT), release, move X Y, click X Y, right X Y,
//! press ACTION, press-right ACTION and hover ACTION (the start of an `Act`, such as `Open(12)` or `Admin(*Bans`;
//! `$chan` stands for the open channel and
//! `$mine` for your newest message there),
//! drag-text TEXT (selects the message text containing it), wheel N, letters N (types that many at once), travel -1|1, type TEXT, key NAME, theme NAME, focus 0|1, attach TEXT,
//! drag 0|1 (files held over the window), drop PATH|PATH (letting go of them), restart,
//! check NAME (partial repaints match a full one), shot FILE, text, count NAME (how many more characters fit), log, lit, typing, where, toast, strangers, session, speed, mem, cpu,
//! first W H (time to first paint), speed scroll|hover|type (time per input and paint),
//! playback MS (animation advances, CPU time and longest time handling an event),
//! until-playing N (waits for that many moving pictures), playing NAME (says how many there are),
//! paste TEXT, theme-file NAME (what is in it, and which theme is used), theme-write NAME TEXT,
//! slide ACTION PERCENT (holds a row, drags to that part of its width and stays there until `release`),
//! over NAME (whose buttons are shown), faces NAME (the shape of pictures, favourite emoji and stickers),
//! motion 1 (things glide, which they don't otherwise), notch N (a wheel that glides), middle 1|0 (the middle button), shift 1|0,
//! cues NAME (the sounds that would have been heard since the last time), talk-key NAME 0|1 (a key goes up or down),
//! voice-settings NAME (as they are saved, and how loud the microphone is that is being tried),
//! tiles NAME (fill the grid with test pictures), hidden 0|1 (show or hide the window), feeds NAME (requested layers),
//! pop-size W H, pop-move X Y, pop-hidden 0|1, pop-full 0|1, pop-close, pop-shot FILE, check pop NAME (second window),
//! screen W H (a picture of the screen being watched), screen waiting|foreign|broken (none), watching NAME (what is on show), lists NAME (how wide the lists are),
//! mods NAME (what the mod view shows), keys NAME (who its keys are for, and what is being written), joins (looks up who joined without waiting),
//! field NAME (what the one-line field says and what is selected in it),
//! account NAME (whose folder is in use, and all accounts), others NAME (the accounts beside it, and what they notified about),
//! phone 1 (fingers, and one part at a time where it is narrow), touch X Y [X Y] (a finger, and where it goes), long X Y (it stays),
//! tap ACTION, back NAME (the key that goes back), page NAME (what is on the screen), covers TOP FOOT, rewrite TEXT (from the keyboard on the screen),
//! tabs NAME (the accounts at the top), press-tab N, hover-tab N (one of them, counted from 0),
//! other-notice read|open (what the newest message for one of them would be answered with),
//! edited (points at the mark of a changed message), time N (points at a time on show, 0 is the lowest), hint NAME (the name that shows under the pointer),
//! graph ID ID (the overview shows as if these people had talked for a while),
//! translator (the fake server translates from here on), translating NAME (whether the open channel is translated),
//! talking ID ID (these people are heard in our call, which works from then on), tally (the open channel's polls).

use crate::app::{App, Config, KeyIn, Popup, Screen, K};
use crate::attach::Drag;
use crate::canvas::{Canvas, Rect};
use crate::icons::Caption;
use crate::net::Ev;
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// The client as it comes up, with a fresh connection.
fn start() -> (App, mpsc::Receiver<Ev>) {
    let mut cfg = Config::load();
    // A first-install tour has no settings file to point at the fake server.
    if let Ok(port) = std::env::var("NYXR_TOUR_PORT") {
        cfg.instance = format!("http://127.0.0.1:{}", port.parse::<u16>().expect("mock port"));
        cfg.allow_http = true;
    }
    let (tx, rx) = mpsc::channel::<Ev>();
    let tx = Mutex::new(tx);
    let mut a = App::startup(cfg, Arc::new(move |e| drop(tx.lock().unwrap().send(e))));
    a.headless = true;
    (a, rx)
}

pub fn run(path: &str) {
    let started = Instant::now();
    let (mut a, mut rx) = start();
    let mut buf: Vec<u32> = Vec::new();
    let mut video = Vec::new();
    let mut room = Rect::new(0, 0, 960, 540);
    let mut cpu = 0.0;
    let mut writing = false;
    for line in std::fs::read_to_string(path).expect("script").lines() {
        let mut it = line.splitn(2, ' ');
        let (cmd, arg) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
        let raw = arg;
        let arg = &fill(&a, raw);
        let n: Vec<i32> = arg.split(' ').filter_map(|s| s.parse().ok()).collect();
        let began = Instant::now();
        let mut wait = 60;
        let mut playing = 0;
        match cmd {
            #[cfg(debug_assertions)]
            "updates" => {
                let port = a.cfg.instance.strip_prefix("http://127.0.0.1:").unwrap().parse().unwrap();
                a.updates.pretend(port, a.cfg.auto_update);
            }
            #[cfg(debug_assertions)]
            "translator" => {
                let port = a.cfg.instance.strip_prefix("http://127.0.0.1:").unwrap().parse().unwrap();
                let _ = crate::translate::TOUR.set(port);
            }
            "translating" => println!("log translating {arg}: {}", a.auto_translated(a.chan)),
            "first" => {
                a.resize(n[0], n[1], 1.0);
                paint(&mut a, &mut buf);
                let cpu = crate::os::cpu();
                println!("first paint: {:.2} ms ({cpu:.3} ms CPU)", started.elapsed().as_secs_f64() * 1000.0);
            }
            "size" => a.resize(n[0], n[1], n.get(2).map_or(1.0, |s| *s as f32 / 100.0)),
            "wait" => wait = n[0] as u64,
            "move" => drop(a.pointer(n[0], n[1])),
            "edited" => {
                let edited = |a: &App| a.signs.iter().rev().find(|s| matches!(s.1, Caption::Edited(_))).map(|s| s.0);
                let r = appear(&mut a, &rx, &mut buf, edited).expect("a message that was changed");
                let (x, y) = middle(&r);
                a.pointer(x, y);
            }
            "time" => {
                let nth = |a: &App| {
                    let times = a.signs.iter().filter(|s| matches!(s.1, Caption::Time(_)) && !s.0.empty());
                    let mut times: Vec<Rect> = times.map(|s| s.0).collect();
                    times.sort_by_key(|r| (-r.y, -r.x));
                    times.get(n[0] as usize).copied()
                };
                let r = appear(&mut a, &rx, &mut buf, nth).expect("a time");
                let (x, y) = middle(&r);
                a.pointer(x, y);
            }
            "phone" => {
                a.touch.on = n[0] != 0;
                a.all();
            }
            // A finger, seen from below the tabs: touch X Y, and to where it goes, or long X Y.
            "touch" | "long" => {
                use winit::event::TouchPhase::*;
                a.finger(Started, 1, (n[0], n[1]));
                if let [x, y, to_x, to_y] = n[..] {
                    for i in 1..=8 {
                        a.finger(Moved, 1, (x + (to_x - x) * i / 8, y + (to_y - y) * i / 8));
                    }
                }
                if cmd == "long" {
                    let end = Instant::now() + Duration::from_millis(500);
                    while Instant::now() < end {
                        step(&mut a, &rx, &mut buf, end);
                    }
                }
                a.finger(Ended, 1, (n[0], n[1]));
            }
            "tap" => {
                let Some(r) = appear(&mut a, &rx, &mut buf, |a| target(a, "press", &fill(a, raw))) else {
                    eprintln!("nothing to tap for {arg}");
                    std::process::exit(1);
                };
                use winit::event::TouchPhase::*;
                a.finger(Started, 1, middle(&r));
                a.finger(Ended, 1, middle(&r));
            }
            "back" => println!("log back {arg}: {}", a.step_back()),
            "page" => println!("log page {arg}: {:?}, keyboard {}", a.touch.page, a.touch.typing),
            // What a phone covers: covers TOP FOOT.
            "covers" => a.covered(n[0], n[1]),
            // The keyboard on the screen makes the field say this.
            "rewrite" => {
                let arg = arg.replace("\\n", "\n");
                a.touch.known = a.in_field().unwrap_or_default();
                a.rewrite(arg.clone(), arg.len(), arg.len());
                println!("log written: {:?}", a.in_field());
            }
            "tabs" => println!("log tabs {arg}: {}", a.band_words()),
            "press-tab" | "hover-tab" => {
                let (x, y) = a.band_at(n[0] as usize).expect("a tab");
                assert_eq!(a.band_point(x, y), Some(true));
                if cmd == "press-tab" {
                    assert!(a.band_click(true, true) && a.band_click(true, false));
                }
            }
            "hint" => println!("log hint {arg}: {}", a.hint_words()),
            "peek" => println!("log peek {arg}: {}", a.peek_words()),
            "field" => println!("log field {arg}: {}", a.line_words()),
            "keys" => println!("log keys {arg}: {}", a.mod_keys_words()),
            "click" | "right" => {
                a.pointer(n[0], n[1]);
                paint(&mut a, &mut buf);
                a.click(cmd == "right");
            }
            "press" | "press-right" | "hover" => {
                let Some(r) = appear(&mut a, &rx, &mut buf, |a| target(a, cmd, &fill(a, raw))) else {
                    eprintln!("nothing to press for {}", fill(&a, raw));
                    std::process::exit(1);
                };
                let (x, y) = middle(&r);
                a.pointer(x, y);
                paint(&mut a, &mut buf);
                if cmd != "hover" {
                    a.click(cmd == "press-right");
                }
                // The client asks every three seconds whether the code was approved.
                let end = Instant::now() + Duration::from_secs(20);
                while arg == "Login" && a.screen != Screen::Main && Instant::now() < end {
                    step(&mut a, &rx, &mut buf, end);
                }
            }
            "slide" => {
                let (what, part) = arg.rsplit_once(' ').expect("slide ACTION PERCENT");
                let part: i32 = part.parse().expect("a percentage");
                let bar = |a: &App| a.hits.iter().rev().find(|h| named(&h.act, what)).map(|h| h.r);
                let Some(r) = appear(&mut a, &rx, &mut buf, bar) else {
                    eprintln!("nothing to slide for {what}");
                    std::process::exit(1);
                };
                a.pointer(r.x + r.w / 2, r.y + r.h / 2);
                a.down();
                paint(&mut a, &mut buf);
                a.pointer(r.x + r.w * part / 100, r.y + r.h / 2);
                a.pull();
            }
            "bar" => {
                // Drags a scroll bar by so many pixels.
                let (what, by) = arg.rsplit_once(' ').expect("bar PANE PIXELS");
                let by: i32 = by.parse().expect("a distance");
                let bar = |a: &App| a.hits.iter().rev().find(|h| named(&h.act, &format!("Bar({what}"))).map(|h| h.r);
                let Some(r) = appear(&mut a, &rx, &mut buf, bar) else {
                    eprintln!("no scroll bar for {what}");
                    std::process::exit(1);
                };
                let (x, y) = middle(&r);
                a.pointer(x, y);
                a.down();
                paint(&mut a, &mut buf);
                a.pointer(x + if r.w > r.h { by } else { 0 }, y + if r.w > r.h { 0 } else { by });
                a.pull();
                paint(&mut a, &mut buf);
                a.up();
            }
            "scrolls" => {
                let people = a.people.as_ref().map_or(0.0, |p| p.scroll);
                let (rail, side, chat) = (a.rail_scroll, a.side_scroll, a.log().scroll);
                println!("log scrolls {arg}: servers {rail} channels {side} people {people} chat {chat}");
            }
            "popup" => {
                let name = match &a.popup {
                    None => "none".into(),
                    Some(Popup::Picker { tab, .. }) => format!("{tab:?}"),
                    Some(Popup::File(_)) => "a file".into(),
                    Some(Popup::Languages(_)) => "languages".into(),
                    Some(_) => "another".into(),
                };
                println!("log popup {arg}: {name}, recording {}", a.recorder.is_some());
            }
            "target" => {
                let target = a.keyboard_hit().map(|h| (&h.act, &h.alt));
                println!("log target {arg}: {target:?}");
            }
            "sign-in" => {
                if let Screen::Login { error: Some(message), .. } | Screen::Server { error: Some(message), .. } =
                    &a.screen
                {
                    println!("log sign-in: {message}");
                }
            }
            "over" => {
                let id = a.bar.map_or(0, |b| b.0);
                let said = a.log().msgs.iter().find(|m| m.id == id).map(|m| m.content.clone());
                println!("log over {arg}: {} at {:?}", said.unwrap_or("nothing".into()), a.bar.map(|b| b.2));
            }
            "faces" => {
                println!("log faces {arg}: {} emoji {:?} stickers {:?}", a.round(), a.d.prefs.emoji, a.d.prefs.stickers)
            }
            "moving" => {
                let l = a.log().scroll;
                println!("log moving {arg}: {}, scroll {l}, rise {}", a.motion.at.is_some(), a.motion.rise);
            }
            "playback" => {
                let end = began + Duration::from_millis(n[0] as u64);
                let mut frames = 0;
                let mut longest = Duration::ZERO;
                let start_cpu = crate::os::cpu();
                while Instant::now() < end {
                    let before: Vec<_> = a.anims.iter().filter_map(|&(k, _)| Some((k, a.imgs.anim(k)?.next))).collect();
                    longest = longest.max(step(&mut a, &rx, &mut buf, end));
                    for (k, next) in before {
                        if a.imgs.anim(k).is_some_and(|p| p.next != next) {
                            frames += 1;
                        }
                    }
                }
                println!("playback: {frames} advances ({:.1} ms CPU)", crate::os::cpu() - start_cpu);
                println!("longest event and paint: {:.3} ms", longest.as_secs_f64() * 1000.0);
            }
            "floating-video" => {
                let film = a.film.as_ref().expect("a floating video");
                let r = film.area;
                assert!(!r.empty() && r.bottom() <= film.bottom && r.intersect(&a.area_ed).empty());
                println!("log floating video {arg}: {} {} {}", r.x, r.y, r.w);
            }
            "audio" => println!("log audio {arg}: {}", a.audio_status()),
            "playing" => println!("log playing {arg}: {}", a.anims.len()),
            // Loading takes as long as the machine is busy.
            "until-playing" => (playing, wait) = (n[0] as usize, 15000),
            "volumes" => {
                let saved = Config::load().volumes;
                println!("log volumes {arg}: now {:?}, saved {saved:?}", a.cfg.volumes);
            }
            "drag-text" => {
                // Selects one whole piece of text the way a hand would.
                let Some(r) = appear(&mut a, &rx, &mut buf, |a| a.find_text(arg)) else {
                    eprintln!("no text on screen like {arg}");
                    std::process::exit(1);
                };
                a.pointer(r.x, r.y + 2);
                a.down();
                for (x, y) in [(r.x + r.w / 2, r.y + r.h / 2), (r.right() + 40, r.bottom() - 2)] {
                    a.pointer(x, y);
                    a.pull();
                    paint(&mut a, &mut buf);
                }
                a.up();
            }
            "hold" | "pull" | "hover-text" if n.len() != 2 => {
                let Some(r) = appear(&mut a, &rx, &mut buf, |a| a.find_phrase(arg)) else {
                    eprintln!("no text on screen like {arg}");
                    std::process::exit(1);
                };
                a.pointer(r.x + r.w / 2, r.y + r.h / 2);
                if cmd == "hold" {
                    a.down();
                } else if cmd == "pull" {
                    a.pull();
                }
            }
            "cues" => println!("log cues {arg}: {:?}", std::mem::take(&mut a.sounds.made)),
            "voice-settings" => {
                let c = Config::load();
                println!(
                    "log voice-settings {arg}: gain {} push {} key {} calls {} messages {} volume {} trying {:?}",
                    c.gain,
                    c.push,
                    c.talk_key,
                    c.call_sounds,
                    c.message_sounds,
                    c.sound_volume,
                    a.trying()
                );
            }
            "talk-key" => {
                let (key, down) = arg.split_once(' ').expect("talk-key NAME 0|1");
                a.hold_key(key, down == "1");
                println!("log talk-key {arg}: held {}", a.holding());
            }
            "graph" => a.graph_pretend(&arg.split(' ').filter_map(|s| s.parse().ok()).collect::<Vec<_>>()),
            "talking" => a.pretend(arg.split(' ').filter_map(|s| s.parse().ok()).collect()),
            "hold" => {
                a.pointer(n[0], n[1]);
                writing = a.on_text();
                a.down();
            }
            "pull" => {
                a.pointer(n[0], n[1]);
                if writing {
                    a.drag(n[0], n[1]);
                }
                a.pull();
            }
            "release" => {
                writing = false;
                a.up();
            }
            "marked" => println!("log marked {arg}: {:?}", cosmic_text::Edit::copy_selection(&a.ed)),
            "shift" => a.shift_to(arg == "1"),
            "middle" if arg == "1" => a.steer(),
            "middle" => a.unsteer(),
            "wheel" => a.wheel(n[0] as f32),
            "letters" => {
                let word = |i| if i % 8 == 0 && i < n[0] { ' ' } else { 'a' };
                a.typed(&(1..=n[0]).map(word).collect::<String>());
            }
            "count" => println!("log count {arg}: {:?}", a.room_left()),
            "notch" => a.notch(n[0] as f32),
            "motion" => a.motion.test = arg == "1",
            "type" => arg.chars().for_each(|c| a.typed(c.encode_utf8(&mut [0; 4]))),
            "key" => {
                let ctrl = arg.contains("ctrl+");
                let shift = arg.contains("shift+");
                let name = arg.rsplit('+').next().unwrap_or("");
                let k = match name {
                    "enter" => K::Enter,
                    "esc" => K::Esc,
                    "back" => K::Back,
                    "delete" => K::Del,
                    "up" => K::Up,
                    "down" => K::Down,
                    "tab" => K::Tab,
                    "home" => K::Home,
                    "end" => K::End,
                    "left" => K::Left,
                    "right" => K::Right,
                    "pgup" => K::PgUp,
                    "pgdn" => K::PgDn,
                    _ => K::Char,
                };
                a.key(KeyIn {
                    k,
                    text: if k == K::Char { name.into() } else { String::new() },
                    ctrl,
                    shift,
                    alt: arg.contains("alt+"),
                });
            }
            "travel" => a.travel(n[0] as isize),
            "theme" => a.set_theme(arg),
            "scheme" => a.on_ev(Ev::Scheme(match arg.as_str() {
                "dark" => Some(true),
                "light" => Some(false),
                _ => None,
            })),
            "focus" => a.focus(arg == "1"),
            "shot" => {
                a.all();
                paint(&mut a, &mut buf);
                shot(arg, &buf, a.whole());
            }
            "pop-size" => {
                room = Rect::new(0, 0, n[0], n[1]);
                a.pop_redraw();
            }
            "pop-move" => a.pop_move(n[0], n[1]),
            "pop-press" => {
                a.pop_move(n[0], n[1]);
                a.pop_down();
                a.pop_up(false);
            }
            "pop-hidden" => a.pop_hidden(n[0] != 0),
            "pop-full" => a.pop_set_full(n[0] != 0),
            "pop-close" => a.watch_pop(false),
            "pop-shot" => {
                println!(
                    "log pop {arg}: full {:?}, controls {}",
                    a.pop_full().expect("pop-out"),
                    a.pop_cursor().is_some()
                );
                shot(arg, &video, (room.w, room.h));
            }
            "check" if arg.starts_with("pop ") => {
                assert!(a.pop_full().is_some() && !video.is_empty());
                let mut fresh = vec![0xdeadbeef; video.len()];
                a.paint_pop(&mut Canvas { buf: &mut fresh, w: room.w, clip: room }, 1.);
                let bad = video.iter().zip(&fresh).filter(|(a, b)| a != b).count();
                println!("check {arg}: {bad} stale pixels");
            }
            "check" => {
                // Partial repaints must leave exactly what a full one draws.
                paint(&mut a, &mut buf);
                let mut part = buf.clone();
                let clock = a.slow_shown.clone();
                a.all();
                paint(&mut a, &mut buf);
                if a.slow_shown != clock {
                    // A second passed in between. That isn't stale, so compare again.
                    part = buf.clone();
                    a.all();
                    paint(&mut a, &mut buf);
                }
                let bad = part.iter().zip(&buf).filter(|(a, b)| a != b).count();
                println!("check {arg}: {bad} stale pixels");
                if bad > 0 {
                    let w = a.size.0 as usize;
                    let at =
                        part.iter().zip(&buf).enumerate().filter(|(_, (a, b))| a != b).map(|(i, _)| (i % w, i / w));
                    let (x, y): (Vec<_>, Vec<_>) = at.unzip();
                    let ends = |v: &[usize]| (v.iter().min().copied(), v.iter().max().copied());
                    println!("log stale at x {:?}, y {:?}", ends(&x), ends(&y));
                }
            }
            "paste" => {
                // `\\n` stands for a new line, and @NAME for the text that copying this theme gives.
                let s = match arg.strip_prefix('@') {
                    Some(n) => format!("# nyxr theme: {n}\n{}", crate::theme::source(n).expect("a theme")),
                    None => arg.replace("\\n", "\n"),
                };
                if let Some(at) = a.pending_paste() {
                    a.on_ev(Ev::VerifyPaste(at, Some(zeroize::Zeroizing::new(s))));
                } else {
                    a.on_ev(Ev::Clipboard(crate::net::Clip::Text(s)));
                }
            }
            "theme-file" => {
                let s = crate::theme::read(arg);
                let shown = if a.trying { "tries one" } else { &a.cfg.theme };
                println!("log theme {arg}: {:?}, uses {shown}, shows {}", s.as_deref().unwrap_or("none"), a.theme.name);
            }
            "theme-write" => {
                // As a person would with an editor.
                let (name, src) = arg.split_once(' ').expect("theme-write NAME TEXT");
                std::fs::create_dir_all(crate::theme::dir()).expect("folder");
                std::fs::write(crate::theme::file(name).expect("name"), src.replace("\\n", "\n")).expect("file");
            }
            // Closes the client and opens it again, signed in as before.
            "restart" => {
                a.save_drafts();
                let size = (a.whole(), a.base);
                (a, rx) = start();
                a.resize(size.0 .0, size.0 .1, size.1);
            }
            // Stands in for dragging files over the window and letting go.
            "drag" => a.file_drag(if arg == "1" { Drag::Over } else { Drag::Left }),
            "drop" => a.file_drag(Drag::Files(arg.split('|').map(std::path::PathBuf::from).collect())),
            "attach" => {
                a.on_ev(Ev::Clipboard(crate::net::Clip::File { name: "note.txt".into(), data: arg.as_bytes().into() }))
            }
            "network" => {
                let (offline, pending) = (a.offline.is_some(), a.pending.len());
                let last = a.log().msgs.last().unwrap();
                let count = last.reactions.first().map_or(0, |r| r.count);
                println!("log {arg}: {offline}, pending {pending}, last {:?}, reactions {count}", last.content);
            }
            "account" => {
                let home = a.cfg.accounts.home();
                let own =
                    home.strip_prefix(a.cfg.accounts.root()).unwrap_or(&home).display().to_string().replace('\\', "/");
                let names: Vec<String> = (0..a.cfg.accounts.list.len()).map(|i| a.cfg.accounts.label(i)).collect();
                println!("log account {arg}: {own}, {} of {names:?}", a.d.me.username);
            }
            "others" => {
                let shown = std::mem::take(&mut a.beside.shown);
                println!("log others {arg}: {:?}, shown {shown:?}, title {:?}", a.beside.log(), a.title().0);
            }
            // As if its notification was clicked.
            "other-notice" => {
                if let Some(n) = a.beside.newest() {
                    a.on_ev(Ev::Notice(crate::notify::Notice { read: arg == "read", ..n }));
                }
            }
            "log" => {
                let l = a.log();
                println!(
                    "log {arg}: {} messages, scroll {}, more {}, loading {}",
                    l.msgs.len(),
                    l.scroll,
                    l.more,
                    l.loading
                );
            }
            "lit" => {
                let mut v: Vec<String> =
                    a.d.channels.keys().filter(|c| a.d.lit(**c)).map(|c| a.d.chan_name(*c)).collect();
                v.sort();
                println!("log lit {arg}: {}", v.join(", "));
            }
            "typing" => {
                let v: Vec<String> = a.typing.iter().map(|t| a.d.user_name(t.1, a.guild_of(t.0))).collect();
                println!("log typing {arg}: {}", v.join(", "));
            }
            "strangers" => {
                let g = a.d.guild(a.guild_of(a.chan)).expect("a server");
                let who = a.logs[&a.chan].msgs.iter().map(|m| m.author.id);
                let n = who.filter(|u| !g.members.contains_key(u)).count();
                println!("log strangers {arg}: {n}");
            }
            // Stands in for choosing where in the save dialog.
            "savedir" => a.save_to = Some(arg.into()),
            "menu" => println!("log menu {arg}: {}", a.menu_words()),
            "toast" => println!("log toast {arg}: {}", a.toast.as_ref().map_or("", |t| &t.0)),
            "session" => {
                let there = |p: std::path::PathBuf| if p.exists() { "there" } else { "gone" };
                println!(
                    "log session {arg}: {}, pictures {}, {}",
                    if a.cfg.accounts.token(&a.cfg.instance).is_some() { "there" } else { "gone" },
                    there(crate::instance::pictures(&a.cfg.instance)),
                    if a.quit { "ends" } else { "goes on" }
                );
            }
            "where" => println!("log where {arg}: {}", a.d.chan_name(a.chan)),
            "calling" => {
                let c = a.voice.call.as_ref();
                println!("log calling {arg}: {}", c.map_or("nobody".into(), |c| a.d.chan_name(c.chan)));
            }
            "mods" => println!("log mods {arg}: {}", a.mod_words()),
            "joins" => a.mod_hurry(),
            "hidden" => a.video_hidden(n[0] != 0),
            "feeds" => {
                let wanted = a.watch.as_ref().unwrap().wanted();
                println!("log feeds {arg}: {:?}", wanted.iter().map(|(_, q)| *q).collect::<Vec<_>>());
            }
            "tiles" => {
                let w = a.watch.as_ref().expect("watching");
                println!("log tiles {arg}: {}", w.tiles.len());
                for (i, tile) in w.tiles.iter().enumerate() {
                    let i = i % 6;
                    let mut p = crate::voice::Picture::sample(320, 180);
                    if tile.camera {
                        // A different test card for each camera.
                        for (n, row) in p.planes[0].as_chunks_mut::<320>().0.iter_mut().enumerate() {
                            let x = if tile.local { 50 } else { 100 + i * 20 };
                            for (j, pixel) in row.iter_mut().enumerate() {
                                *pixel = if (j as i32 - x as i32).pow(2) + (n as i32 - 73).pow(2) < 34 * 34
                                    || (j as i32 - x as i32).pow(2) + (n as i32 - 190).pow(2) < 77 * 77
                                {
                                    200
                                } else {
                                    55 + (j / 5) as u8
                                };
                            }
                        }
                        p.planes[1].fill(85 + (i * 29 % 100) as u8);
                        p.planes[2].fill(92 + (i * 43 % 80) as u8);
                    }
                    tile.show(p);
                    tile.set_rate(60);
                }
                a.watch_news();
                a.all();
            }
            // Stands in for a picture of the screen being watched.
            "screen" => {
                use crate::voice::State;
                let screen = a.watch.as_ref().expect("watching").screen.clone();
                match arg.as_str() {
                    "waiting" => drop(screen.set(State::Waiting)),
                    "foreign" => drop(screen.set(State::Foreign)),
                    "broken" => drop(screen.set(State::Broken)),
                    _ => {
                        screen.show(crate::voice::Picture::sample(n[0] as usize, n[1] as usize));
                        screen.set_rate(n.get(2).map_or(0, |n| *n as u32));
                    }
                }
                a.watch_news();
            }
            "awake" => println!("log awake {arg}: {:?}", a.awake.level()),
            "boxes" => println!("log boxes {arg}: {}", a.boxes_words()),
            "lists" => println!("log lists {arg}: {:?}", Config::load().lists),
            "watching" => {
                let what = a.watch.as_ref().map(|w| {
                    let p = w.screen.pic.lock().unwrap();
                    format!("{:?} {}x{}", w.screen.state(), p.w, p.h)
                });
                println!("log watching {arg}: {}", what.unwrap_or("nothing".into()));
            }
            "standing" => {
                let said = a.sheet().map(|s| a.standing(s).words());
                println!("log standing {arg}: {}", said.unwrap_or("no profile"));
            }
            "tally" => println!("log tally {arg}: {}", a.poll_tally()),
            "slow" => println!("log slow {arg}: {:?}", a.slow_words(a.chan)),
            "text" => {
                let files = a.files.len();
                let (reply, edit) = (a.reply.is_some(), a.editing.is_some());
                println!("log composer {arg}: {:?} reply {reply} edit {edit} files {files}", a.ed_string());
            }
            "named" => {
                let id = arg.parse().expect("an ID");
                println!("log named {arg}: {}", a.d.mention(&crate::text::Span::User(id), a.guild_of(a.chan)).0);
            }
            "speed" => {
                let t = Instant::now();
                let start_cpu = crate::os::cpu();
                for i in 0..100 {
                    match arg.as_str() {
                        "" => a.all(),
                        "scroll" => a.wheel(if i < 50 { 48.0 } else { -48.0 }),
                        "hover" => drop(a.pointer(600, 150 + i * 71 % 700)),
                        "type" => a.typed("x"),
                        _ => panic!("unknown speed test"),
                    }
                    paint(&mut a, &mut buf);
                }
                let name = if arg.is_empty() { "full repaint" } else { arg };
                let cpu = (crate::os::cpu() - start_cpu) / 100.0;
                println!("{name}: {:.3} ms ({cpu:.3} ms CPU)", t.elapsed().as_secs_f64() * 10.0);
            }
            "cpu" => {
                // Since the last time this was asked.
                let now = crate::os::cpu();
                println!("cpu {arg}: {:.1} ms", now - cpu);
                cpu = now;
            }
            "smaps" => drop(std::fs::copy("/proc/self/smaps", arg)),
            "mem" => {
                crate::give_back_memory();
                let s = std::fs::read_to_string("/proc/self/smaps_rollup").unwrap_or_default();
                for l in s
                    .lines()
                    .filter(|l| ["Rss:", "Pss:", "Private_Clean:", "Private_Dirty:"].iter().any(|k| l.starts_with(k)))
                {
                    println!("mem {arg}: {l}");
                }
            }
            "" | "#" => {}
            _ => {
                eprintln!("unknown command {cmd}");
                std::process::exit(1);
            }
        }
        let end = Instant::now() + Duration::from_millis(wait);
        loop {
            step(&mut a, &rx, &mut buf, end);
            if Instant::now() >= end || playing > 0 && a.anims.len() >= playing {
                break;
            }
        }
        if a.pop_dirty() {
            let resized = video.len() != (room.w * room.h) as usize;
            if resized {
                video = vec![0; (room.w * room.h) as usize];
            }
            let dirty = a.pop_damage(room);
            let clip = if resized { room } else { dirty };
            if !clip.empty() {
                a.paint_pop(&mut Canvas { buf: &mut video, w: room.w, clip }, 1.);
            }
        } else if a.pop_full().is_none() {
            video.clear();
        }
        // A slow machine doesn't turn a double click into two clicks.
        let late = began.elapsed().saturating_sub(Duration::from_millis(wait));
        if let Some(c) = &mut a.clicked {
            c.0 += late;
        }
        a.boxes_late(late);
    }
}

/// Puts in the open channel and the newest message of one's own.
fn fill(a: &App, arg: &str) -> String {
    let mine = a.logs.get(&a.chan).and_then(|l| l.msgs.iter().rev().find(|m| m.author.id == a.d.me.id));
    arg.replace("$chan", &a.chan.to_string()).replace("$mine", &mine.map_or(0, |m| m.id).to_string())
}

/// Takes the next event, or lets the time pass until `end` at most.
fn step(a: &mut App, rx: &mpsc::Receiver<Ev>, buf: &mut Vec<u32>, end: Instant) -> Duration {
    let next = a.next_wake().map_or(end, |w| w.min(end));
    let event = rx.recv_timeout(next.saturating_duration_since(Instant::now()));
    let start = Instant::now();
    if let Ok(e) = event {
        a.on_ev(e);
    }
    // As the window does it, or a tour wouldn't notice what never gets its turn.
    if a.next_wake().is_some_and(|t| t <= Instant::now()) {
        a.tick();
    }
    a.change_over();
    a.beside_sync();
    a.settled();
    paint(a, buf);
    start.elapsed()
}

/// Looks for something on the screen. On a busy machine it can take a while to get there.
fn appear(
    a: &mut App,
    rx: &mpsc::Receiver<Ev>,
    buf: &mut Vec<u32>,
    find: impl Fn(&App) -> Option<Rect>,
) -> Option<Rect> {
    let end = Instant::now() + Duration::from_secs(10);
    paint(a, buf);
    loop {
        let found = find(a);
        if found.is_some() || Instant::now() >= end {
            return found;
        }
        step(a, rx, buf, end);
    }
}

fn middle(r: &Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

/// What a person could hit: nothing else may lie on top of its middle.
fn target(a: &App, cmd: &str, arg: &str) -> Option<Rect> {
    let found = a.hits.iter().enumerate().rev().find(|(i, h)| {
        let (x, y) = middle(&h.r);
        // A right press is for what has a menu: found by its action or by that.
        let fits = match (cmd, &h.alt) {
            ("press-right", Some(x)) => named(&h.act, arg) || named(x, arg),
            ("press-right", None) => false,
            _ => named(&h.act, arg),
        };
        fits && a.hits.iter().rposition(|o| o.r.contains(x, y)) == Some(*i)
    });
    found.map(|(_, h)| h.r)
}

/// Whether an action is the one a script means: `Admin(*Bans` starts and goes on like that.
fn named(a: &crate::app::Act, arg: &str) -> bool {
    let s = format!("{a:?}");
    let mut parts = arg.split('*');
    s.starts_with(parts.next().unwrap_or("")) && parts.all(|p| s.contains(p))
}

fn shot(path: &str, buf: &[u32], (w, h): (i32, i32)) {
    let px: Vec<u8> = buf.iter().flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8]).collect();
    image::save_buffer(path, &px, w as u32, h as u32, image::ColorType::Rgb8).expect("png");
}

fn paint(a: &mut App, buf: &mut Vec<u32>) {
    let (w, h) = a.whole();
    let full = Rect::new(0, 0, w, h);
    if buf.len() != (w * h) as usize {
        *buf = vec![0; (w * h) as usize];
        a.all();
    }
    let clip = std::mem::take(&mut a.dirty).down(a.band.h).intersect(&full);
    if !clip.empty() {
        a.paint_whole(buf, w, clip);
    }
}
