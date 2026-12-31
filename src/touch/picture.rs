//! At fit, pull the picture down or bring its neighbour along. Up close, pan it.
use super::{far, App, Duration, Instant, Popup, TouchPhase};
use crate::app::Act;

type Point = (i32, i32);

#[derive(Default)]
pub(super) struct Gesture {
    first: Option<(u64, Point)>,
    other: Option<(u64, Point)>,
    from: Point,
    moved: bool,
    pinched: bool,
    tap: Option<(Instant, Point)>,
}

fn middle(a: Point, b: Point) -> Point {
    ((a.0 + b.0) / 2, (a.1 + b.1) / 2)
}

impl App {
    pub(super) fn picture_touch(&mut self, phase: TouchPhase, id: u64, at: Point) {
        let slop = self.px(8.) as f32;
        let g = &mut self.touch.picture;
        let Some(Popup::Zoom(z)) = &mut self.popup else { return };
        let Some((first, was)) = g.first else {
            if phase == TouchPhase::Started {
                g.first = Some((id, at));
                g.from = at;
                g.moved = false;
                g.pinched = false;
            }
            return;
        };
        match phase {
            TouchPhase::Started if first != id && g.other.is_none() => {
                g.other = Some((id, at));
                g.pinched = true;
                g.tap = None;
                z.hold(self.size, self.scale);
                self.all();
            }
            TouchPhase::Moved => {
                if let Some((other, b)) = g.other {
                    let (p, q) = if id == first {
                        g.first = Some((id, at));
                        (at, b)
                    } else if id == other {
                        g.other = Some((id, at));
                        (was, at)
                    } else {
                        return;
                    };
                    let (old, new) = (middle(was, b), middle(p, q));
                    let distance = far(was, b);
                    if distance > slop {
                        z.by(far(p, q) / distance, old, self.size, self.scale);
                    }
                    z.off.0 += (new.0 - old.0) as f32;
                    z.off.1 += (new.1 - old.1) as f32;
                    z.hold(self.size, self.scale);
                } else if first == id {
                    g.first = Some((id, at));
                    g.moved |= far(g.from, at) >= slop;
                    if !g.moved {
                        return;
                    }
                    g.tap = None;
                    if z.k > 1. || g.pinched {
                        z.off.0 += (at.0 - was.0) as f32;
                        z.off.1 += (at.1 - was.1) as f32;
                        z.hold(self.size, self.scale);
                    } else {
                        let (x, y) = (at.0 - g.from.0, at.1 - g.from.1);
                        z.off = if x.abs() > y.abs() { (x as f32, 0.) } else { (0., y.max(0) as f32) };
                    }
                }
                self.all();
            }
            TouchPhase::Cancelled => {
                *g = Gesture::default();
                z.hold(self.size, self.scale);
                self.all();
            }
            TouchPhase::Ended if g.other.is_some() => {
                if first == id {
                    g.first = g.other.take();
                } else if g.other.is_some_and(|o| o.0 == id) {
                    g.other = None;
                }
            }
            TouchPhase::Ended if first == id => {
                g.first = None;
                if g.pinched {
                    return;
                }
                if g.moved {
                    if z.k <= 1. {
                        let (x, y) = z.off;
                        z.off = (0., 0.);
                        if y > self.px(80.) as f32 {
                            self.act(Act::Close);
                        } else if x.abs() > self.size.0 as f32 * 0.22 {
                            self.step_picture(if x < 0. { 1 } else { -1 });
                        }
                        self.all();
                    }
                } else if matches!(self.hit(at.0, at.1).map(|h| &h.act), Some(Act::Grab)) {
                    let t = self.touch.picture.tap.take();
                    if t.is_some_and(|(when, p)| when.elapsed() < Duration::from_millis(330) && far(at, p) < slop * 4.)
                    {
                        self.mouse = at;
                        self.act(Act::Grab);
                        self.pointer(-1, -1);
                    } else {
                        self.touch.picture.tap = Some((Instant::now(), at));
                    }
                } else {
                    self.touch.picture.tap = None;
                    self.tap(at);
                }
            }
            _ => {}
        }
    }
}
