//! Exercise signalling without a server or sound devices.
use super::*;

fn room() -> Option<(Run, Session)> {
    let (wake, nudge) = Wake::pair().unwrap();
    let run = Run {
        opus: Opus::load().ok()?,
        shared: Arc::default(),
        orders: mpsc::channel().1,
        frames: mpsc::channel().1,
        wake,
        nudge,
        tell: Arc::new(|_| {}),
        volumes: HashMap::new(),
        talking: (vec![], false),
        blocked: false,
        watching: vec![],
    };
    let mut s = Session::new(None);
    s.me = "me".into();
    Some((run, s))
}

fn person(conn: &str, tracks: Vec<Track>) -> Person {
    Person { sid: conn.into(), identity: format!("user_42_{conn}"), tracks, ..Default::default() }
}

fn video(sid: &str, source: u64, muted: bool) -> Track {
    Track { sid: sid.into(), source, muted, ..Default::default() }
}

#[test]
fn replacing_a_muted_track_uses_the_live_one() {
    let Some((mut run, mut s)) = room() else { return };
    run.watching = vec![(Screen::camera("a", 42), 0), (Arc::new(Screen::new("b", 42)), 2)];
    let a = person("a", vec![video("old", 1, true), video("camera", 1, false)]);
    let b = person("b", vec![video("other", 1, false), video("paused", 3, true), video("screen", 3, false)]);
    run.people(&mut s, vec![a, b]);
    assert_eq!(s.subs, ["camera", "screen"]);
}

#[test]
fn a_departed_camera_leaves_no_frozen_picture() {
    let Some((mut run, mut s)) = room() else { return };
    let tile = Screen::camera("a", 42);
    run.watching = vec![(tile.clone(), 0)];
    let mut a = person("a", vec![video("camera", 1, false)]);
    run.people(&mut s, vec![a.clone()]);
    tile.show(Picture::sample(64, 32));
    a.gone = true;
    run.people(&mut s, vec![a]);
    assert!(s.subs.is_empty() && s.films.is_empty());
    assert_eq!(tile.state(), State::Waiting);
    assert_eq!(tile.pic.lock().unwrap().w, 0);
}

#[test]
fn reconnecting_as_a_listener_closes_the_microphone() {
    let Some((run, mut s)) = room() else { return };
    run.may(&mut s, true);
    assert!(run.shared.speak.load(Relaxed));
    let mut next = Session::new(None);
    run.may(&mut next, false);
    assert!(!run.shared.speak.load(Relaxed));
}

#[test]
fn a_quick_permission_change_still_stops_the_camera() {
    let Some((run, mut s)) = room() else { return };
    s.live = true;
    s.allowed = [true; 3];
    let request = share::Request {
        camera: Some(("generated".into(), Screen::local(42))),
        own: None,
        no: 1,
        with_sound: false,
        #[cfg(windows)]
        picker: Ok(None),
    };
    run.share(&mut s, Feed::Camera, Some(request)).unwrap();
    let me = |allowed| Person { sid: "me".into(), camera: Some(allowed), ..Default::default() };
    run.people(&mut s, vec![me(false), me(true)]);
    run.publish(&mut s, Feed::Camera).unwrap();
    assert!(s.shares[1].is_none());
}

#[test]
fn old_answers_do_not_consume_the_next_offer() {
    let Some((run, mut s)) = room() else { return };
    s.offers = 1;
    run.may(&mut s, true);
    let cid = s.cid.clone();
    run.signal(&mut s, Signal::Published { cid, sid: "mic".into() }).unwrap();
    assert_eq!(s.offers, 2);
    let old = wire::description(false, "obsolete", 1);
    run.signal(&mut s, wire::read(&old).unwrap()).unwrap();
    assert!(s.pending.is_some());
}

#[test]
fn permission_restored_waits_for_a_new_microphone_track() {
    let Some((run, mut s)) = room() else { return };
    run.may(&mut s, true);
    let cid = s.cid.clone();
    run.signal(&mut s, Signal::Published { cid, sid: "mic".into() }).unwrap();
    assert!(s.mic.is_some());
    run.may(&mut s, false);
    run.may(&mut s, true);
    assert!(s.mic.is_none());
}

#[test]
fn voice_time_starts_at_the_first_sample_of_the_frame() {
    let Some((run, _)) = room() else { return };
    let sh = &run.shared;
    sh.speak.store(true, Relaxed);
    sh.gain.store(100, Relaxed);
    sh.bits.store(64000, Relaxed);
    sh.ports.lock().unwrap().tone = Some(440);
    let mut time = None;
    sound::listen(run.opus, sh, 0, |f| {
        time = Some(f.time);
        sh.over.store(true, Relaxed);
    })
    .unwrap();
    assert_eq!(time, Some(0));
}

#[test]
fn unanswered_publication_or_offer_cannot_block_a_live_call_forever() {
    let Some((run, mut s)) = room() else { return };
    s.live = true;
    run.may(&mut s, true);
    let cid = s.cid.clone();
    *s.awaiting_mic.as_mut().unwrap() = Instant::now();
    assert!(run.events(&mut s).is_err());
    run.signal(&mut s, Signal::Published { cid, sid: "mic".into() }).unwrap();
    assert!(run.events(&mut s).is_ok());
    s.pending.as_mut().unwrap().1 = Instant::now();
    assert!(run.events(&mut s).is_err());
}

#[test]
fn late_screen_audio_never_becomes_a_microphone() {
    let Some((mut run, mut s)) = room() else { return };
    run.watching = vec![(Arc::new(Screen::new("a", 42)), 2)];
    let sound = "sound".to_string();
    let track = Track { sid: sound.clone(), audio: true, source: 4, ..Default::default() };
    run.people(&mut s, vec![person("a", vec![video("screen", 3, false), track])]);
    assert_eq!(listener(s.people.get("a"), &sound, &s.subs), Some(42 | SCREEN));
    run.people(&mut s, vec![person("a", vec![])]);
    assert_eq!(listener(s.people.get("a"), &sound, &s.subs), None);
    assert_eq!(listener(None, &sound, &s.subs), None);
}

#[test]
fn dropping_a_call_releases_its_audio_workers_and_buffers() {
    if Opus::load().is_err() {
        return;
    }
    let grant = Grant { endpoint: "ws://127.0.0.1:1".into(), ..Grant::default() };
    let ports = Ports { tone: Some(440), ..Default::default() };
    let choice = Choice { bits: 64000, ports: ports.clone(), ..Choice::default() };
    let cues = Arc::new(Cues::default());
    let weak = Arc::downgrade(&cues);
    let call = Call::start(grant, choice, HashMap::new(), cues, |_| {});
    if let Ok(call) = call {
        call.ports(ports);
        drop(call);
    }
    let until = Instant::now() + Duration::from_secs(2);
    while weak.strong_count() > 0 && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(weak.strong_count(), 0);
}
