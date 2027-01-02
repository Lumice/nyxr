//! Watching someone's screen: where it is shown, and drawing it at the size there
//! is room for. How it gets here is in voice/.

mod graph;
mod overview;
mod people;
mod popout;
mod several;
mod shots;
mod tones;
mod upload;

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

pub use graph::Graph;
pub use overview::{Choice, Overview};
pub use shots::{Glimpse, Shot};
pub use tones::Tones;
pub use upload::{Going, Say, Sent};

/// How high the bar over the picture is.
const BAR: f32 = 30.0;
/// What is between two boxes.
const GAP: f32 = 6.0;
/// Two clicks that are closer together count as a double click.
const TWICE: Duration = Duration::from_millis(350);
/// Around pictures in their own window.
const NIGHT: u32 = 0xff08080a;

/// The screen on show.
pub struct Watch {
    pub screen: Arc<Screen>,
    /// The chosen picture and, in grid mode, all of them. Screens come first, but in the
    /// overview they are beside their owners.
    pub tiles: Vec<Arc<Screen>>,
    /// Only shared screens that were asked for. Cameras don't join by themselves.
    streams: bool,
    grid: bool,
    pub everyone: bool,
    page: usize,
    /// How many there is room for at once.
    per: usize,
    /// The room changed which of them are in sight, and Fluxer doesn't know yet.
    turned: bool,
    visible: Vec<(Arc<Screen>, u8)>,
    painted: bool,
    cells: Vec<Rect>,
    pub changed: Option<Instant>,
    /// It has the whole window.
    full: bool,
    pop: Option<Box<popout::Pop>>,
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
    /// When a single click on the enlarged picture leads back to all of them.
    back: Option<Instant>,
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
    // This runs for every picture. With `mid` taken from the whole pixels below,
    // the view would creep a little further each time.
    let half = room as f32 / 2.0 / size as f32;
    let mid = mid.max(half).min(1.0 - half);
    let x = (at as f32 + room as f32 / 2.0 - mid * size as f32).round() as i32;
    (x.clamp(at + room - size, at), mid)
}

/// Fluxer's name for someone's screen.
pub(crate) fn key(guild: Id, chan: Id, conn: &str) -> String {
    let guild = if guild == 0 { "dm".into() } else { guild.to_string() };
    format!("{guild}:{chan}:{conn}")
}

impl App {
    /// What to tell Fluxer about whose screens we watch.
    pub fn watch_keys(&self) -> Value {
        let shown = self.watch.as_ref().map_or(&[][..], |w| w.shown());
        // Fluxer drops all of it when one of them has ended.
        let live = shown.iter().filter(|t| !t.camera).filter_map(|t| self.d.voices.get(&t.conn));
        let keys = live.filter(|v| v.self_stream).map(|v| key(v.guild_id, v.channel_id, &v.connection_id));
        json!(keys.collect::<Vec<_>>())
    }

    /// Shows the screen of someone in our call.
    pub fn watch(&mut self, conn: &str) {
        // Asked for from a profile, which would lie over it.
        if matches!(self.popup, Some(crate::app::Popup::Profile(_))) {
            self.popup = None;
        }
        if self.watch.as_ref().is_some_and(|w| w.everyone || w.screens() > 1) {
            return self.watch_too(conn);
        }
        if self.watch.as_ref().is_some_and(|w| !w.screen.camera && w.screen.conn == conn && !w.grid) {
            return;
        }
        let Some(screen) = self.screen_of(conn) else { return };
        let mut tiles = vec![screen.clone()];
        if let Some(w) = &self.watch {
            tiles.extend(w.tiles.iter().filter(|t| t.camera).cloned());
        }
        let everyone = self.watch.as_ref().is_some_and(|w| w.everyone);
        self.open_video(screen, tiles, false, everyone);
        self.toast = None;
    }

    fn open_video(&mut self, screen: Arc<Screen>, tiles: Vec<Arc<Screen>>, grid: bool, everyone: bool) {
        let mut pop = None;
        if let Some(old) = self.watch.take() {
            pop = old.pop;
            for (tile, _) in old.visible {
                tile.hide();
            }
        }
        self.watch = Some(Watch {
            screen,
            streams: !tiles.iter().any(|t| t.camera),
            tiles,
            grid,
            everyone,
            page: 0,
            per: 9,
            turned: false,
            visible: vec![],
            painted: false,
            cells: vec![],
            changed: None,
            full: self.touch.on && self.whole().0 > self.whole().1,
            pop,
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
            back: None,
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
            w.streams = false;
            w.tiles = tiles;
            let page = w.tiles.iter().position(|t| Arc::ptr_eq(t, &w.screen)).unwrap_or(0) / w.per;
            self.camera_page(page);
        } else {
            self.open_video(tiles[0].clone(), tiles, true, everyone);
        }
    }

    fn camera_tiles(&self, everyone: bool) -> Vec<Arc<Screen>> {
        if everyone {
            return self.overview_tiles();
        }
        let Some(c) = &self.voice.call else { return vec![] };
        let old = self.watch.as_ref().map_or(&[][..], |w| w.tiles.as_slice());
        let mut tiles = self.screen_tiles();
        tiles.extend(c.preview.clone());
        for v in self.d.in_voice(c.chan).into_iter().filter(|v| v.self_video && v.connection_id != c.conn) {
            let existing =
                old.iter().find(|t| t.camera && !t.portrait && t.conn == v.connection_id && t.user == v.user_id);
            tiles.push(existing.cloned().unwrap_or_else(|| Screen::camera(&v.connection_id, v.user_id)));
        }
        tiles
    }

    pub fn camera_page(&mut self, page: usize) {
        let Some(w) = &mut self.watch else { return };
        w.page = page.min((w.tiles.len() - 1) / w.per);
        w.grid = true;
        w.screen = w.tiles[w.page * w.per].clone();
        self.video_changed();
    }

    pub fn select_tile(&mut self, i: usize) {
        let Some(w) = &mut self.watch else { return };
        let Some(tile) = w.tiles.get(i) else { return };
        w.screen = tile.clone();
        w.grid = false;
        self.video_changed();
        // A second click right after this one fills the window with it.
        if let Some(w) = &mut self.watch {
            match &mut w.pop {
                Some(p) => p.pressed_once(),
                None => w.pressed = Some(Instant::now()),
            }
        }
    }

    /// For the tests: whether every box shows or one is large, and whether that fills the window.
    pub(crate) fn boxes_words(&self) -> String {
        let Some(w) = &self.watch else { return "none".into() };
        format!("{}{}", if w.grid { "all" } else { "one" }, if w.full { ", whole window" } else { "" })
    }

    /// The same: the machine was this much too slow for a double click.
    pub(crate) fn boxes_late(&mut self, by: Duration) {
        if let Some(t) = self.watch.as_mut().and_then(|w| w.pressed.as_mut()) {
            *t += by;
        }
    }

    /// Whether a click on the enlarged picture leads back to all of them.
    fn goes_back(w: &Watch) -> bool {
        !w.grid && w.zoom <= 1. && (w.everyone || w.tiles.len() > 1)
    }

    /// Goes back once it is clear that no second click follows.
    fn back_soon(&mut self) {
        if let Some(w) = self.watch.as_mut().filter(|w| App::goes_back(w)) {
            w.back = Some(Instant::now() + TWICE);
        }
    }

    pub fn back_wake(&self) -> Option<Instant> {
        self.watch.as_ref()?.back
    }

    pub fn back_tick(&mut self, now: Instant) {
        let Some(w) = self.watch.as_mut().filter(|w| w.back.is_some_and(|t| t <= now)) else { return };
        w.back = None;
        if App::goes_back(w) {
            self.watch_grid();
        }
    }

    fn video_changed(&mut self) {
        let moves = self.moves();
        if let Some(w) = &mut self.watch {
            (w.zoom, w.mid, w.grip, w.pressed, w.back) = (1., (0.5, 0.5), None, None, None);
            if let Some(p) = &mut w.pop {
                p.reset();
            } else if moves && w.tiles.len() > 1 {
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
            self.translate_shown(Default::default());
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
        self.voice.tones = Default::default();
        if let Some(s) = self.sound() {
            s.watch(vec![]);
        }
        self.tell_voice();
        self.all();
    }

    /// Ends it when the screen is no longer shared, or we are no longer there.
    pub fn check_watch(&mut self) {
        let Some(w) = &self.watch else { return };
        // An individual share in its own window ends with the share, even
        // when there are still cameras to go back to in the call.
        if !w.grid && !w.everyone && !w.screen.camera && w.screens() < 2 && (w.pop.is_some() || w.streams) {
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
        let tiles = if w.streams { self.screen_tiles() } else { self.camera_tiles(w.everyone) };
        if tiles.is_empty() {
            return self.stop_watching();
        }
        if tiles.len() == w.tiles.len() && tiles.iter().zip(&w.tiles).all(|(a, b)| Arc::ptr_eq(a, b)) {
            return;
        }
        self.watch.as_mut().unwrap().tiles = tiles;
        self.tiles_changed();
    }

    /// Larger or smaller. Says whether there was anything to change.
    pub fn watch_size(&mut self, full: bool) -> bool {
        let Some(w) = self.watch.as_mut().filter(|w| w.pop.is_none() && w.full != full) else { return false };
        (w.full, w.zoom, w.grip) = (full, 1.0, None);
        self.all();
        true
    }

    /// Lets it float over the chat, or puts it back above it.
    pub fn watch_float(&mut self, on: bool) {
        self.popup = None;
        let (size, pad) = (self.size, self.px(16.0));
        let (wide, top) = (self.px(440.0).min(size.0 - 2 * pad), self.px(64.0));
        if let Some(w) = self.watch.as_mut().filter(|w| w.pop.is_none()) {
            (w.full, w.zoom) = (false, 1.0);
            self.floats = on.then_some(Float { x: size.0 - wide - pad, y: top, w: wide });
        }
        self.all();
    }

    pub(crate) fn over_video(&self, (x, y): (i32, i32)) -> bool {
        self.popup.is_none()
            && self.watch.as_ref().is_some_and(|w| !w.grid && !w.screen.portrait && w.area.contains(x, y))
    }

    pub(crate) fn can_pan_video(&self, at: (i32, i32)) -> bool {
        self.over_video(at) && self.watch.as_ref().is_some_and(|w| w.zoom > 1.)
    }

    pub(crate) fn pinch_video(&mut self, k: f32, (x, y): (i32, i32)) {
        if let Some(w) = &mut self.watch {
            w.grip = None;
            w.pressed = None;
            w.back = None;
            w.enlarge(x, y, k);
            self.all();
        }
    }

    pub fn watch_fit(&mut self) {
        if let Some(w) = &mut self.watch {
            w.zoom = 1.0;
        }
        self.all();
    }

    fn watch_floats(&self) -> bool {
        self.floats.is_some() && self.watch.as_ref().is_some_and(|w| w.pop.is_none() && !w.full)
    }

    // ---- the mouse ----

    /// Where the pointer is on it: sides that can be pulled, the picture, the bar.
    fn watch_at(&self) -> Option<Hold> {
        let (x, y) = self.mouse;
        let w = self.watch.as_ref().filter(|w| w.pop.is_none() && self.popup.is_none())?;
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
        if self.touch.on {
            return None;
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
        let button = self.hit(x, y).is_some_and(|h| {
            matches!(h.act, Act::Tile(_) | Act::WatchToo(_)) || h.alt.is_none() && !matches!(h.act, Act::Block)
        });
        if button && matches!(hold, Hold::Move(..)) {
            return false;
        }
        if let Some(w) = &mut self.watch {
            w.back = None;
            w.grip = Some(Grip { hold, at: (x, y), last: (x, y), moves: false });
        }
        true
    }

    /// The pointer moved. Says whether it has hold of the screen.
    pub fn watch_pull(&mut self) -> bool {
        let ((x, y), far, bar) = (self.mouse, self.px(5.0), self.px(if self.touch.on { 48. } else { BAR }));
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
        // Twice fills the window, or ends that. Once leads back to the others.
        let twice = w.pressed.take().is_some_and(|t| t.elapsed() < TWICE);
        let picture = w.area.contains(g.at.0, g.at.1);
        if !g.moves && matches!(g.hold, Hold::Move(..) | Hold::Pan) {
            if twice {
                let full = !w.full;
                self.watch_size(full);
            } else {
                w.pressed = Some(Instant::now());
                if picture {
                    self.back_soon();
                }
            }
        }
        self.all();
        true
    }

    /// Enlarges the picture around the pointer. Says whether it was there.
    pub fn watch_wheel(&mut self, dy: f32) -> bool {
        let ((x, y), k) = (self.mouse, 1.25f32.powf(dy / (60.0 * self.scale)));
        let Some(w) = self.watch.as_mut().filter(|w| w.pop.is_none() && w.area.contains(x, y)) else { return false };
        if w.grid || w.screen.portrait {
            return true;
        }
        w.enlarge(x, y, k);
        self.all();
        true
    }

    // ---- drawing ----

    pub fn watch_fills(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.full)
    }

    /// There is another picture, or something else about it changed.
    pub fn watch_news(&mut self) {
        let Some(w) = &mut self.watch else { return };
        if let Some(mut p) = w.pop.take() {
            if w.grid {
                for (s, r) in w.shown().iter().zip(&w.cells) {
                    if !s.portrait && (s.rated() || s.fresh() || s.state() != State::Playing) {
                        p.dirty = p.dirty.union(r);
                    }
                }
                if w.cells.is_empty() {
                    p.all = true;
                }
            } else {
                let pic = w.screen.frame();
                // Its rate is in the bar on top, which comes and goes.
                let same = w.of == (pic.w, pic.h) && !w.screen.rated();
                if w.screen.state() == State::Playing && same && !w.area.empty() {
                    p.dirty = p.dirty.union(&w.area);
                } else {
                    p.all = true;
                }
            }
            w.pop = Some(p);
            return;
        }
        if w.grid {
            // A new frame should cost only its own tile.
            for (s, r) in w.shown().to_vec().iter().zip(&w.cells) {
                if !s.portrait && (s.rated() || s.fresh() || s.state() != State::Playing) {
                    self.dirty = self.dirty.union(r);
                }
            }
            return;
        }
        if w.screen.rated() {
            self.dirty = self
                .dirty
                .union(&Rect { h: (if self.touch.on { 48. } else { BAR } * self.scale).ceil() as i32, ..w.all });
        }
        let p = w.screen.frame();
        if w.screen.state() == State::Playing && w.of == (p.w, p.h) {
            self.dirty = self.dirty.union(&w.area);
        } else {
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
            ("Open in its own window".into(), Act::WatchPop(true)),
            ("Stop watching".into(), Act::StopWatching),
        ];
        if self.touch.on {
            items.retain(|(_, act)| !matches!(act, Act::WatchFloat(_) | Act::WatchPop(_)));
        }
        if let Some(screen) = w.heard() {
            items.splice(..0, self.stream_controls(screen.user));
        }
        if !w.grid && w.tiles.iter().any(|t| t.camera) {
            items.insert(
                0,
                if w.everyone {
                    ("Back to the overview".into(), Act::CallGrid)
                } else {
                    ("Watch cameras".into(), Act::Cameras)
                },
            );
        } else if !w.grid && w.tiles.len() > 1 {
            items.insert(0, ("Show all streams".into(), Act::WatchGrid));
        }
        if self.may_choose(Some(w)) {
            items.insert(0, ("Choose streams".into(), Act::ChooseStreams));
        }
        if w.everyone {
            items.insert(0, ("Change the overview".into(), Act::OverviewMenu));
        }
        items
    }

    /// Draws the screen at the top of `room` and says how much of its height that took.
    pub fn watch_view(&mut self, cv: &mut Canvas, room: Rect) -> i32 {
        let floats = self.watch_floats();
        let Some(mut w) = self.watch.take() else { return 0 };
        if w.pop.is_some() {
            let height = self.away_bar(cv, room, &w);
            self.watch = Some(w);
            return height;
        }
        w.dock = if w.full { w.dock } else { room };
        if floats {
            self.watch = Some(w);
            return 0;
        }
        let bar = self.px(if self.touch.on { 48. } else { BAR });
        // In the chat it leaves room for what is written.
        let most = if w.full { room.h } else { ((room.h as f32 * w.share) as i32).max(self.px(60.0) + bar) };
        self.watch_fit_tiles(&mut w, (room.w, most - bar));
        w.read();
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
        if let Some(w) = self.watch.as_mut().filter(|w| w.pop.is_none()) {
            w.painted = false;
        }
        self.cover = Rect::default();
        if !self.watch_floats() {
            return;
        }
        let (size, bar) = (self.size, self.px(if self.touch.on { 48. } else { BAR }));
        let (Some(mut w), Some(mut f)) = (self.watch.take(), self.floats) else { return };
        self.watch_fit_tiles(&mut w, (f.w, f.w * 9 / 16));
        w.read();
        // The window may have become smaller.
        f.w = f.w.min(size.0);
        let h = bar + tall(f.w, w.of);
        f.x = f.x.clamp(0, (size.0 - f.w).max(0));
        f.y = f.y.clamp(0, (size.1 - h.min(size.1)).max(0));
        w.all = Rect::new(f.x, f.y, f.w, h);
        self.cover = w.all;
        (self.watch, self.floats) = (Some(w), Some(f));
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
        let bar = self.px(if self.touch.on { 48. } else { BAR });
        w.all = all;
        let room = Rect { y: all.y + bar, h: (all.h - bar).max(1), ..all };
        cv.fill(Rect { h: bar, ..all }, c.sidebar);
        self.watch_picture(cv, w, room);
        self.watch_bar(cv, w, Rect { h: bar, ..all });
    }

    fn watch_bar(&mut self, cv: &mut Canvas, w: &Watch, all: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let bar = all.h;
        let mid = all.y + bar / 2;
        let mut right = all.right() - self.px(8.0);
        // The bar and the picture can be dragged; the buttons lie on top.
        self.hits.push(Hit { r: Rect { h: bar, ..all }, act: Act::Row, alt: Some(Act::WatchMenu) });
        if !w.grid && w.pop.is_none() {
            self.hits.push(Hit { r: w.area, act: Act::WatchFull(!w.full), alt: Some(Act::WatchMenu) });
        }
        let full = w.pop.as_ref().map_or(w.full, |p| p.full);
        let mut signs = vec![
            (Sign::Stop, Act::StopWatching),
            (if full { Sign::Smaller } else { Sign::Larger }, Act::WatchFull(!full)),
        ];
        if self.touch.on {
            signs.push((Sign::More, Act::WatchMenu));
        } else {
            signs.push((if w.pop.is_some() { Sign::BringBack } else { Sign::PopOut }, Act::WatchPop(w.pop.is_none())));
            if !w.full && w.pop.is_none() {
                let up = self.floats.is_some();
                signs.push((if up { Sign::Dock } else { Sign::Float }, Act::WatchFloat(!up)));
            }
            if !w.grid && w.tiles.iter().any(|t| t.camera) {
                signs.push(self.grid_act(w.everyone));
            } else if !w.grid && w.tiles.len() > 1 {
                signs.push((Sign::Streams, Act::WatchGrid));
            }
            if self.may_choose(Some(w)) {
                signs.push((Sign::ChooseStreams, Act::ChooseStreams));
            }
            if w.everyone && w.grid {
                signs.push((Sign::Overview, Act::OverviewMenu));
            }
        }
        let x = all.x + self.px(EDGE);
        let left = x + if w.grid && w.tiles.len() > w.per { self.px(88.) } else { 0 };
        let audio = w.heard();
        let reserve = if audio.is_some() { self.px(48.) + self.tw("200%", Face::Small) } else { 0 };
        let compact =
            !self.cfg.icons && signs.iter().map(|(s, _)| self.sign_w(*s)).sum::<i32>() + reserve > right - left;
        for (s, act) in signs {
            let sw = if self.touch.on {
                bar
            } else if compact {
                self.px(30.)
            } else {
                self.sign_w(s)
            };
            right -= sw;
            let h = if self.touch.on { bar } else { self.px(26.) };
            let r = Rect::new(right, mid - h / 2, sw, h);
            let col = if self.hot(&r) { c.bright } else { c.muted };
            if self.touch.on {
                self.drawing(cv, s, r, self.px(22.), col);
            } else if compact {
                self.drawing(cv, s, r, self.px(18.), col);
            } else {
                self.sign(cv, s, r, Face::Small, col);
            }
            self.on(r, act);
        }
        if let Some(screen) = audio {
            let u = screen.user | SCREEN;
            let v = self.volume(u);
            let sign = if v == 0 { Sign::UnmuteStream } else { Sign::MuteStream };
            let sw = if self.touch.on {
                bar
            } else if compact {
                self.px(30.)
            } else {
                self.sign_w(sign)
            };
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
                if self.touch.on {
                    self.drawing(cv, sign, r, self.px(22.), col);
                } else if compact {
                    self.drawing(cv, sign, r, self.px(18.), col);
                } else {
                    self.sign(cv, sign, r, Face::Small, col);
                }
                self.on(r, Act::LocalMute(u));
            }
        }
        if let Some(s) = w.screen.quality().filter(|_| !w.grid) {
            // Whose screen it is comes first.
            let sw = self.tw(&s, Face::Small) + self.px(16.);
            if right - left >= sw + self.px(88.) {
                right -= sw;
                self.centre(cv, &s, Rect::new(right, all.y, sw, bar), Face::Small, c.muted);
            }
        }
        if w.zoom > 1.0 && right - left >= self.px(62.) {
            let s = format!("{}%", (w.zoom * 100.0).round() as i32);
            let sw = self.tw(&s, Face::Small) + self.px(16.0);
            right -= sw;
            let r = Rect::new(right, mid - self.px(13.0), sw, self.px(26.0));
            let col = if self.hot(&r) { c.bright } else { c.accent };
            self.centre(cv, &s, r, Face::Small, col);
            self.on(r, Act::WatchFit);
        }
        if w.grid {
            if w.tiles.len() > w.per {
                let pages = w.tiles.len().div_ceil(w.per);
                let label = format!("{} / {}  ›", w.page + 1, pages);
                self.button(
                    cv,
                    Rect::new(x, all.y + self.px(2.), self.px(88.), bar - self.px(4.)),
                    &label,
                    Act::PageOfCameras((w.page + 1) % pages),
                    false,
                );
            }
            return;
        }
        let title = self.video_name(w);
        self.txt(cv, &title, x, mid, right - x, Face::Small, c.muted);
    }

    fn watch_picture(&mut self, cv: &mut Canvas, w: &mut Watch, room: Rect) {
        let t = self.theme.clone();
        let c = &t.colors;
        let state = w.screen.state();
        // As large as fits, and then as much larger as was asked for.
        let high = tall(room.w, w.of).min(room.h).max(1);
        let wide = if tall(room.w, w.of) <= room.h { room.w } else { broad(high, w.of).min(room.w) };
        let (pw, ph) = ((wide as f32 * w.zoom) as i32, (high as f32 * w.zoom) as i32);
        let (x, mx) = place(room.x, room.w, pw, w.mid.0);
        let (y, my) = place(room.y, room.h, ph, w.mid.1);
        (w.pic, w.mid) = (Rect::new(x, y, pw, ph), (mx, my));
        w.area = room.intersect(&w.pic);

        let bg = if w.pop.is_some() { NIGHT } else { c.sidebar };
        if w.grid {
            w.area = room;
            cv.fill(room, bg);
            self.draw_tiles(cv, w, room);
            return;
        }
        // The scaler overwrites every pixel in the picture. Only clear
        // the letterbox on the usual path, especially at full screen.
        if w.screen.portrait || state != State::Playing {
            cv.fill(room, bg);
        } else {
            fill_around(cv, room, w.area, bg);
        }
        if w.screen.portrait {
            self.graph_start(w);
            self.tones_ready(w.pop.is_some());
            w.area = room;
            self.person_tile(cv, room, &w.screen, w.pop.is_some());
            self.tile_fade(cv, w);
            return;
        }
        if state == State::Playing && cv.visible(&w.area) {
            let old = cv.push_clip(w.area);
            let p = w.screen.frame();
            cv.video(w.pic, &p);
            cv.clip = old;
            self.tile_fade(cv, w);
            if w.screen.drawn() {
                if let Some(s) = self.sound() {
                    s.seen();
                }
            }
        }
        if w.everyone && w.screen.camera && w.pop.is_none() {
            self.person_tile(cv, room, &w.screen, w.pop.is_some());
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
            let r = Rect { x: room.x, w: room.w, ..w.area };
            let col = if w.pop.is_some() && !t.dark() { 0xffdddddd } else { c.muted };
            self.centre(cv, s, r.inset(self.px(10.0)), Face::Ui, col);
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
        if self.watch.as_mut().is_some_and(|w| std::mem::take(&mut w.turned)) {
            self.tell_voice();
        }
        let Some(w) = &mut self.watch else { return };
        let separate = w.pop.is_some();
        let hidden = w.pop.as_ref().map_or(self.voice.hidden, |p| p.hidden);
        // Keep the current subscription through a move between windows.
        if separate && !hidden && !w.painted {
            return;
        }
        let window = if separate { w.all } else { Rect::new(0, 0, self.size.0, self.size.1) };
        let covered = if !separate && self.popup.is_some() { self.motion.panel } else { Rect::default() };
        let visible = || {
            w.shown().iter().enumerate().filter_map(|(i, t)| {
                let area = if w.grid { w.cells.get(i).copied().unwrap_or_default() } else { w.area };
                let r = area.intersect(&window);
                if t.portrait || hidden || !w.painted || r.empty() || r.intersect(&covered) == r {
                    return None;
                }
                let size = if w.grid { area } else { w.pic };
                let quality = if !separate && !t.camera && !(w.grid && (w.everyone || w.screens() > 1)) {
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
}

impl Watch {
    fn enlarge(&mut self, x: i32, y: i32, k: f32) {
        let to = (self.zoom * k).clamp(1.0, MOST);
        // Back to all of it, without a rest that can't be seen.
        let to = if to < 1.05 { 1.0 } else { to };
        let k = to / self.zoom;
        let keep = |p: i32, at: i32, size: i32, room: i32, start: i32| {
            // What is under the pointer stays there.
            let part = (p - at) as f32 / size.max(1) as f32;
            let size = size as f32 * k;
            (start as f32 + room as f32 / 2.0 - (p as f32 - part * size)) / size
        };
        self.mid = (
            keep(x, self.pic.x, self.pic.w, self.area.w, self.area.x),
            keep(y, self.pic.y, self.pic.h, self.area.h, self.area.y),
        );
        self.zoom = to;
    }

    fn shown(&self) -> &[Arc<Screen>] {
        if self.grid {
            &self.tiles[self.page * self.per..self.tiles.len().min((self.page + 1) * self.per)]
        } else {
            std::slice::from_ref(&self.screen)
        }
    }
    /// How many shared screens there are.
    fn screens(&self) -> usize {
        self.tiles.iter().filter(|t| !t.camera).count()
    }
    /// The one stream in sight. The bar has its volume; of several, each has a button.
    fn heard(&self) -> Option<&Arc<Screen>> {
        if self.grid && self.everyone {
            return None;
        }
        let mut screens = self.shown().iter().filter(|t| !t.camera);
        screens.next().filter(|_| screens.next().is_none())
    }
    pub fn wanted(&self) -> Vec<(Arc<Screen>, u8)> {
        self.visible.iter().filter(|(s, _)| !s.local).cloned().collect()
    }
    /// Notes how large the picture is.
    fn read(&mut self) {
        if self.grid {
            let n = self.shown().len();
            let cols = (1..).find(|c| c * c >= n).unwrap_or(1);
            self.of = (16 * cols, 9 * n.div_ceil(cols));
            return;
        }
        let p = self.screen.frame();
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

/// Fills only the strips of `outer` that lie outside `inner`.
fn fill_around(cv: &mut Canvas, outer: Rect, inner: Rect, c: crate::canvas::Color) {
    let r = outer.intersect(&inner);
    if r.empty() {
        return cv.fill(outer, c);
    }
    cv.fill(Rect { h: r.y - outer.y, ..outer }, c);
    cv.fill(Rect { y: r.bottom(), h: outer.bottom() - r.bottom(), ..outer }, c);
    cv.fill(Rect { x: outer.x, w: r.x - outer.x, ..r }, c);
    cv.fill(Rect { x: r.right(), w: outer.right() - r.right(), ..r }, c);
}

/// Which pixels of a row or column make up each new one, and how much of 256 each
/// of them counts. Shrinking takes all of them in, so that small text survives.
struct Mix {
    from: Vec<(usize, usize, usize)>,
    part: Vec<u32>,
    /// Fixed-width taps for the common cases (up to 4 taps), avoiding inner loops.
    /// Relative to `min_src` when shrinking; absolute into the row when growing.
    taps: Vec<(usize, [u32; 4])>,
    min_src: usize,
    max_src: usize,
    max_taps: usize,
    /// It doesn't get smaller, or keeps its size.
    grows: bool,
    same: bool,
    half: bool,
}

impl Mix {
    /// For the new pixels `a..b` of `len`, from `own` old ones.
    fn new(a: i32, b: i32, len: i32, own: usize) -> Mix {
        let count = (b - a).max(0) as usize;
        let (from, part) = (Vec::with_capacity(count), Vec::with_capacity(count * 2));
        let mut m = Mix {
            from,
            part,
            taps: Vec::new(),
            min_src: usize::MAX,
            max_src: 0,
            max_taps: 0,
            grows: own as i32 <= len,
            same: own as i32 == len,
            half: own == 2 * len as usize,
        };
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
            let end = m.part.len();
            let n = end - at;
            m.min_src = m.min_src.min(first);
            m.max_src = m.max_src.max(first + n);
            m.max_taps = m.max_taps.max(n);
            m.from.push((first, at, end));
        }
        if m.min_src == usize::MAX {
            m.min_src = 0;
        }
        // Pack fixed-width taps for the common scaling ratios (up to 3:1 shrink or any upscale).
        if !m.same && m.max_taps <= 4 {
            m.taps.reserve(m.from.len());
            for &(first, at, end) in &m.from {
                let mut k = [0u32; 4];
                for (slot, &w) in k.iter_mut().zip(&m.part[at..end]) {
                    *slot = w;
                }
                if m.grows {
                    // Shift the very last pixel back by one so row[f + 1] is always in bounds.
                    if own >= 2 && first + 1 == own {
                        m.taps.push((own - 2, [0, k[0], 0, 0]));
                    } else {
                        m.taps.push((first, k));
                    }
                } else {
                    m.taps.push((first - m.min_src, k));
                }
            }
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
    let len = across.from.len();
    to.resize(len, 0);
    if row.len() == 1 {
        to.fill(row[0] as u32 * 256);
        return;
    }
    for (dst, &(f, k)) in to.iter_mut().zip(&across.taps) {
        *dst = row[f] as u32 * k[0] + row[f + 1] as u32 * k[1];
    }
}

/// Makes row `y` of a plane that is `w` wide.
#[inline(always)]
fn plane(r: &mut Rows, data: &[u8], w: usize, y: usize, down: &Mix, across: &Mix) {
    let (first, a, b) = down.from[y];
    let dp = &down.part[a..b];
    let len = across.from.len();
    r.out.resize(len, 0);
    // At 1:1 or half size, no intermediate buffers are needed.
    if across.same && down.same {
        let start = first * w + across.from[0].0;
        for (dst, &v) in r.out.iter_mut().zip(&data[start..][..len]) {
            *dst = v as i32;
        }
        return;
    }
    if across.half && down.half {
        let start = first * w + across.from[0].0;
        let top = data[start..][..2 * len].as_chunks::<2>().0;
        let bot = data[start + w..][..2 * len].as_chunks::<2>().0;
        for ((dst, a), b) in r.out.iter_mut().zip(top).zip(bot) {
            *dst = (a[0] as i32 + a[1] as i32 + b[0] as i32 + b[1] as i32) >> 2;
        }
        return;
    }
    // Same width, different height: combine source rows directly without widening.
    if across.same {
        let x0 = across.from[0].0;
        match *dp {
            [_] => {
                for (dst, &v) in r.out.iter_mut().zip(&data[first * w + x0..][..len]) {
                    *dst = v as i32;
                }
            }
            [k0, k1] => {
                let r0 = &data[first * w + x0..][..len];
                let r1 = &data[(first + 1) * w + x0..][..len];
                for ((dst, &p0), &p1) in r.out.iter_mut().zip(r0).zip(r1) {
                    *dst = ((p0 as u32 * k0 + p1 as u32 * k1) >> 8) as i32;
                }
            }
            [k0, k1, k2] => {
                let r0 = &data[first * w + x0..][..len];
                let r1 = &data[(first + 1) * w + x0..][..len];
                let r2 = &data[(first + 2) * w + x0..][..len];
                for (((dst, &p0), &p1), &p2) in r.out.iter_mut().zip(r0).zip(r1).zip(r2) {
                    *dst = ((p0 as u32 * k0 + p1 as u32 * k1 + p2 as u32 * k2) >> 8) as i32;
                }
            }
            _ => {
                r.sum.resize(len, 0);
                r.sum[..len].fill(0);
                for (i, &k) in dp.iter().enumerate() {
                    let row = &data[(first + i) * w + x0..][..len];
                    for (s, &p) in r.sum[..len].iter_mut().zip(row) {
                        *s += p as u32 * k;
                    }
                }
                for (dst, &s) in r.out.iter_mut().zip(&r.sum[..len]) {
                    *dst = (s >> 8) as i32;
                }
            }
        }
        return;
    }
    if across.grows {
        match *dp {
            [_] => {
                let (is, row) = &mut r.wide[first % 2];
                if *is != Some(first) {
                    *is = Some(first);
                    widen(row, &data[first * w..][..w], across);
                }
                for (dst, &p) in r.out.iter_mut().zip(&row[..len]) {
                    *dst = (p >> 8) as i32;
                }
            }
            [k0, k1] => {
                let (s0, s1) = (first % 2, (first + 1) % 2);
                if r.wide[s0].0 != Some(first) {
                    r.wide[s0].0 = Some(first);
                    widen(&mut r.wide[s0].1, &data[first * w..][..w], across);
                }
                if r.wide[s1].0 != Some(first + 1) {
                    r.wide[s1].0 = Some(first + 1);
                    widen(&mut r.wide[s1].1, &data[(first + 1) * w..][..w], across);
                }
                let (r0, r1) = (&r.wide[s0].1[..len], &r.wide[s1].1[..len]);
                for ((dst, &p0), &p1) in r.out.iter_mut().zip(r0).zip(r1) {
                    *dst = ((p0 * k0 + p1 * k1) >> 16) as i32;
                }
            }
            _ => {
                r.sum.resize(len, 0);
                r.sum[..len].fill(0);
                for (i, &k) in dp.iter().enumerate() {
                    let row_i = first + i;
                    let (is, row) = &mut r.wide[row_i % 2];
                    if *is != Some(row_i) {
                        *is = Some(row_i);
                        widen(row, &data[row_i * w..][..w], across);
                    }
                    for (s, &p) in r.sum[..len].iter_mut().zip(&row[..len]) {
                        *s += p * k;
                    }
                }
                for (dst, &s) in r.out.iter_mut().zip(&r.sum[..len]) {
                    *dst = (s >> 16) as i32;
                }
            }
        }
        return;
    }
    // Shrinking horizontally: sum only the needed source columns, with 3 zero guards
    // so fixed-tap reads are always in bounds.
    let min_x = across.min_src;
    let span = across.max_src - min_x;
    r.sum.resize(span + 3, 0);
    r.sum[span..span + 3].fill(0);
    let sum = &mut r.sum[..span];
    match *dp {
        [k0] => {
            let r0 = &data[first * w + min_x..][..span];
            for (s, &p0) in sum.iter_mut().zip(r0) {
                *s = p0 as u32 * k0;
            }
        }
        [k0, k1] => {
            let r0 = &data[first * w + min_x..][..span];
            let r1 = &data[(first + 1) * w + min_x..][..span];
            for ((s, &p0), &p1) in sum.iter_mut().zip(r0).zip(r1) {
                *s = p0 as u32 * k0 + p1 as u32 * k1;
            }
        }
        [k0, k1, k2] => {
            let r0 = &data[first * w + min_x..][..span];
            let r1 = &data[(first + 1) * w + min_x..][..span];
            let r2 = &data[(first + 2) * w + min_x..][..span];
            for (((s, &p0), &p1), &p2) in sum.iter_mut().zip(r0).zip(r1).zip(r2) {
                *s = p0 as u32 * k0 + p1 as u32 * k1 + p2 as u32 * k2;
            }
        }
        _ => {
            sum.fill(0);
            for (i, &k) in dp.iter().enumerate() {
                let row = &data[(first + i) * w + min_x..][..span];
                for (s, &p) in sum.iter_mut().zip(row) {
                    *s += p as u32 * k;
                }
            }
        }
    }
    let sum = &r.sum[..span + 3];
    match across.max_taps {
        0..=2 => {
            for (dst, &(f, k)) in r.out.iter_mut().zip(&across.taps) {
                *dst = ((sum[f] * k[0] + sum[f + 1] * k[1]) >> 16) as i32;
            }
        }
        3 => {
            for (dst, &(f, k)) in r.out.iter_mut().zip(&across.taps) {
                *dst = ((sum[f] * k[0] + sum[f + 1] * k[1] + sum[f + 2] * k[2]) >> 16) as i32;
            }
        }
        4 => {
            for (dst, &(f, k)) in r.out.iter_mut().zip(&across.taps) {
                *dst = ((sum[f] * k[0] + sum[f + 1] * k[1] + sum[f + 2] * k[2] + sum[f + 3] * k[3]) >> 16) as i32;
            }
        }
        _ => {
            for (dst, &(first, a, b)) in r.out.iter_mut().zip(&across.from) {
                let parts = &across.part[a..b];
                let rel = first - min_x;
                let v: u32 = sum[rel..rel + parts.len()].iter().zip(parts).map(|(s, k)| s * k).sum();
                *dst = (v >> 16) as i32;
            }
        }
    }
}

#[inline(always)]
fn paint(to: &mut [u32], rows: &[Rows; 3], full: bool, hd: bool) {
    // In 1/256. Browsers send screens as BT.601, and say so when it is BT.709.
    let (black, light, rv, gu, gv, bu) = match (full, hd) {
        (false, false) => (16, 298, 409, 100, 208, 516),
        (true, false) => (0, 256, 359, 88, 183, 454),
        (false, true) => (16, 298, 459, 55, 136, 541),
        (true, true) => (0, 256, 403, 48, 120, 475),
    };
    let n = to.len();
    let (ys, us, vs) = (&rows[0].out[..n], &rows[1].out[..n], &rows[2].out[..n]);
    for i in 0..n {
        let (l, u, v) = ((ys[i] - black) * light + 128, us[i] - 128, vs[i] - 128);
        let r = ((l + rv * v) >> 8).clamp(0, 255) as u32;
        let g = ((l - gu * u - gv * v) >> 8).clamp(0, 255) as u32;
        let b = ((l + bu * u) >> 8).clamp(0, 255) as u32;
        to[i] = r << 16 | g << 8 | b;
    }
}

/// Draws the rows from `top` into lines that are `wide`, beginning at `x`.
#[inline(always)]
fn draw(lines: &mut [u32], wide: usize, x: usize, top: usize, p: &Picture, mix: &[Mix; 4]) {
    let mut rows = <[Rows; 3]>::default();
    let half = p.w.div_ceil(2);
    let len = mix[1].from.len();
    for (y, line) in (top..).zip(lines.chunks_mut(wide)) {
        for (i, data) in p.planes.iter().enumerate() {
            let (w, n) = if i == 0 { (p.w, 0) } else { (half, 2) };
            plane(&mut rows[i], data, w, y, &mix[n], &mix[n + 1]);
        }
        paint(&mut line[x..][..len], &rows, p.full, p.hd);
    }
}

/// The same, made for processors with wider registers.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
fn draw_wide(lines: &mut [u32], wide: usize, x: usize, top: usize, p: &Picture, mix: &[Mix; 4]) {
    draw(lines, wide, x, top, p, mix);
}

fn draw_here(lines: &mut [u32], wide: usize, x: usize, top: usize, p: &Picture, mix: &[Mix; 4]) {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: this processor has what it was made for.
        return unsafe { draw_wide(lines, wide, x, top, p, mix) };
    }
    draw(lines, wide, x, top, p, mix);
}

/// From this many pixels on, several threads draw a picture. One would take most of the
/// time until the next, and several streams are drawn one after another.
const LARGE: usize = 1 << 16;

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
        let (wide, high, x) = (self.w as usize, c.h as usize, c.x as usize);
        let lines = &mut self.buf[c.y as usize * wide..][..high * wide];
        let hands = if c.w as usize * high < LARGE { 1 } else { crate::os::hands() };
        let each = high.div_ceil(hands);
        std::thread::scope(|s| {
            let mix = &mix;
            for (n, part) in lines.chunks_mut(each * wide).enumerate() {
                let mut work = move || draw_here(part, wide, x, n * each, p, mix);
                if (n + 1) * each >= high {
                    work();
                } else {
                    let thread = std::thread::Builder::new().name("draw".into()).stack_size(crate::os::STACK);
                    let _ = thread.spawn_scoped(s, work);
                }
            }
        });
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
        Picture { w, h, planes: [y, u, v], ..Picture::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, yuv: [u8; 3], full: bool) -> Picture {
        let n = w.div_ceil(2) * h.div_ceil(2);
        Picture { w, h, planes: [vec![yuv[0]; w * h], vec![yuv[1]; n], vec![yuv[2]; n]], full, hd: false }
    }

    #[test]
    fn an_enlarged_picture_stays_where_it_is() {
        for room in [853, 854, 1279, 1440] {
            for mid in [0.0, 0.31, 0.5, 0.68, 1.0] {
                let (x, first) = place(292, room, room * 3 + 1, mid);
                let mut now = (x, first);
                for _ in 0..300 {
                    now = place(292, room, room * 3 + 1, now.1);
                }
                assert_eq!(now, (x, first), "{mid} of {room}");
                assert!(x <= 292 && x + room * 3 + 1 >= 292 + room, "no empty space beside it");
            }
        }
    }

    #[test]
    fn several_threads_draw_what_one_does() {
        let p = Picture::sample(1600, 900);
        let (w, h) = (1500, 1001);
        let all = Rect::new(0, 0, w, h);
        let dst = Rect::new(20, 7, 1440, 990);
        let drawn = |parts: &[Rect]| {
            let mut buf = vec![7; (w * h) as usize];
            for clip in parts {
                Canvas { buf: &mut buf, w, clip: *clip }.video(dst, &p);
            }
            buf
        };
        assert!(dst.w as usize * dst.h as usize > LARGE);
        let strips: Vec<Rect> = (0..h).step_by(100).map(|y| Rect::new(0, y, w, 100).intersect(&all)).collect();
        assert!(drawn(&[all]) == drawn(&strips));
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
        for (yuv, (full, hd), rgb) in [
            ([16, 128, 128], (false, false), 0x000000),
            ([235, 128, 128], (false, false), 0xffffff),
            ([82, 90, 240], (false, false), 0xff0000),
            ([145, 54, 34], (false, false), 0x00ff00),
            ([41, 240, 110], (false, false), 0x0000ff),
            ([255, 128, 128], (true, false), 0xffffff),
            ([0, 128, 128], (true, false), 0x000000),
            ([235, 128, 128], (false, true), 0xffffff),
            ([63, 102, 240], (false, true), 0xff0000),
            ([173, 42, 26], (false, true), 0x00ff00),
            ([32, 240, 118], (false, true), 0x0000ff),
            ([54, 99, 255], (true, true), 0xff0000),
            ([182, 30, 12], (true, true), 0x00ff00),
            ([18, 255, 116], (true, true), 0x0000ff),
        ] {
            for (w, h) in [(64, 36), (33, 17), (200, 113), (1, 1), (7, 90)] {
                let mut buf = vec![0u32; (w * h) as usize];
                let clip = Rect::new(0, 0, w, h);
                Canvas { buf: &mut buf, w, clip }.video(clip, &Picture { hd, ..flat(65, 35, yuv, full) });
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
    fn fast_plane_paths_match_reference_scaling() {
        // Test every tap-count path: same-width, growing, 2/3/4/5+ shrink taps, 1x1, and clips.
        for (sw, sh, dw, dh, cx, cy, cw, ch) in [
            (64, 36, 64, 30, 0, 0, 64, 30),  // same width, 2-tap vertical shrink
            (64, 36, 64, 15, 5, 2, 40, 10),  // same width, 3-tap vertical shrink, clipped
            (64, 36, 64, 7, 0, 0, 64, 7),    // same width, >3-tap vertical shrink
            (64, 36, 95, 53, 10, 5, 50, 30), // growing both ways, clipped
            (64, 36, 95, 10, 0, 0, 95, 10),  // growing horizontally, >3-tap vertical shrink
            (64, 36, 48, 27, 4, 3, 35, 20),  // 2/3-tap shrink both ways
            (64, 36, 22, 13, 2, 1, 18, 10),  // 4-tap shrink both ways
            (64, 36, 9, 5, 1, 1, 7, 3),      // >4-tap shrink fallback
            (1, 1, 7, 5, 1, 1, 5, 3),        // 1x1 source
        ] {
            let data: Vec<u8> = (0..sw * sh).map(|i| ((i * 53 + 17) & 255) as u8).collect();
            let down = Mix::new(cy, cy + ch, dh, sh);
            let across = Mix::new(cx, cx + cw, dw, sw);
            let mut rows = Rows::default();
            for y in 0..ch as usize {
                plane(&mut rows, &data, sw, y, &down, &across);
                let (dy0, da, db) = down.from[y];
                let mut want = Vec::with_capacity(cw as usize);
                for &(dx0, xa, xb) in &across.from {
                    let mut acc = 0u32;
                    for (iy, &ky) in down.part[da..db].iter().enumerate() {
                        let row = &data[(dy0 + iy) * sw..];
                        let mut xsum = 0u32;
                        for (ix, &kx) in across.part[xa..xb].iter().enumerate() {
                            xsum += row[dx0 + ix] as u32 * kx;
                        }
                        acc += xsum * ky;
                    }
                    want.push((acc >> 16) as i32);
                }
                assert_eq!(rows.out, want, "{sw}x{sh} -> {dw}x{dh} clip {cx},{cy} {cw}x{ch} row {y}");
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
