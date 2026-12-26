//! Watching someone's screen: where it is shown, and drawing it at the size there
//! is room for. How it gets here is in voice/.

mod people;

use crate::app::{Act, App, Hit};
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::icons::Sign;
use crate::model::Id;
use crate::view::{Face, EDGE};
use crate::voice::{self, Picture, Screen, State, SCREEN};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::window::CursorIcon;

/// How high the bar over the picture is.
const BAR: f32 = 30.0;

/// The screen on show.
pub struct Watch {
    pub screen: Arc<Screen>,
    // The chosen picture and, in grid mode, up to four visible at once.
    pub tiles: Vec<Arc<Screen>>,
    grid: bool,
    pub everyone: bool,
    page: usize,
    visible: Vec<(Arc<Screen>, u8)>,
    painted: bool,
    cells: [Rect; 4],
    pub changed: Option<Instant>,
    /// It has the whole window.
    full: bool,
    /// Where it is drawn, and how large the picture was that this was made for.
    area: Rect,
    of: (usize, usize),
    /// How much larger than its room it is, and which part of it is in the middle.
    zoom: f32,
    mid: (f32, f32),
    /// The whole picture, most of which may be out of sight.
    pic: Rect,
    /// All of it with its bar, and the room above the chat.
    all: Rect,
    dock: Rect,
    /// How much of the height of the chat it may take.
    share: f32,
    grip: Option<Grip>,
    pressed: Option<Instant>,
}

/// Where a floating screen is, and how wide.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Float {
    pub x: i32,
    pub y: i32,
    pub w: i32,
}

#[derive(Clone, Copy, PartialEq)]
enum Hold {
    /// Moves it, held this far from its corner.
    Move(i32, i32),
    /// Pulls sides: left or right, top or bottom.
    Size(i32, i32),
    /// Moves the picture inside it.
    Pan,
    /// Changes how much room it takes from the chat.
    Split,
}

struct Grip {
    hold: Hold,
    at: (i32, i32),
    last: (i32, i32),
    moves: bool,
}

/// The most a screen can be enlarged.
const MOST: f32 = 8.0;

/// Where a picture of some size starts in `room`, with the part `mid` of it in
/// the middle where that leaves no empty space. Also gives what then is.
fn place(at: i32, room: i32, size: i32, mid: f32) -> (i32, f32) {
    if size <= room {
        return (at + (room - size) / 2, 0.5);
    }
    let x = (at as f32 + room as f32 / 2.0 - mid * size as f32) as i32;
    let x = x.clamp(at + room - size, at);
    (x, (at + room / 2 - x) as f32 / size as f32)
}

/// Fluxer's name for someone's screen.
pub(crate) fn key(guild: Id, chan: Id, conn: &str) -> String {
    let guild = if guild == 0 { "dm".into() } else { guild.to_string() };
    format!("{guild}:{chan}:{conn}")
}

impl App {
    /// What to tell Fluxer about whose screens we watch.
    pub fn watch_keys(&self) -> Value {
        let on = self
            .watch
            .as_ref()
            .and_then(|w| w.shown().iter().find(|t| !t.camera))
            .and_then(|t| self.d.voices.get(&t.conn));
        json!(on.map(|v| key(v.guild_id, v.channel_id, &v.connection_id)).into_iter().collect::<Vec<_>>())
    }

    /// Shows the screen of someone in our call.
    pub fn watch(&mut self, conn: &str) {
        let Some(v) = self.d.voices.get(conn) else { return };
        let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == v.channel_id);
        if !ours {
            return self.say("Join the channel to watch.");
        }
        if self.watch.as_ref().is_some_and(|w| !w.screen.camera && w.screen.conn == conn && !w.grid) {
            return;
        }
        if voice::formats().is_empty() && !self.headless {
            return self.say("Watching needs libavcodec 61, 62 or 63 on this computer.");
        }
        let screen = Arc::new(Screen::new(conn, v.user_id));
        let mut tiles = vec![screen.clone()];
        if let Some(w) = &self.watch {
            tiles.extend(w.tiles.iter().filter(|t| t.camera).cloned());
        }
        let everyone = self.watch.as_ref().is_some_and(|w| w.everyone);
        self.open_video(screen, tiles, false, everyone);
        self.toast = None;
    }

    fn open_video(&mut self, screen: Arc<Screen>, tiles: Vec<Arc<Screen>>, grid: bool, everyone: bool) {
        if let Some(old) = self.watch.take() {
            for (tile, _) in old.visible {
                tile.hide();
            }
        }
        self.watch = Some(Watch {
            screen,
            tiles,
            grid,
            everyone,
            page: 0,
            visible: vec![],
            painted: false,
            cells: Default::default(),
            changed: None,
            full: false,
            area: Rect::default(),
            of: (0, 0),
            zoom: 1.0,
            mid: (0.5, 0.5),
            pic: Rect::default(),
            all: Rect::default(),
            dock: Rect::default(),
            share: 0.6,
            grip: None,
            pressed: None,
        });
        self.video_changed();
    }

    pub fn show_cameras(&mut self) {
        if !self.has_cameras() {
            return;
        }
        if !self.headless && voice::formats().is_empty() && self.voice.call.as_ref().is_none_or(|c| c.preview.is_none())
        {
            return self.say("Watching cameras needs libavcodec 61, 62 or 63 with VP8 or H.264.");
        }
        self.show_grid(false);
    }

    fn show_grid(&mut self, everyone: bool) {
        let tiles = self.camera_tiles(everyone);
        if tiles.is_empty() {
            return;
        }
        if let Some(w) = &mut self.watch {
            w.everyone = everyone;
            w.tiles = tiles;
            let page = w.tiles.iter().position(|t| Arc::ptr_eq(t, &w.screen)).unwrap_or(0) / 4;
            self.camera_page(page);
        } else {
            self.open_video(tiles[0].clone(), tiles, true, everyone);
        }
    }

    fn camera_tiles(&self, everyone: bool) -> Vec<Arc<Screen>> {
        let Some(c) = &self.voice.call else { return vec![] };
        let old = self.watch.as_ref().map_or(&[][..], |w| w.tiles.as_slice());
        let mut tiles = vec![];
        if let Some(screen) = old
            .iter()
            .find(|s| !s.camera && self.d.voices.get(&s.conn).is_some_and(|v| v.self_stream && v.channel_id == c.chan))
        {
            tiles.push(screen.clone());
        }
        tiles.extend(c.preview.clone());
        for v in self.d.in_voice(c.chan).into_iter().filter(|v| v.self_video && v.connection_id != c.conn) {
            if everyone && tiles.iter().any(|t| t.camera && t.user == v.user_id) {
                continue;
            }
            let existing =
                old.iter().find(|t| t.camera && !t.portrait && t.conn == v.connection_id && t.user == v.user_id);
            tiles.push(existing.cloned().unwrap_or_else(|| Screen::camera(&v.connection_id, v.user_id)));
        }
        if everyone {
            self.include_people(&mut tiles, old);
        }
        tiles
    }

    pub fn camera_page(&mut self, page: usize) {
        let Some(w) = &mut self.watch else { return };
        w.page = page.min((w.tiles.len() - 1) / 4);
        w.grid = true;
        w.screen = w.tiles[w.page * 4].clone();
        self.video_changed();
    }

    pub fn select_tile(&mut self, i: usize) {
        let Some(w) = &mut self.watch else { return };
        let Some(tile) = w.tiles.get(i) else { return };
        w.screen = tile.clone();
        w.grid = false;
        self.video_changed();
    }

    fn video_changed(&mut self) {
        let moves = self.moves();
        if let Some(w) = &mut self.watch {
            (w.zoom, w.mid, w.grip, w.pressed) = (1., (0.5, 0.5), None, None);
            if moves && w.tiles.iter().any(|t| t.camera) {
                w.changed = Some(Instant::now());
                self.move_on();
            }
        }
        self.tell_voice();
        self.all();
    }

    pub fn video_hidden(&mut self, hidden: bool) {
        self.voice.hidden = hidden;
        if hidden {
            self.pause_own();
            self.imgs.only(&[]);
            self.request_video()
        } else {
            self.all()
        }
    }

    pub fn stop_watching(&mut self) {
        if let Some(p) = self.voice.call.as_ref().and_then(|c| c.preview.as_ref()) {
            p.hide();
        }
        if self.watch.take().is_none() {
            return;
        }
        if let Some(s) = self.sound() {
            s.watch(vec![]);
        }
        self.tell_voice();
        self.all();
    }

    /// Ends it when the screen is no longer shared, or we are no longer there.
    pub fn check_watch(&mut self) {
        let Some(w) = &self.watch else { return };
        if !w.grid && !w.tiles.iter().any(|t| t.camera) {
            if self
                .d
                .voices
                .get(&w.screen.conn)
                .is_none_or(|v| !v.self_stream || !self.voice.call.as_ref().is_some_and(|c| c.chan == v.channel_id))
            {
                self.stop_watching();
            }
            return;
        }
        let tiles = self.camera_tiles(w.everyone);
        if tiles.is_empty() {
            return self.stop_watching();
        }
        if tiles.len() == w.tiles.len() && tiles.iter().zip(&w.tiles).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return;
        }
        let w = self.watch.as_mut().unwrap();
        w.tiles = tiles;
        if w.grid || !w.tiles.iter().any(|t| Arc::ptr_eq(t, &w.screen)) {
            let page = w.page;
            self.camera_page(page);
        }
    }

    /// Larger or smaller. Says whether there was anything to change.
    pub fn watch_size(&mut self, full: bool) -> bool {
        let Some(w) = self.watch.as_mut().filter(|w| w.full != full) else { return false };
        (w.full, w.zoom, w.grip) = (full, 1.0, None);
        self.all();
        true
    }

    /// Lets it float over the chat, or puts it back above it.
    pub fn watch_float(&mut self, on: bool) {
        self.popup = None;
        let (size, pad) = (self.size, self.px(16.0));
        let (wide, top) = (self.px(440.0).min(size.0 - 2 * pad), self.px(64.0));
        if let Some(w) = &mut self.watch {
            (w.full, w.zoom) = (false, 1.0);
            self.floats = on.then_some(Float { x: size.0 - wide - pad, y: top, w: wide });
        }
        self.all();
    }

    pub fn watch_fit(&mut self) {
        if let Some(w) = &mut self.watch {
            w.zoom = 1.0;
        }
        self.all();
    }

    fn watch_floats(&self) -> bool {
        self.floats.is_some() && self.watch.as_ref().is_some_and(|w| !w.full)
    }

    // ---- the mouse ----

    /// Where the pointer is on it: sides that can be pulled, the picture, the bar.
    fn watch_at(&self) -> Option<Hold> {
        let (x, y) = self.mouse;
        let w = self.watch.as_ref().filter(|_| self.popup.is_none())?;
        let near = |a: i32, b: i32| (a - b).abs() <= self.px(5.0);
        let r = w.all;
        if self.watch_floats() {
            if r.inset(-self.px(5.0)).contains(x, y) {
                let side = |v, a, b| if near(v, a) { -1 } else { i32::from(near(v, b)) };
                let s = (side(x, r.x, r.right()), side(y, r.y, r.bottom()));
                if s != (0, 0) {
                    return Some(Hold::Size(s.0, s.1));
                }
            }
        } else if !w.full && x >= r.x && x < r.right() && near(y, r.bottom()) {
            return Some(Hold::Split);
        }
        if !r.contains(x, y) {
            return None;
        }
        if w.zoom > 1.0 && w.area.contains(x, y) {
            return Some(Hold::Pan);
        }
        Some(Hold::Move(x - r.x, y - r.y))
    }

    pub fn watch_icon(&self) -> Option<CursorIcon> {
        let grip = self.watch.as_ref().and_then(|w| w.grip.as_ref());
        match grip.map(|g| g.hold).or_else(|| self.watch_at())? {
            Hold::Size(0, _) | Hold::Split => Some(CursorIcon::RowResize),
            Hold::Size(_, 0) => Some(CursorIcon::ColResize),
            Hold::Size(a, b) if a == b => Some(CursorIcon::NwseResize),
            Hold::Size(..) => Some(CursorIcon::NeswResize),
            Hold::Pan | Hold::Move(..) if grip.is_some_and(|g| g.moves) => Some(CursorIcon::Grabbing),
            _ => None,
        }
    }

    /// The button went down. Says whether that was on the screen, but not on its buttons.
    pub fn watch_down(&mut self) -> bool {
        let Some(hold) = self.watch_at() else { return false };
        let (x, y) = self.mouse;
        let button = self
            .hit(x, y)
            .is_some_and(|h| matches!(h.act, Act::Tile(_)) || h.alt.is_none() && !matches!(h.act, Act::Block));
        if button && matches!(hold, Hold::Move(..)) {
            return false;
        }
        if let Some(w) = &mut self.watch {
            w.grip = Some(Grip { hold, at: (x, y), last: (x, y), moves: false });
        }
        true
    }

    /// The pointer moved. Says whether it has hold of the screen.
    pub fn watch_pull(&mut self) -> bool {
        let ((x, y), far, bar) = (self.mouse, self.px(5.0), self.px(BAR));
        let (least, near, pad) = (self.px(220.0), self.px(14.0), self.px(8.0));
        let (size, wide) = (self.size, self.px(480.0));
        let Some(w) = &mut self.watch else { return false };
        let Some(g) = &mut w.grip else { return false };
        g.moves |= (x - g.at.0).abs().max((y - g.at.1).abs()) >= far;
        if !g.moves {
            return true;
        }
        let (dx, dy) = (x - g.last.0, y - g.last.1);
        g.last = (x, y);
        match g.hold {
            Hold::Pan => {
                w.mid.0 -= dx as f32 / w.pic.w.max(1) as f32;
                w.mid.1 -= dy as f32 / w.pic.h.max(1) as f32;
                self.dirty = self.dirty.union(&w.area);
                return true;
            }
            Hold::Split => w.share = ((y - w.all.y) as f32 / w.dock.h.max(1) as f32).clamp(0.15, 0.85),
            Hold::Move(..) if w.full => return true,
            Hold::Move(mx, my) => {
                let f = self.floats.get_or_insert_with(|| {
                    // Out of its place, smaller, and still under the pointer.
                    let to = w.area.w.min(wide);
                    let part = mx as f32 / w.all.w.max(1) as f32;
                    g.hold = Hold::Move((part * to as f32) as i32, my.min(bar / 2));
                    Float { x: 0, y: 0, w: to }
                });
                let Hold::Move(mx, my) = g.hold else { return true };
                let h = bar + tall(f.w, w.of);
                // The edges of the window hold on to it a little.
                let hold = |v: i32, len: i32, most: i32| {
                    let end = most - len - pad;
                    match v {
                        v if (v - pad).abs() < near => pad,
                        v if (v - end).abs() < near => end,
                        v => v,
                    }
                };
                (f.x, f.y) = (hold(x - mx, f.w, size.0), hold(y - my, h, size.1));
            }
            Hold::Size(sx, sy) => {
                let Some(f) = &mut self.floats else { return true };
                let h = bar + tall(f.w, w.of);
                let (right, bottom) = (f.x + f.w, f.y + h);
                let by_x = if sx < 0 { right - x } else { x - f.x };
                let high = if sy < 0 { bottom - y } else { y - f.y } - bar;
                let by_y = (high.max(1) as i64 * w.of.0.max(16) as i64 / w.of.1.max(9) as i64) as i32;
                let to = match (sx, sy) {
                    (0, _) => by_y,
                    (_, 0) => by_x,
                    _ => by_x.max(by_y),
                };
                let room = ((size.1 - bar) as i64 * w.of.0.max(16) as i64 / w.of.1.max(9) as i64) as i32;
                f.w = to.clamp(least.min(size.0), size.0.min(room).max(least.min(size.0)));
                if sx < 0 {
                    f.x = right - f.w;
                }
                if sy < 0 {
                    f.y = bottom - bar - tall(f.w, w.of);
                }
            }
        }
        self.all();
        true
    }

    /// Whether letting go would put it back above the chat.
    fn watch_docks(&self) -> bool {
        let Some(w) = self.watch.as_ref().filter(|w| !w.full && !w.dock.empty()) else { return false };
        let (x, y) = self.mouse;
        matches!(w.grip, Some(Grip { hold: Hold::Move(..), moves: true, .. }))
            && Rect { h: self.px(40.0), ..w.dock }.contains(x, y)
    }

    pub fn watch_up(&mut self) -> bool {
        let docks = self.watch_docks();
        let Some(w) = &mut self.watch else { return false };
        let Some(g) = w.grip.take() else { return false };
        if docks {
            self.floats = None;
        }
        // Twice fills the window, or ends that.
        let twice = w.pressed.take().is_some_and(|t| t.elapsed() < Duration::from_millis(400));
        if !g.moves && matches!(g.hold, Hold::Move(..) | Hold::Pan) {
            if twice {
                let full = !w.full;
                self.watch_size(full);
            } else {
                w.pressed = Some(Instant::now());
            }
        }
        self.all();
        true
    }

    /// Enlarges the picture around the pointer. Says whether it was there.
    pub fn watch_wheel(&mut self, dy: f32) -> bool {
        let ((x, y), k) = (self.mouse, 1.25f32.powf(dy / (60.0 * self.scale)));
        let Some(w) = self.watch.as_mut().filter(|w| w.area.contains(x, y)) else { return false };
        if w.grid || w.screen.portrait {
            return true;
        }
        let to = (w.zoom * k).clamp(1.0, MOST);
        // Back to all of it, without a rest that can't be seen.
        let to = if to < 1.05 { 1.0 } else { to };
        let k = to / w.zoom;
        let keep = |p: i32, at: i32, size: i32, room: i32, start: i32| {
            // What is under the pointer stays there.
            let part = (p - at) as f32 / size.max(1) as f32;
            let size = size as f32 * k;
            (start as f32 + room as f32 / 2.0 - (p as f32 - part * size)) / size
        };
        w.mid = (keep(x, w.pic.x, w.pic.w, w.area.w, w.area.x), keep(y, w.pic.y, w.pic.h, w.area.h, w.area.y));
        w.zoom = to;
        self.all();
        true
    }

    // ---- drawing ----

    pub fn watch_fills(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.full)
    }

    /// There is another picture, or something else about it changed.
    pub fn watch_news(&mut self) {
        let Some(w) = &self.watch else { return };
        if w.grid {
            // A new frame should cost only its own tile.
            for (s, r) in w.shown().iter().zip(&w.cells) {
                if !s.portrait && (s.fresh() || s.state() != State::Playing) {
                    self.dirty = self.dirty.union(r);
                }
            }
            return;
        }
        let p = w.screen.pic.lock().unwrap();
        if w.screen.state() == State::Playing && w.of == (p.w, p.h) {
            self.dirty = self.dirty.union(&w.area);
        } else {
            drop(p);
            self.all();
        }
    }

    /// How loud the screen is that is watched.
    pub fn watch_volume(&mut self) {
        let Some(user) = self.watch.as_ref().and_then(|w| w.shown().iter().find(|s| !s.camera)).map(|s| s.user) else {
            return;
        };
        let items = self.stream_controls(user);
        self.popup = Some(crate::app::Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        self.all();
    }

    fn stream_controls(&self, user: Id) -> Vec<(String, Act)> {
        let u = user | SCREEN;
        vec![("Stream volume".into(), Act::Volume(u)), (self.local_label(u).into(), Act::LocalMute(u))]
    }

    pub fn watch_items(&self) -> Vec<(String, Act)> {
        let Some(w) = &self.watch else { return vec![] };
        let size = if w.full { "Smaller" } else { "Fill the window" };
        let mut items = vec![
            (size.into(), Act::WatchFull(!w.full)),
            if self.watch_floats() {
                ("Put it above the chat".into(), Act::WatchFloat(false))
            } else {
                ("Let it float".into(), Act::WatchFloat(true))
            },
            ("Stop watching".into(), Act::StopWatching),
        ];
        if let Some(screen) = w.shown().iter().find(|s| !s.camera) {
            items.splice(..0, self.stream_controls(screen.user));
        }
        if !w.grid && w.tiles.iter().any(|t| t.camera) {
            items.insert(
                0,
                if w.everyone {
                    ("Show everyone".into(), Act::CallGrid)
                } else {
                    ("Watch cameras".into(), Act::Cameras)
                },
            );
        }
        items
    }

    /// Draws the screen at the top of `room` and says how much of its height that took.
    pub fn watch_view(&mut self, cv: &mut Canvas, room: Rect) -> i32 {
        let floats = self.watch_floats();
        let Some(mut w) = self.watch.take() else { return 0 };
        w.dock = if w.full { w.dock } else { room };
        if floats {
            self.watch = Some(w);
            return 0;
        }
        let bar = self.px(BAR);
        w.read();
        // In the chat it leaves room for what is written.
        let most = if w.full { room.h } else { ((room.h as f32 * w.share) as i32).max(self.px(60.0) + bar) };
        let all = Rect { h: if w.full { room.h } else { most.min(bar + tall(room.w, w.of)) }, ..room };
        self.watch_paint(cv, &mut w, all);
        if !w.full {
            cv.fill(Rect::new(all.x, all.bottom(), all.w, self.px(1.0)), self.theme.colors.border);
        }
        self.watch = Some(w);
        all.h + self.px(1.0)
    }

    /// What a floating screen will cover, so that nothing lights up below it.
    pub fn watch_covers(&mut self) {
        if let Some(w) = &mut self.watch {
            w.painted = false;
        }
        self.cover = Rect::default();
        if !self.watch_floats() {
            return;
        }
        let (size, bar) = (self.size, self.px(BAR));
        let (Some(w), Some(f)) = (&mut self.watch, &mut self.floats) else { return };
        w.read();
        // The window may have become smaller.
        f.w = f.w.min(size.0);
        let h = bar + tall(f.w, w.of);
        f.x = f.x.clamp(0, (size.0 - f.w).max(0));
        f.y = f.y.clamp(0, (size.1 - h.min(size.1)).max(0));
        w.all = Rect::new(f.x, f.y, f.w, h);
        self.cover = w.all;
    }

    /// Draws a floating screen over everything but windows and menus.
    pub fn watch_over(&mut self, cv: &mut Canvas) {
        if !self.watch_floats() {
            return;
        }
        let docks = self.watch_docks();
        self.cover = Rect::default();
        let Some(mut w) = self.watch.take() else { return };
        let c = self.theme.colors.clone();
        if docks {
            cv.fill(Rect { h: self.px(40.0), ..w.dock }, with_alpha(c.accent, 90));
        }
        let (all, line) = (w.all, self.px(1.0));
        cv.fill(all.inset(-line), c.border);
        self.on(all, Act::Block);
        self.watch_paint(cv, &mut w, all);
        self.watch = Some(w);
        // Until the next picture, what is below it stays dark.
        self.cover = all;
    }

    fn watch_paint(&mut self, cv: &mut Canvas, w: &mut Watch, all: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        w.painted = true;
        let state = w.screen.state();
        let bar = self.px(BAR);
        w.all = all;
        let room = Rect { y: all.y + bar, h: (all.h - bar).max(1), ..all };
        // As large as fits, and then as much larger as was asked for.
        let high = tall(room.w, w.of).min(room.h).max(1);
        let wide = if tall(room.w, w.of) <= room.h { room.w } else { broad(high, w.of).min(room.w) };
        let (pw, ph) = ((wide as f32 * w.zoom) as i32, (high as f32 * w.zoom) as i32);
        let (x, mx) = place(room.x, room.w, pw, w.mid.0);
        let (y, my) = place(room.y, room.h, ph, w.mid.1);
        (w.pic, w.mid) = (Rect::new(x, y, pw, ph), (mx, my));
        w.area = room.intersect(&w.pic);

        cv.fill(all, c.sidebar);
        let name = self.d.user_name(w.screen.user, self.voice.call.as_ref().map_or(0, |c| c.guild));
        let mid = all.y + bar / 2;
        let mut right = all.right() - self.px(8.0);
        // The bar and the picture can be dragged; the buttons lie on top.
        self.hits.push(Hit { r: Rect { h: bar, ..all }, act: Act::Row, alt: Some(Act::WatchMenu) });
        if !w.grid {
            self.hits.push(Hit { r: w.area, act: Act::WatchFull(!w.full), alt: Some(Act::WatchMenu) });
        }
        let mut signs = vec![
            (Sign::Stop, Act::StopWatching),
            (if w.full { Sign::Smaller } else { Sign::Larger }, Act::WatchFull(!w.full)),
        ];
        if !w.full {
            let up = self.floats.is_some();
            signs.push((if up { Sign::Dock } else { Sign::Float }, Act::WatchFloat(!up)));
        }
        if !w.grid && w.tiles.iter().any(|t| t.camera) {
            signs.push(self.grid_act(w.everyone));
        }
        for (s, act) in signs {
            let sw = self.sign_w(s);
            right -= sw;
            let r = Rect::new(right, mid - self.px(13.0), sw, self.px(26.0));
            let col = if self.hot(&r) { c.bright } else { c.muted };
            self.sign(cv, s, r, Face::Small, col);
            self.on(r, act);
        }
        let x = all.x + self.px(EDGE);
        let left = x + if w.grid && w.tiles.len() > 4 { self.px(88.) } else { 0 };
        if let Some(screen) = w.shown().iter().find(|s| !s.camera) {
            let u = screen.user | SCREEN;
            let v = self.volume(u);
            let sign = if v == 0 { Sign::UnmuteStream } else { Sign::MuteStream };
            let sw = self.sign_w(sign);
            let pad = self.px(12.);
            let long = self.tw("Volume 200%", Face::Small) + pad;
            let (label, width) = if right - left >= sw + long + self.px(88.) {
                (format!("Volume {v}%"), long)
            } else {
                (format!("{v}%"), self.tw("200%", Face::Small) + pad)
            };
            if right - left >= sw + width {
                right -= width;
                let r = Rect::new(right, all.y, width, bar);
                self.centre(cv, &label, r, Face::Small, if self.hot(&r) { c.bright } else { c.accent });
                self.on(r, Act::WatchVolume);
            }
            if right - left >= sw {
                right -= sw;
                let r = Rect::new(right, all.y, sw, bar);
                let col = if self.hot(&r) {
                    c.bright
                } else if v == 0 {
                    c.accent
                } else {
                    c.muted
                };
                self.sign(cv, sign, r, Face::Small, col);
                self.on(r, Act::LocalMute(u));
            }
        }
        if w.zoom > 1.0 {
            let s = format!("{}%", (w.zoom * 100.0).round() as i32);
            let sw = self.tw(&s, Face::Small) + self.px(16.0);
            right -= sw;
            let r = Rect::new(right, mid - self.px(13.0), sw, self.px(26.0));
            let col = if self.hot(&r) { c.bright } else { c.accent };
            self.centre(cv, &s, r, Face::Small, col);
            self.on(r, Act::WatchFit);
        }
        if w.grid {
            if w.tiles.len() > 4 {
                let pages = w.tiles.len().div_ceil(4);
                let label = format!("{} / {}  ›", w.page + 1, pages);
                self.button(
                    cv,
                    Rect::new(x, all.y + self.px(2.), self.px(88.), bar - self.px(4.)),
                    &label,
                    Act::PageOfCameras((w.page + 1) % pages),
                    false,
                );
            }
            w.area = room;
            self.draw_tiles(cv, w, room);
            return;
        }
        if w.screen.portrait {
            self.person_tile(cv, room, &w.screen);
            self.tile_fade(cv, w);
            return;
        }
        let title = if w.screen.camera { name } else { format!("{name}'s screen") };
        self.txt(cv, &title, x, mid, right - x, Face::Small, c.muted);

        if state == State::Playing && cv.visible(&w.area) {
            let old = cv.push_clip(w.area);
            cv.video(w.pic, &w.screen.pic.lock().unwrap());
            cv.clip = old;
            self.tile_fade(cv, w);
            if w.screen.drawn() {
                if let Some(s) = self.sound() {
                    s.seen();
                }
            }
        }
        if w.everyone && w.screen.camera {
            self.person_tile(cv, room, &w.screen);
        }
        if state != State::Playing {
            #[cfg(windows)]
            let problem = w.screen.problem.lock().unwrap();
            let s = match state {
                #[cfg(windows)]
                State::Broken if !problem.is_empty() => problem.as_str(),
                #[cfg(windows)]
                State::Foreign if voice::formats().len() == 1 => {
                    "For H.264 on Windows N, install the Media Feature Pack."
                }
                State::Foreign if w.screen.camera => "Unsupported camera format",
                State::Broken if w.screen.camera => "This camera can’t be shown.",
                State::Foreign => "Asking for a format that nyxr can show",
                State::Broken => "This screen can't be shown.",
                _ => "Waiting for the picture",
            };
            // Not only as wide as the last picture was.
            let r = Rect { x: all.x, w: all.w, ..w.area };
            self.centre(cv, s, r.inset(self.px(10.0)), Face::Ui, c.muted);
        }
    }
    fn tile_fade(&self, cv: &mut Canvas, w: &Watch) {
        if let Some(t) = w.changed {
            let alpha = ((1. - crate::motion::along(t, 0.14)) * 120.) as u8;
            cv.fill(w.area, with_alpha(self.theme.colors.sidebar, alpha));
        }
    }

    /// Reconcile after layout, including the popup over the tiles. The
    /// damage clip alone says nothing about which pictures are visible.
    pub fn request_video(&mut self) {
        let Some(w) = &mut self.watch else { return };
        let window = Rect::new(0, 0, self.size.0, self.size.1);
        let covered = if self.popup.is_some() { self.motion.panel } else { Rect::default() };
        let visible = || {
            w.shown().iter().enumerate().filter_map(|(i, t)| {
                let area = if w.grid { w.cells[i] } else { w.area };
                let r = area.intersect(&window);
                if t.portrait || self.voice.hidden || !w.painted || r.empty() || r.intersect(&covered) == r {
                    return None;
                }
                let size = if w.grid { area } else { w.pic };
                let quality = if !t.camera {
                    2
                } else if size.w <= 360 || size.h <= 200 {
                    0
                } else if size.w <= 720 || size.h <= 400 {
                    1
                } else {
                    2
                };
                Some((t, quality))
            })
        };
        if visible().map(|(s, q)| (Arc::as_ptr(s), q)).eq(w.visible.iter().map(|(s, q)| (Arc::as_ptr(s), *q))) {
            return;
        }
        for (t, _) in &w.visible {
            if !visible().any(|(s, _)| Arc::ptr_eq(s, t)) {
                t.hide();
            }
        }
        w.visible = visible()
            .map(|(s, q)| {
                s.drawn();
                (s.clone(), q)
            })
            .collect();
        let wanted = w.wanted();
        if let Some(s) = self.sound() {
            s.watch(wanted);
        }
    }

    fn draw_tiles(&mut self, cv: &mut Canvas, w: &mut Watch, room: Rect) {
        let count = w.shown().len();
        let cols = if count == 1 { 1 } else { 2 };
        let rows = if count <= 2 { 1 } else { 2 };
        let gap = self.px(4.);
        let width = (room.w - gap * (cols - 1)) / cols;
        let height = (room.h - gap * (rows - 1)) / rows;
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(EDGE);
        let mut cells = [Rect::default(); 4];
        for (i, s) in w.shown().iter().enumerate() {
            let x = if i == 2 && count == 3 {
                room.x + (room.w - width) / 2
            } else {
                room.x + i as i32 % cols * (width + gap)
            };
            let r = Rect::new(x, room.y + i as i32 / cols * (height + gap), width, height);
            cells[i] = r;
            let alt = if s.camera { Act::PersonMenu(s.user) } else { Act::WatchMenu };
            self.hits.push(Hit { r, act: Act::Tile(w.page * 4 + i), alt: Some(alt) });
            if !cv.visible(&r) {
                continue;
            }
            if s.portrait {
                self.person_tile(cv, r, s);
                continue;
            }
            let name = self.d.user_name(s.user, self.voice.call.as_ref().map_or(0, |c| c.guild));
            let name = if s.camera { name } else { format!("{name}'s screen") };
            let state = s.state();
            let p = s.pic.lock().unwrap();
            let high = tall(r.w, (p.w, p.h)).min(r.h);
            let wide = broad(high, (p.w, p.h)).min(r.w);
            let dst = Rect::new(r.x + (width - wide) / 2, r.y + (height - high) / 2, wide, high);
            cv.fill(r, c.bg);
            if state == State::Playing {
                cv.video(dst, &p);
            } else {
                let text = match state {
                    State::Foreign => "Unsupported video format",
                    State::Broken => "Can't show video",
                    _ => "Waiting for video",
                };
                self.centre(cv, text, r, Face::Small, c.muted);
            }
            drop(p);
            if state == State::Playing && s.drawn() {
                if let Some(call) = self.sound() {
                    call.seen();
                }
            }
            if w.everyone && s.camera {
                self.person_tile(cv, r, s);
                continue;
            }
            let h = self.px(24.);
            let label = Rect::new(
                dst.x + pad / 2,
                dst.bottom() - h - pad / 2,
                (self.tw(&name, Face::Small) + pad).min(dst.w - pad),
                h,
            );
            cv.rrect(label, self.px(t.shape.radius as f32), if self.hot(&r) { c.raised } else { c.sidebar });
            self.txt(cv, &name, label.x + pad / 2, label.y + h / 2, label.w - pad, Face::Small, c.bright);
        }
        w.cells = cells;
        self.tile_fade(cv, w);
    }
}

impl Watch {
    fn shown(&self) -> &[Arc<Screen>] {
        if self.grid {
            &self.tiles[self.page * 4..self.tiles.len().min(self.page * 4 + 4)]
        } else {
            std::slice::from_ref(&self.screen)
        }
    }
    pub fn wanted(&self) -> Vec<(Arc<Screen>, u8)> {
        self.visible.iter().filter(|(s, _)| !s.local).cloned().collect()
    }
    /// Notes how large the picture is.
    fn read(&mut self) {
        if self.grid {
            self.of = if self.shown().len() == 2 { (32, 9) } else { (16, 9) };
            return;
        }
        let p = self.screen.pic.lock().unwrap();
        self.of = (p.w, p.h);
    }
}

/// How high a picture of this shape is at some width. Without one it is 16 by 9.
fn tall(w: i32, of: (usize, usize)) -> i32 {
    let (a, b) = if of.0 == 0 || of.1 == 0 { (16, 9) } else { (of.0 as i64, of.1 as i64) };
    ((w as i64 * b / a) as i32).max(1)
}

/// How wide it is at some height.
fn broad(h: i32, of: (usize, usize)) -> i32 {
    if of.0 == 0 || of.1 == 0 {
        return h * 16 / 9;
    }
    tall(h, (of.1, of.0))
}

// ---- drawing ----

/// Which pixels of a row or column make up each new one, and how much of 256 each
/// of them counts. Shrinking takes all of them in, so that small text survives.
struct Mix {
    from: Vec<(usize, usize, usize)>,
    part: Vec<u32>,
    /// It doesn't get smaller, or keeps its size.
    grows: bool,
    same: bool,
    half: bool,
}

impl Mix {
    /// For the new pixels `a..b` of `len`, from `own` old ones.
    fn new(a: i32, b: i32, len: i32, own: usize) -> Mix {
        let (from, part) = (Vec::with_capacity((b - a) as usize), Vec::new());
        let mut m =
            Mix { from, part, grows: own as i32 <= len, same: own as i32 == len, half: own == 2 * len as usize };
        let (len, last) = (len as f64, own - 1);
        let step = own as f64 / len;
        for i in a..b {
            let at = m.part.len();
            let first;
            if step <= 1.0 {
                let p = ((i as f64 + 0.5) * step - 0.5).clamp(0.0, last as f64);
                first = p as usize;
                let t = ((p - first as f64) * 256.0) as u32;
                m.part.push(256 - t);
                if t > 0 {
                    m.part.push(t);
                }
            } else {
                let (lo, hi) = (i as f64 * step, ((i + 1) as f64 * step).min(own as f64));
                first = (lo as usize).min(last);
                let mut left = 256;
                let end = (hi.ceil() as usize).clamp(first + 1, own);
                for p in first..end {
                    let share = (hi.min((p + 1) as f64) - lo.max(p as f64)).max(0.0) / step;
                    let part = if p + 1 == end { left } else { ((share * 256.0) as u32).min(left) };
                    m.part.push(part);
                    left -= part;
                }
            }
            m.from.push((first, at, m.part.len()));
        }
        m
    }
}

/// Room for the rows of a plane on their way.
#[derive(Default)]
struct Rows {
    sum: Vec<u32>,
    out: Vec<i32>,
    /// The last rows of the picture at their new width, and which they are. When a
    /// picture grows, each is needed several times.
    wide: [(Option<usize>, Vec<u32>); 2],
}

/// One row of the picture at its new width, in 1/256.
#[inline(always)]
fn widen(to: &mut Vec<u32>, row: &[u8], across: &Mix) {
    to.clear();
    if across.same {
        let first = across.from[0].0;
        return to.extend(row[first..][..across.from.len()].iter().map(|p| *p as u32 * 256));
    }
    to.extend(across.from.iter().map(|&(first, a, b)| {
        let more = if b - a == 2 { row[first + 1] as u32 * across.part[a + 1] } else { 0 };
        row[first] as u32 * across.part[a] + more
    }));
}

/// Makes row `y` of a plane that is `w` wide.
#[inline(always)]
fn plane(r: &mut Rows, data: &[u8], w: usize, y: usize, down: &Mix, across: &Mix) {
    let (first, a, b) = down.from[y];
    let parts = down.part[a..b].iter().enumerate().map(|(i, k)| (first + i, k));
    r.sum.clear();
    r.out.clear();
    // At half size, each pixel is exactly four samples of brightness and one of each colour.
    if across.same && down.same {
        let start = first * w + across.from[0].0;
        return r.out.extend(data[start..][..across.from.len()].iter().map(|&v| v as i32));
    }
    if across.half && down.half {
        let start = first * w + across.from[0].0;
        let row = |at: usize| data[at..][..2 * across.from.len()].as_chunks::<2>().0.iter();
        return r.out.extend(
            row(start).zip(row(start + w)).map(|(a, b)| (a[0] as i32 + a[1] as i32 + b[0] as i32 + b[1] as i32) >> 2),
        );
    }
    if across.grows {
        r.sum.resize(across.from.len(), 0);
        for (i, k) in parts {
            let (is, row) = &mut r.wide[i % 2];
            if *is != Some(i) {
                *is = Some(i);
                widen(row, &data[i * w..][..w], across);
            }
            r.sum.iter_mut().zip(row).for_each(|(s, p)| *s += *p * k);
        }
        return r.out.extend(r.sum.iter().map(|v| (v >> 16) as i32));
    }
    r.sum.resize(w, 0);
    for (i, k) in parts {
        let row = &data[i * w..][..w];
        r.sum.iter_mut().zip(row).for_each(|(s, p)| *s += *p as u32 * k);
    }
    r.out.extend(across.from.iter().map(|&(first, a, b)| {
        let parts = &across.part[a..b];
        let v: u32 = r.sum[first..first + parts.len()].iter().zip(parts).map(|(s, k)| s * k).sum();
        (v >> 16) as i32
    }));
}

#[inline(always)]
fn paint(to: &mut [u32], rows: &[Rows; 3], full: bool) {
    // BT.601, as browsers send screens, in 1/256.
    let (black, light, rv, gu, gv, bu) = if full { (0, 256, 359, 88, 183, 454) } else { (16, 298, 409, 100, 208, 516) };
    let [y, u, v] = rows.each_ref().map(|r| &r.out);
    for (((to, y), u), v) in to.iter_mut().zip(y).zip(u).zip(v) {
        let (l, u, v) = ((y - black) * light + 128, u - 128, v - 128);
        let r = ((l + rv * v) >> 8).clamp(0, 255) as u32;
        let g = ((l - gu * u - gv * v) >> 8).clamp(0, 255) as u32;
        let b = ((l + bu * u) >> 8).clamp(0, 255) as u32;
        *to = r << 16 | g << 8 | b;
    }
}

#[inline(always)]
fn draw(cv: &mut Canvas, c: Rect, p: &Picture, mix: &[Mix; 4]) {
    let mut rows = <[Rows; 3]>::default();
    let half = p.w.div_ceil(2);
    for y in 0..c.h as usize {
        for (i, data) in p.planes.iter().enumerate() {
            let (w, n) = if i == 0 { (p.w, 0) } else { (half, 2) };
            plane(&mut rows[i], data, w, y, &mix[n], &mix[n + 1]);
        }
        let at = ((c.y + y as i32) * cv.w + c.x) as usize;
        paint(&mut cv.buf[at..at + c.w as usize], &rows, p.full);
    }
}

/// The same, made for processors with wider registers.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn draw_wide(cv: &mut Canvas, c: Rect, p: &Picture, mix: &[Mix; 4]) {
    draw(cv, c, p, mix);
}

impl Canvas<'_> {
    /// Draws a picture of a screen at any size.
    pub fn video(&mut self, dst: Rect, p: &Picture) {
        let c = self.clip.intersect(&dst);
        let (hw, hh) = (p.w.div_ceil(2), p.h.div_ceil(2));
        let whole = p.planes[0].len() == p.w * p.h && p.planes[1..].iter().all(|d| d.len() == hw * hh);
        if c.empty() || p.w == 0 || p.h == 0 || !whole {
            return;
        }
        let down = |own| Mix::new(c.y - dst.y, c.bottom() - dst.y, dst.h, own);
        let across = |own| Mix::new(c.x - dst.x, c.right() - dst.x, dst.w, own);
        let mix = [down(p.h), across(p.w), down(hh), across(hw)];
        #[cfg(target_arch = "x86_64")]
        if is_x86_feature_detected!("avx2") {
            // SAFETY: this processor has what it was made for.
            return unsafe { draw_wide(self, c, p, &mix) };
        }
        draw(self, c, p, &mix);
    }
}

impl Picture {
    /// For tests: bars of colour, with thin lines on them.
    pub fn sample(w: usize, h: usize) -> Picture {
        let (hw, hh) = (w.div_ceil(2), h.div_ceil(2));
        let y =
            (0..w * h).map(|i| if (i / w).is_multiple_of(8) { 235 } else { 60 + (i % w * 120 / w) as u8 }).collect();
        let u = (0..hw * hh).map(|i| (60 + i % hw * 8 / hw * 18) as u8).collect();
        let v = (0..hw * hh).map(|i| (200 - i % hw * 8 / hw * 16) as u8).collect();
        Picture { w, h, planes: [y, u, v], full: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, yuv: [u8; 3], full: bool) -> Picture {
        let n = w.div_ceil(2) * h.div_ceil(2);
        Picture { w, h, planes: [vec![yuv[0]; w * h], vec![yuv[1]; n], vec![yuv[2]; n]], full }
    }

    #[test]
    fn one_to_one_and_two_to_one_need_no_intermediate_rows() {
        let data: Vec<u8> = (0..60).map(|i| (i * 73 + 19) as u8).collect();
        for step in [1, 2] {
            let down = Mix::new(1, 3, 6 / step, 6);
            let across = Mix::new(1, 5, 10 / step, 10);
            let mut rows = Rows::default();
            for y in 0..2 {
                plane(&mut rows, &data, 10, y, &down, &across);
                let mut want = vec![];
                for x in 1..5 {
                    let mut sum = 0;
                    for dy in 0..step {
                        for dx in 0..step {
                            let at = ((y as i32 + 1) * step + dy) * 10 + x * step + dx;
                            sum += data[at as usize] as i32;
                        }
                    }
                    want.push(sum / (step * step));
                }
                assert_eq!(rows.out, want);
                assert!(rows.sum.is_empty() && rows.wide.iter().all(|(_, row)| row.is_empty()));
            }
        }
    }

    #[test]
    fn colours_come_out_right_at_every_size() {
        for (yuv, full, rgb) in [
            ([16, 128, 128], false, 0x000000),
            ([235, 128, 128], false, 0xffffff),
            ([82, 90, 240], false, 0xff0000),
            ([145, 54, 34], false, 0x00ff00),
            ([41, 240, 110], false, 0x0000ff),
            ([255, 128, 128], true, 0xffffff),
            ([0, 128, 128], true, 0x000000),
        ] {
            for (w, h) in [(64, 36), (33, 17), (200, 113), (1, 1), (7, 90)] {
                let mut buf = vec![0u32; (w * h) as usize];
                let clip = Rect::new(0, 0, w, h);
                Canvas { buf: &mut buf, w, clip }.video(clip, &flat(65, 35, yuv, full));
                for p in buf {
                    for s in [16, 8, 0] {
                        let (a, b) = ((p >> s & 255) as i32, rgb >> s & 255);
                        assert!((a - b).abs() <= 3, "{yuv:?} at {w}x{h}: {p:06x} is not {rgb:06x}");
                    }
                }
            }
        }
    }

    #[test]
    fn a_part_is_the_same_as_in_the_whole() {
        let p = Picture::sample(321, 200);
        // Smaller, larger, and as it is.
        for (w, h) in [(150, 90), (700, 437), (321, 200)] {
            let dst = Rect::new(-5, 3, w, h);
            let draw = |clip: Rect| {
                let mut buf = vec![7u32; 160 * 100];
                Canvas { buf: &mut buf, w: 160, clip }.video(dst, &p);
                buf
            };
            let (all, some) = (draw(Rect::new(0, 0, 160, 100)), draw(Rect::new(20, 30, 50, 20)));
            for y in 0..100 {
                for x in 0..160 {
                    let i = y * 160 + x;
                    let inside = (20..70).contains(&x) && (30..50).contains(&y);
                    assert_eq!(some[i], if inside { all[i] } else { 7 }, "{x} {y}");
                }
            }
        }
    }

    #[test]
    fn a_picture_that_is_cut_short_is_not_drawn() {
        let mut p = flat(64, 36, [235, 128, 128], false);
        p.planes[2].pop();
        let mut buf = vec![0u32; 100];
        Canvas { buf: &mut buf, w: 10, clip: Rect::new(0, 0, 10, 10) }.video(Rect::new(0, 0, 10, 10), &p);
        assert!(buf.iter().all(|p| *p == 0));
    }
}
