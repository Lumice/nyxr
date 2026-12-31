//! The second window owns its input, controls and repaint requests. The call
//! and the pictures stay with Watch when it moves between windows.

use super::*;
use std::mem::{replace, swap};

#[derive(Default)]
pub(super) struct Pop {
    pub dirty: Rect,
    pub all: bool,
    pub hidden: bool,
    pub full: bool,
    until: Option<Instant>,
    mouse: (i32, i32),
    scale: f32,
    hits: Vec<Hit>,
    volume: bool,
    choosing: bool,
    /// The list has what the overview shows instead of who shares.
    looks: bool,
    slide: Option<(Id, Rect)>,
    down: Option<(i32, i32)>,
    last: Option<(Instant, i32, i32)>,
}

impl Pop {
    pub(super) fn reset(&mut self) {
        self.hits.clear();
        self.volume = false;
        self.choosing = false;
        self.slide = None;
        self.down = None;
        self.last = None;
        self.all = true;
        self.reveal();
    }

    #[cfg(test)]
    pub(super) fn mutes(&self) -> Vec<Id> {
        self.hits.iter().filter_map(|h| if let Act::LocalMute(u) = h.act { Some(u) } else { None }).collect()
    }

    /// A click just enlarged a picture here. Another one fills the window.
    pub(super) fn pressed_once(&mut self) {
        self.last = Some((Instant::now(), self.mouse.0, self.mouse.1));
    }

    fn reveal(&mut self) {
        self.all |= self.until.is_none();
        self.until = Some(Instant::now() + Duration::from_secs(2));
    }

    fn hit(&self) -> Option<&Hit> {
        self.hits.iter().rev().find(|h| h.r.contains(self.mouse.0, self.mouse.1))
    }
}

impl App {
    fn pop(&self) -> Option<&Pop> {
        self.watch.as_ref()?.pop.as_deref()
    }

    fn pop_mut(&mut self) -> Option<&mut Pop> {
        self.watch.as_mut()?.pop.as_deref_mut()
    }

    pub fn watch_pop(&mut self, on: bool) {
        let Some(w) = &mut self.watch else { return };
        if w.pop.is_some() == on {
            return;
        }
        w.pop = on.then(|| {
            let mut p = Box::new(Pop { scale: self.scale, mouse: (-1, -1), ..Default::default() });
            p.reset();
            p
        });
        (w.full, w.painted, w.changed, w.grip, w.pressed) = (false, false, None, None, None);
        (w.area, w.all) = (Rect::default(), Rect::default());
        self.floats = None;
        if !on && self.voice.hidden {
            self.request_video();
        }
        self.all();
    }

    pub fn pop_title(&self) -> Option<String> {
        let w = self.watch.as_ref().filter(|w| w.pop.is_some())?;
        Some(if self.cfg.streamer { "nyxr".into() } else { format!("{} · nyxr", self.video_name(w)) })
    }

    pub(super) fn video_name(&self, w: &Watch) -> String {
        if w.grid {
            return if w.streams {
                format!("{} streams", w.tiles.len())
            } else if w.everyone {
                "Voice overview".into()
            } else {
                "Cameras".into()
            };
        }
        let name = self.d.user_name(w.screen.user, self.voice.call.as_ref().map_or(0, |c| c.guild));
        if w.screen.camera {
            name
        } else {
            format!("{name}'s screen")
        }
    }

    pub fn pop_size(&mut self) -> [u32; 2] {
        let w = self.watch.as_mut().unwrap();
        w.read();
        let width = broad(720, w.of).clamp(360, 960);
        [width as u32, tall(width, w.of).clamp(200, 720) as u32]
    }

    pub fn pop_dirty(&self) -> bool {
        self.pop().is_some_and(|p| (p.all || !p.dirty.empty()) && !p.hidden)
    }

    pub fn pop_damage(&mut self, full: Rect) -> Rect {
        let Some(p) = self.pop_mut() else { return Rect::default() };
        if p.hidden {
            return Rect::default();
        }
        let dirty = if p.all { full } else { p.dirty.intersect(&full) };
        p.all = false;
        p.dirty = Rect::default();
        dirty
    }

    pub fn pop_redraw(&mut self) {
        if let Some(p) = self.pop_mut() {
            p.all = true;
        }
    }

    pub fn pop_hidden(&mut self, hidden: bool) {
        let Some(p) = self.pop_mut() else { return };
        if p.hidden != hidden {
            p.hidden = hidden;
            p.all = true;
            if hidden {
                self.request_video();
            }
        }
    }

    pub fn pop_full(&self) -> Option<bool> {
        self.pop().map(|p| p.full)
    }

    pub fn pop_set_full(&mut self, full: bool) {
        if let Some(p) = self.pop_mut() {
            p.all |= p.full != full;
            p.full = full;
        }
    }

    pub fn pop_deadline(&self) -> Option<Instant> {
        let p = self.pop()?;
        p.until.filter(|_| p.slide.is_none() && p.down.is_none())
    }

    pub fn pop_tick(&mut self, now: Instant) {
        if self.pop_deadline().is_some_and(|t| t <= now) {
            let p = self.pop_mut().unwrap();
            p.until = None;
            (p.volume, p.choosing) = (false, false);
            p.hits.clear();
            p.all = true;
        }
    }

    pub fn pop_cursor(&self) -> Option<CursorIcon> {
        let p = self.pop()?;
        p.until?;
        Some(match p.hit().map(|h| &h.act) {
            _ if p.down.is_some() => CursorIcon::Grabbing,
            None | Some(Act::Row) => CursorIcon::Default,
            _ => CursorIcon::Pointer,
        })
    }

    pub fn pop_move(&mut self, x: i32, y: i32) {
        let Some(w) = &mut self.watch else { return };
        let Some(p) = &mut w.pop else { return };
        let old = p.hit().map(|h| h.r);
        let (ox, oy) = replace(&mut p.mouse, (x, y));
        p.reveal();
        p.all |= old != p.hit().map(|h| h.r);
        if let Some((u, line)) = p.slide {
            self.volume_at(u, line, x);
        } else if p.down.is_some() && w.zoom > 1. {
            w.mid.0 -= (x - ox) as f32 / w.pic.w.max(1) as f32;
            w.mid.1 -= (y - oy) as f32 / w.pic.h.max(1) as f32;
            p.all = true;
        }
    }

    pub fn pop_wheel(&mut self, steps: f32) {
        let Some(w) = &mut self.watch else { return };
        let Some(p) = &mut w.pop else { return };
        let (x, y) = p.mouse;
        p.reveal();
        if !w.grid && !w.screen.portrait && w.area.contains(x, y) && p.hit().is_none() {
            p.all = true;
            w.enlarge(x, y, 1.25f32.powf(steps));
        }
    }

    pub fn pop_down(&mut self) {
        if let Some(w) = &mut self.watch {
            w.back = None;
        }
        let Some(p) = self.pop_mut() else { return };
        p.reveal();
        let hit = p.hit().map(|h| (h.r, h.act.clone()));
        let (x, y) = p.mouse;
        if let Some((row, Act::Volume(u))) = hit {
            let pad = (p.scale * 10.).round() as i32;
            let line = Rect { x: row.x + pad, w: row.w - 2 * pad, ..row };
            p.slide = Some((u, line));
            return self.volume_at(u, line, x);
        }
        if p.volume {
            p.volume = false;
            p.all = true;
            return;
        }
        let picks = matches!(hit, Some((_, Act::PickStream(_) | Act::WatchAll | Act::Overview(_))));
        if p.choosing && !picks {
            p.choosing = false;
            p.all = true;
            return;
        }
        let Some((_, act)) = hit else {
            p.down = Some((x, y));
            return;
        };
        p.last = None;
        match act {
            Act::WatchVolume => {
                p.volume = true;
                p.all = true;
            }
            Act::WatchFull(on) => self.pop_set_full(on),
            Act::WatchPop(false) => self.watch_pop(false),
            Act::StopWatching => self.stop_watching(),
            Act::LocalMute(u) => self.local_mute(u),
            Act::WatchFit => {
                p.all = true;
                self.watch.as_mut().unwrap().zoom = 1.;
            }
            Act::Cameras => self.show_cameras(),
            Act::CallGrid => self.call_grid(),
            Act::PageOfCameras(i) => self.camera_page(i),
            Act::Tile(i) => self.select_tile(i),
            Act::WatchGrid => self.watch_grid(),
            Act::WatchAll => self.watch_all(),
            Act::ChooseStreams | Act::OverviewMenu => {
                p.looks = matches!(act, Act::OverviewMenu);
                p.choosing = true;
                p.all = true;
            }
            Act::Overview(c) => self.overview_set(c),
            Act::WatchToo(conn) => self.watch_too(&conn),
            Act::Unwatch(conn) => self.unwatch(&conn),
            Act::PickStream(conn) => {
                self.pick_stream(&conn);
                if let Some(p) = self.pop_mut() {
                    p.choosing = true;
                }
            }
            _ => {}
        }
    }

    pub fn pop_up(&mut self, cancel: bool) {
        let Some(p) = self.pop_mut() else { return };
        if p.slide.take().is_some() {
            self.cfg.save();
            return;
        }
        let Some(at) = p.down.take() else { return };
        let (x, y) = p.mouse;
        let near = |(a, b): (i32, i32)| (x - a).abs().max((y - b).abs()) <= (5. * p.scale) as i32;
        let last = p.last.take();
        if !cancel && near(at) {
            if last.is_some_and(|(t, a, b)| near((a, b)) && t.elapsed() < TWICE) {
                p.full = !p.full;
                p.all = true;
            } else {
                p.last = Some((Instant::now(), x, y));
                self.back_soon();
            }
        }
    }

    pub(super) fn away_bar(&mut self, cv: &mut Canvas, room: Rect, w: &Watch) -> i32 {
        let c = self.theme.colors.clone();
        let bar = Rect { h: self.px(BAR), ..room };
        cv.fill(bar, c.sidebar);
        let gap = self.px(EDGE);
        let mut right = bar.right() - gap / 2;
        let compact = bar.w < self.px(340.);
        for (text, act) in [("Stop watching", Act::StopWatching), ("Bring back", Act::WatchPop(false))] {
            let text = if compact && matches!(act, Act::StopWatching) { "Stop" } else { text };
            let width = self.tw(text, Face::Small) + gap;
            right -= width;
            let r = Rect { x: right, w: width, ..bar };
            let col = if self.hot(&r) { c.bright } else { c.accent };
            self.centre(cv, text, r, Face::Small, col);
            self.on(r, act);
        }
        let name = self.video_name(w);
        let text = format!("{name} in {} own window", if w.grid && !w.everyone { "their" } else { "its" });
        let width = right - bar.x - gap;
        let label = if self.tw(&text, Face::Small) <= width { &text } else { &name };
        self.txt(cv, label, bar.x + gap, bar.y + bar.h / 2, width, Face::Small, c.muted);
        self.rule(cv, bar.x, bar.bottom(), bar.w);
        bar.h + self.px(1.)
    }

    /// Who to watch, below the bar.
    fn pop_list(&mut self, cv: &mut Canvas, w: &Watch, room: Rect) {
        let c = self.theme.colors.clone();
        let looks = w.pop.as_ref().is_some_and(|p| p.looks);
        let items = if looks { self.overview_items() } else { self.stream_list(Some(w)) };
        let lines = items.iter().filter(|(_, a)| !matches!(a, Act::Block)).count() as i32;
        let (width, h) = (self.px(224.).min(room.w), self.px(32.).min(room.h / lines.max(1)));
        let list = Rect::new(room.right() - width, room.y, width, lines * h);
        cv.fill(list, c.raised);
        let mut row = Rect { h, ..list };
        for (s, act) in &items {
            if let Some(on) = self.ticked(act, Some(w)) {
                self.tick_row(cv, row, list, s, act.clone(), on);
                row.y += h;
                continue;
            }
            match act {
                Act::WatchAll => {
                    cv.fill(Rect { h: self.px(1.), ..row }, c.border);
                    let col = if self.hot(&row) { c.bright } else { c.text };
                    let pad = self.px(10.);
                    self.txt(cv, s, row.x + pad, row.y + h / 2, row.w - 2 * pad, Face::Ui, col);
                    self.on(row, act.clone());
                }
                _ => continue,
            }
            row.y += h;
        }
    }

    /// The caller supplies the surface itself. No saved RGB copy or chat layout.
    pub fn paint_pop(&mut self, cv: &mut Canvas, base: f32) {
        if self.pop().is_none_or(|p| p.hidden) {
            return;
        }
        let mut w = self.watch.take().unwrap();
        let p = w.pop.as_mut().unwrap();
        p.all = false;
        p.dirty = Rect::default();
        // Keep the controls reachable in a small window at high chat zoom.
        p.scale = (base * self.cfg.size(crate::app::Sz::Zoom)).min(cv.w as f32 / 320.);
        let controls = p.until.is_some();
        let (volume, choosing) = (p.volume, p.choosing);
        // Reuse the call controls, with a different scale and hit list on this display.
        let scale = replace(&mut self.scale, p.scale);
        let mouse = replace(&mut self.mouse, p.mouse);
        let cover = std::mem::take(&mut self.cover);
        let signs = std::mem::take(&mut self.signs);
        let glows = std::mem::take(self.glows.get_mut());
        p.hits.clear();
        swap(&mut self.hits, &mut p.hits);
        let room = Rect::new(0, 0, cv.w, (cv.buf.len() / cv.w.max(1) as usize) as i32);
        w.all = room;
        w.painted = true;
        self.watch_fit_tiles(&mut w, (room.w, room.h));
        w.read();
        self.watch_picture(cv, &mut w, room);
        if controls {
            let bar = Rect { h: self.px(BAR), ..room };
            cv.fill(bar, self.theme.colors.sidebar);
            self.watch_bar(cv, &w, bar);
            if let Some(s) = w.heard().filter(|_| volume) {
                let width = self.px(224.).min(room.w);
                let row = Rect::new(room.right() - width, bar.bottom(), width, self.px(48.));
                cv.fill(row, self.theme.colors.raised);
                self.volume_row(cv, row, s.user | SCREEN);
            }
            if choosing {
                self.pop_list(cv, &w, Rect { y: bar.bottom(), h: room.h - bar.h, ..room });
            }
        }
        swap(&mut self.hits, &mut w.pop.as_mut().unwrap().hits);
        (self.scale, self.mouse, self.cover, self.signs) = (scale, mouse, cover, signs);
        *self.glows.get_mut() = glows;
        self.watch = Some(w);
        self.request_video();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Config;
    use crate::model::{Channel, VoiceState};

    fn peer(conn: &str, user: Id, live: bool) -> VoiceState {
        VoiceState { user_id: user, channel_id: 7, self_stream: live, connection_id: conn.into(), ..Default::default() }
    }

    fn watching() -> App {
        let (net, _, _) = crate::net::fake("http://127.0.0.1:1".into());
        let mut a = App::new(net, Config::from_table(Default::default()), 1.);
        a.headless = true;
        a.d.me.id = 42;
        a.resize(1000, 700, 1.);
        a.d.channels.insert(7, Channel { id: 7, kind: 1, ..Default::default() });
        a.join(7);
        a.pretend(vec![]);
        a.voice_state(peer("one", 43, true));
        a.watch("one");
        a.watch.as_ref().unwrap().screen.show(Picture::sample(320, 180));
        a
    }

    fn draw(a: &mut App, w: i32, h: i32) -> Vec<u32> {
        let mut buf = vec![0xdeadbeef; (w * h) as usize];
        a.paint_pop(&mut Canvas { buf: &mut buf, w, clip: Rect::new(0, 0, w, h) }, 1.25);
        buf
    }

    #[test]
    fn turning_and_pinching_a_stream_on_a_phone() {
        use winit::event::TouchPhase::*;
        let mut a = watching();
        a.touch.on = true;
        a.resize(360, 720, 1.);
        a.resize(720, 360, 1.);
        assert!(a.watch_fills());
        let r = Rect::new(0, 0, 720, 360);
        let mut pixels = vec![0; 720 * 360];
        a.watch_view(&mut Canvas { buf: &mut pixels, w: 720, clip: r }, r);
        a.request_video();
        assert_eq!(a.watch.as_ref().unwrap().wanted().len(), 1);
        a.finger(Started, 1, (260, 180));
        a.finger(Started, 2, (460, 180));
        a.finger(Moved, 2, (560, 180));
        a.finger(Ended, 2, (560, 180));
        a.finger(Ended, 1, (260, 180));
        assert_eq!(a.watch.as_ref().unwrap().zoom, 1.5);
        assert!(a.watch_fills());
        assert!(!a.watch_items().iter().any(|(_, act)| matches!(act, Act::WatchPop(_) | Act::WatchFloat(_))));
        a.video_hidden(true);
        assert!(a.watch.as_ref().unwrap().wanted().is_empty());
        a.resize(360, 720, 1.);
        assert!(!a.watch_fills());
    }

    #[test]
    fn closing_returns_the_same_picture_and_ending_the_share_closes_the_window() {
        let mut a = watching();
        let first = a.watch.as_ref().unwrap().screen.clone();
        a.watch_float(true);
        a.watch_size(true);
        a.act(Act::WatchPop(true));
        assert!(!a.watch_fills() && a.floats.is_none());
        assert_eq!(a.pop_size(), [960, 540]);
        a.pop_set_full(true);
        assert!(!a.watch_size(false));
        a.watch_pop(false);
        assert!(!a.quit && a.pop_full().is_none());
        assert!(Arc::ptr_eq(&a.watch.as_ref().unwrap().screen, &first));
        a.watch_pop(true);
        a.pop_set_full(true);
        a.voice_state(peer("two", 44, true));
        a.watch("two");
        assert_eq!(a.pop_full(), Some(true));
        assert_eq!(a.watch_keys(), json!(["dm:7:two"]));
        a.voice_state(peer("two", 44, false));
        assert!(a.watch.is_none() && a.pop_full().is_none());
        a.watch("one");
        a.watch_pop(true);
        a.leave();
        assert!(a.pop_full().is_none() && a.watch.is_none());
    }

    #[test]
    fn frames_and_pointer_events_stay_in_the_video_window() {
        let mut a = watching();
        a.watch_pop(true);
        a.mouse = (250, 140);
        a.focused = false;
        a.on(Rect::new(0, 0, 500, 300), Act::Leave);
        a.dirty = Rect::default();
        let with_bar = draw(&mut a, 500, 300);
        assert!(!with_bar.contains(&0xdeadbeef));
        assert!(!a.pop_dirty());
        a.watch_news();
        assert!(a.pop_dirty() && a.dirty.empty());
        a.pop_tick(a.pop_deadline().unwrap());
        assert!(a.pop_cursor().is_none() && a.pop_deadline().is_none());
        let alone = draw(&mut a, 500, 300);
        assert!(alone[..500 * 38] != with_bar[..500 * 38]);
        assert!(alone[500 * 38..] == with_bar[500 * 38..]);
        assert!(!a.watch_wheel(60.) && !a.watch_down());
        a.pop_move(250, 150);
        assert!(a.pop_cursor().is_some() && a.pop_dirty());
        for _ in 0..2 {
            a.pop_down();
            a.pop_up(false);
        }
        assert_eq!(a.pop_full(), Some(true));
        a.pop_wheel(2.);
        draw(&mut a, 500, 300);
        a.pop_down();
        a.pop_move(280, 170);
        a.pop_up(false);
        let w = a.watch.as_ref().unwrap();
        assert!(w.zoom > 1. && w.mid.0 < 0.5);
        assert!(!a.focused && a.dirty.empty());
        assert_eq!((a.mouse, a.scale, a.size), ((250, 140), 1., (1000, 700)));
        assert!(matches!(a.hit(250, 140).unwrap().act, Act::Leave));
    }

    #[test]
    fn the_quality_follows_the_stream_and_only_its_bar_is_drawn_for_it() {
        let mut a = watching();
        let s = a.watch.as_ref().unwrap().screen.clone();
        assert_eq!(s.quality().as_deref(), Some("180p"));
        let w = a.watch.as_mut().unwrap();
        (w.of, w.all, w.area) = ((320, 180), Rect::new(10, 20, 320, 210), Rect::new(10, 50, 0, 0));
        assert!(s.set_rate(60) && !s.set_rate(60));
        assert_eq!(s.quality().as_deref(), Some("180p 60 FPS"));
        a.dirty = Rect::default();
        a.watch_news();
        assert_eq!(a.dirty, Rect::new(10, 20, 320, 30));
        a.dirty = Rect::default();
        a.watch_news();
        assert!(a.dirty.empty(), "the same number again is nothing new");
        s.show(Picture::sample(3840, 2160));
        assert_eq!(s.quality().as_deref(), Some("4K 60 FPS"));
        s.hide();
        assert_eq!(s.quality(), None);
        s.show(Picture::sample(320, 180));
        assert_eq!(s.quality().as_deref(), Some("180p"), "the old number says nothing about what comes next");
    }

    #[test]
    fn video_keys_do_not_type_in_chat_or_open_its_search() {
        use winit::keyboard::{Key, ModifiersState as Mods, NamedKey};
        let mut a = watching();
        a.watch_pop(true);
        let letter = |s: &str| Key::Character(s.into());
        a.pop_key(&letter("f"), Mods::CONTROL);
        assert!(a.popup.is_none() && a.pop_full() == Some(false));
        a.pop_key(&letter("f"), Mods::empty());
        assert_eq!(a.pop_full(), Some(true));
        a.pop_key(&Key::Named(NamedKey::Escape), Mods::empty());
        assert_eq!(a.pop_full(), Some(false));
        a.pop_key(&Key::Named(NamedKey::F11), Mods::empty());
        assert_eq!(a.pop_full(), Some(true));
        let before = a.voice.muted;
        a.pop_key(&letter("m"), Mods::CONTROL | Mods::SHIFT);
        assert_ne!(a.voice.muted, before);
        a.pop_key(&letter("d"), Mods::CONTROL | Mods::SHIFT);
        assert!(a.voice.deaf && a.ed_string().is_empty());
    }

    #[test]
    fn the_volume_slider_and_mute_only_change_the_share() {
        let mut a = watching();
        a.watch_pop(true);
        let press = |a: &mut App, action: fn(&Act) -> bool| {
            draw(a, 640, 360);
            let r = a.pop().unwrap().hits.iter().find(|h| action(&h.act)).unwrap().r;
            a.pop_move(r.x + r.w / 2, r.y + r.h / 2);
            a.pop_down();
            r
        };
        press(&mut a, |act| matches!(act, Act::WatchVolume));
        let r = press(&mut a, |act| matches!(act, Act::Volume(_)));
        a.pop_move(r.right(), r.y);
        a.pop_up(false);
        assert_eq!(a.volume(43 | SCREEN), 200);
        a.pop_move(100, 160);
        a.pop_down();
        press(&mut a, |act| matches!(act, Act::LocalMute(_)));
        assert_eq!((a.volume(43 | SCREEN), a.volume(43)), (0, 100));
        assert!(a.popup.is_none() && a.slide.is_none());
        press(&mut a, |act| matches!(act, Act::WatchPop(false)));
        assert!(a.pop_full().is_none() && a.watch.is_some());
    }

    #[test]
    fn the_list_ticks_several_and_stays_open() {
        let mut a = watching();
        a.voice_state(peer("two", 44, true));
        a.voice_state(peer("three", 45, true));
        a.watch_pop(true);
        let press = |a: &mut App, action: &dyn Fn(&Act) -> bool| {
            draw(a, 640, 360);
            let r = a.pop().unwrap().hits.iter().rfind(|h| action(&h.act)).unwrap().r;
            a.pop_move(r.x + r.w / 2, r.y + r.h / 2);
            a.pop_down();
        };
        let pick = |who: &'static str| move |act: &Act| matches!(act, Act::PickStream(c) if c == who);
        let on = |a: &App| a.watch.as_ref().unwrap().tiles.iter().map(|t| t.conn.clone()).collect::<Vec<_>>();
        press(&mut a, &|act| matches!(act, Act::ChooseStreams));
        press(&mut a, &pick("three"));
        assert_eq!(on(&a), ["one", "three"]);
        press(&mut a, &pick("one"));
        assert_eq!(on(&a), ["three"]);
        press(&mut a, &pick("two"));
        assert_eq!(on(&a), ["three", "two"]);
        // A click beside it only closes it.
        a.pop_move(40, 300);
        a.pop_down();
        draw(&mut a, 640, 360);
        assert!(!a.pop().unwrap().choosing && a.watch.as_ref().unwrap().grid && a.popup.is_none());
    }

    #[test]
    fn only_the_surface_showing_video_chooses_the_layer_and_can_pause_it() {
        let mut a = watching();
        a.watch_pop(true);
        let layers = |a: &App| a.watch.as_ref().unwrap().wanted().iter().map(|(_, q)| *q).collect::<Vec<_>>();
        draw(&mut a, 360, 202);
        assert_eq!(layers(&a), [0]);
        a.video_hidden(true);
        draw(&mut a, 640, 360);
        assert_eq!(layers(&a), [1]);
        a.video_hidden(false);
        a.watch_covers();
        a.request_video();
        assert_eq!(layers(&a), [1]);
        a.pop_hidden(true);
        a.watch_news();
        assert!(!a.pop_dirty() && layers(&a).is_empty());
        assert!(draw(&mut a, 640, 360).iter().all(|&p| p == 0xdeadbeef));
        a.pop_hidden(false);
        assert!(a.pop_dirty());
        draw(&mut a, 960, 540);
        assert_eq!(layers(&a), [2]);
        a.video_hidden(true);
        a.watch_pop(false);
        assert!(layers(&a).is_empty());
    }

    #[test]
    fn selecting_a_camera_and_returning_to_the_grid_stays_in_the_same_window() {
        let mut a = watching();
        a.voice_state(VoiceState { self_video: true, ..peer("one", 43, true) });
        a.show_cameras();
        a.watch_pop(true);
        draw(&mut a, 720, 260);
        assert_eq!(a.watch.as_ref().unwrap().wanted().len(), 2);
        a.pop_move(540, 130);
        a.pop_down();
        a.pop_up(false);
        assert!(a.watch.as_ref().unwrap().screen.camera);
        draw(&mut a, 720, 260);
        let grid = a.pop().unwrap().hits.iter().find(|h| matches!(h.act, Act::Cameras)).unwrap().r;
        a.pop_move(grid.x + grid.w / 2, grid.y + grid.h / 2);
        a.pop_down();
        assert!(a.watch.as_ref().unwrap().grid && a.pop_dirty());
    }

    #[test]
    fn updating_one_stream_in_a_popout_grid_damages_only_its_tile() {
        let mut a = watching();
        for (i, conn) in ["two", "three", "four"].into_iter().enumerate() {
            a.voice_state(peer(conn, 44 + i as Id, true));
        }
        a.watch_all();
        a.watch_pop(true);
        for t in &a.watch.as_ref().unwrap().tiles {
            t.show(Picture::sample(320, 180));
        }
        let full = Rect::new(0, 0, 960, 540);
        let mut buf = vec![0; (full.w * full.h) as usize];
        a.paint_pop(&mut Canvas { buf: &mut buf, w: full.w, clip: full }, 1.);
        assert!(!a.pop_dirty());
        let tile = a.watch.as_ref().unwrap().tiles[1].clone();
        let mut changed = Picture::sample(320, 180);
        changed.planes[0].fill(200);
        tile.show(changed);
        tile.preview();
        a.watch_news();
        let damage = a.pop_damage(full);
        assert!(damage == a.watch.as_ref().unwrap().cells[1] && damage.w < full.w && damage.h < full.h);
        a.paint_pop(&mut Canvas { buf: &mut buf, w: full.w, clip: damage }, 1.);
        let mut fresh = vec![0; (full.w * full.h) as usize];
        a.paint_pop(&mut Canvas { buf: &mut fresh, w: full.w, clip: full }, 1.);
        assert!(buf == fresh);
        assert_eq!(a.pop().unwrap().mutes().len(), 4);
    }

    #[test]
    fn popout_partial_damage_leaves_no_stale_pixels_across_controls_menus_resize_and_theme() {
        let mut a = watching();
        for (i, conn) in ["two", "three", "four"].into_iter().enumerate() {
            a.voice_state(peer(conn, 44 + i as Id, true));
        }
        a.watch_all();
        a.watch_pop(true);
        for t in &a.watch.as_ref().unwrap().tiles {
            t.show(Picture::sample(320, 180));
        }
        let check = |a: &mut App, buf: &mut Vec<u32>, room: Rect| {
            let resized = buf.len() != (room.w * room.h) as usize;
            if resized {
                *buf = vec![0; (room.w * room.h) as usize];
            }
            let dirty = a.pop_damage(room);
            let clip = if resized { room } else { dirty };
            if !clip.empty() {
                a.paint_pop(&mut Canvas { buf, w: room.w, clip }, 1.);
            }
            let mut full = vec![0; (room.w * room.h) as usize];
            a.paint_pop(&mut Canvas { buf: &mut full, w: room.w, clip: room }, 1.);
            assert!(*buf == full, "stale pop-out pixels after clip {clip:?}");
        };
        let room = Rect::new(0, 0, 960, 540);
        let mut buf = Vec::new();
        // Initial paint with controls visible.
        check(&mut a, &mut buf, room);
        // Controls disappear on timeout.
        a.pop_tick(Instant::now() + Duration::from_secs(5));
        assert!(a.pop_dirty());
        check(&mut a, &mut buf, room);
        // Controls reappear on pointer move, then open and close the stream chooser menu.
        a.pop_move(20, 20);
        check(&mut a, &mut buf, room);
        let choose = a.pop().unwrap().hits.iter().find(|h| matches!(h.act, Act::ChooseStreams)).unwrap().r;
        a.pop_move(choose.x + choose.w / 2, choose.y + choose.h / 2);
        a.pop_down();
        a.pop_up(false);
        check(&mut a, &mut buf, room);
        // Single tile update while menu is open must repaint the menu overlap cleanly.
        let tile = a.watch.as_ref().unwrap().tiles[1].clone();
        let mut p = Picture::sample(320, 180);
        p.planes[0].fill(180);
        tile.show(p);
        tile.preview();
        a.watch_news();
        check(&mut a, &mut buf, room);
        // Close menu by clicking outside it.
        a.pop_move(10, 300);
        a.pop_down();
        a.pop_up(false);
        check(&mut a, &mut buf, room);
        // Theme change and resize.
        std::rc::Rc::make_mut(&mut a.theme).colors.sidebar = 0xff22_3344;
        a.pop_redraw();
        check(&mut a, &mut buf, room);
        a.pop_redraw();
        check(&mut a, &mut buf, Rect::new(0, 0, 720, 420));
    }
}
