//! Watching someone's screen: where it is shown, and drawing it at the size there
//! is room for. How it gets here is in voice/.

use crate::app::{Act, App, Hit};
use crate::canvas::{Canvas, Rect};
use crate::icons::Sign;
use crate::model::VoiceState;
use crate::view::Face;
use crate::voice::{self, Picture, Screen, State, SCREEN};
use serde_json::{json, Value};
use std::sync::Arc;

/// The screen on show.
pub struct Watch {
    pub screen: Arc<Screen>,
    /// It has the whole window.
    full: bool,
    /// Where it is drawn, and how large the picture was that this was made for.
    area: Rect,
    of: (usize, usize),
}

/// Fluxer's name for someone's screen.
fn key(v: &VoiceState) -> String {
    let guild = if v.guild_id == 0 { "dm".into() } else { v.guild_id.to_string() };
    format!("{guild}:{}:{}", v.channel_id, v.connection_id)
}

impl App {
    /// What to tell Fluxer about whose screens we watch.
    pub fn watch_keys(&self) -> Value {
        let on = self.watch.as_ref().and_then(|w| self.d.voices.get(&w.screen.conn));
        json!(on.map(key).into_iter().collect::<Vec<_>>())
    }

    /// Shows the screen of someone in our call.
    pub fn watch(&mut self, conn: &str) {
        let Some(v) = self.d.voices.get(conn) else { return };
        let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == v.channel_id);
        if !ours {
            return self.say("Join the channel to watch.");
        }
        if self.watch.as_ref().is_some_and(|w| w.screen.conn == conn) {
            return;
        }
        if voice::formats().is_empty() && !self.headless {
            return self.say(if cfg!(target_os = "linux") {
                "Watching needs libavcodec 61, 62 or 63 on this computer."
            } else {
                "nyxr can't show screens on this system yet."
            });
        }
        let screen = Arc::new(Screen::new(conn, v.user_id));
        if let Some(s) = self.sound() {
            s.watch(Some(screen.clone()));
        }
        self.watch = Some(Watch { screen, full: false, area: Rect::default(), of: (0, 0) });
        // Such as that one has to join first.
        self.toast = None;
        self.tell_voice();
        self.all();
    }

    pub fn stop_watching(&mut self) {
        if self.watch.take().is_none() {
            return;
        }
        if let Some(s) = self.sound() {
            s.watch(None);
        }
        self.tell_voice();
        self.all();
    }

    /// Ends it when the screen is no longer shared, or we are no longer there.
    pub fn check_watch(&mut self) {
        let Some(w) = &self.watch else { return };
        let chan = self.voice.call.as_ref().map(|c| c.chan);
        let there = self.d.voices.get(&w.screen.conn);
        if there.is_none_or(|v| !v.self_stream || Some(v.channel_id) != chan) {
            self.stop_watching();
        }
    }

    /// Larger or smaller. Says whether there was anything to change.
    pub fn watch_size(&mut self, full: bool) -> bool {
        let Some(w) = self.watch.as_mut().filter(|w| w.full != full) else { return false };
        w.full = full;
        self.all();
        true
    }
    pub fn watch_fills(&self) -> bool {
        self.watch.as_ref().is_some_and(|w| w.full)
    }

    /// There is another picture, or something else about it changed.
    pub fn watch_news(&mut self) {
        let Some(w) = &self.watch else { return };
        let p = w.screen.pic.lock().unwrap();
        if w.screen.state() == State::Playing && w.of == (p.w, p.h) {
            self.dirty = self.dirty.union(&w.area);
        } else {
            drop(p);
            self.all();
        }
    }

    pub fn watch_items(&self) -> Vec<(String, Act)> {
        let Some(w) = &self.watch else { return vec![] };
        let size = if w.full { "Smaller" } else { "Fill the window" };
        vec![
            ("Volume".into(), Act::Volume(w.screen.user | SCREEN)),
            (size.into(), Act::WatchFull(!w.full)),
            ("Stop watching".into(), Act::StopWatching),
        ]
    }

    /// Draws the screen at the top of `room` and says how much of its height that took.
    pub fn watch_view(&mut self, cv: &mut Canvas, room: Rect) -> i32 {
        let Some(mut w) = self.watch.take() else { return 0 };
        let t = self.theme.clone();
        let c = &t.colors;
        let state = w.screen.state();
        let bar = self.px(30.0);
        {
            let p = w.screen.pic.lock().unwrap();
            w.of = (p.w, p.h);
        }
        let (pw, ph) = if w.of.0 == 0 { (16, 9) } else { (w.of.0 as i64, w.of.1 as i64) };
        // In the chat it leaves room for what is written.
        let most = if w.full { room.h - bar } else { (room.h * 3 / 5 - bar).max(self.px(60.0)) };
        let tall = ((room.w as i64 * ph / pw) as i32).min(most).max(1);
        let wide = ((tall as i64 * pw / ph) as i32).clamp(1, room.w.max(1));
        let all = Rect { h: if w.full { room.h } else { bar + tall }, ..room };
        let gap = if w.full { (room.h - bar - tall) / 2 } else { 0 };
        w.area = Rect::new(room.x + (room.w - wide) / 2, room.y + bar + gap, wide, tall);

        cv.fill(all, c.sidebar);
        let name = self.d.user_name(w.screen.user, self.voice.call.as_ref().map_or(0, |c| c.guild));
        let mid = room.y + bar / 2;
        let mut right = room.right() - self.px(8.0);
        for (s, act) in [
            (Sign::Stop, Act::StopWatching),
            (if w.full { Sign::Smaller } else { Sign::Larger }, Act::WatchFull(!w.full)),
        ] {
            let sw = self.sign_w(s);
            right -= sw;
            let r = Rect::new(right, mid - self.px(13.0), sw, self.px(26.0));
            let col = if self.hot(&r) { c.bright } else { c.muted };
            self.sign(cv, s, r, Face::Small, col);
            self.on(r, act);
        }
        let x = room.x + self.px(16.0);
        self.txt(cv, &format!("{name}'s screen"), x, mid, right - x, Face::Small, c.muted);

        if state == State::Playing && cv.visible(&w.area) {
            cv.video(w.area, &w.screen.pic.lock().unwrap());
            if w.screen.drawn() {
                if let Some(s) = self.sound() {
                    s.seen();
                }
            }
        }
        if state != State::Playing {
            let s = match state {
                State::Foreign => "Asking for a format that nyxr can show",
                State::Broken => "This screen can't be shown.",
                _ => "Waiting for the picture",
            };
            // Not only as wide as the last picture was.
            let r = Rect { x: all.x, w: all.w, ..w.area };
            self.centre(cv, s, r.inset(self.px(10.0)), Face::Ui, c.muted);
        }
        let r = w.area;
        self.hits.push(Hit { r, act: Act::WatchFull(!w.full), alt: Some(Act::WatchMenu) });
        if !w.full {
            cv.fill(Rect::new(all.x, all.bottom(), all.w, self.px(1.0)), c.border);
        }
        self.watch = Some(w);
        all.h + self.px(1.0)
    }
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
}

impl Mix {
    /// For the new pixels `a..b` of `len`, from `own` old ones.
    fn new(a: i32, b: i32, len: i32, own: usize) -> Mix {
        let (from, part) = (Vec::with_capacity((b - a) as usize), Vec::new());
        let mut m = Mix { from, part, grows: own as i32 <= len, same: own as i32 == len };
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
