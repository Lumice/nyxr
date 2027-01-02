//! Adjusts a picture before giving it to the form or sending it.

mod file;
mod geometry;

use self::file::{Prepared, Problem};
use self::geometry::{Crop, MAX_ZOOM};
use crate::admin::{desk::Of, req, Page};
use crate::app::{Act, App, KeyIn, Popup, K};
use crate::canvas::{with_alpha, Canvas, Img, Rect};
use crate::model::Id;
use crate::net::{spawn, Ev};
use crate::view::Face;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use winit::event::TouchPhase;

#[derive(Clone, Copy)]
pub enum Target {
    Profile(Id, &'static str),
    Group(Id),
    Server(Page, Id, Of, &'static str),
    NewServer,
    Webhook(Page, Id, Id),
}

#[derive(Clone, Copy)]
enum Kind {
    Avatar,
    Icon,
    ProfileBanner,
    ServerBanner,
    Invite,
    Role,
}

impl Kind {
    fn ratio(self) -> f64 {
        match self {
            Self::Avatar | Self::Icon | Self::Role => 1.0,
            Self::ProfileBanner => 17.0 / 6.0,
            Self::ServerBanner | Self::Invite => 16.0 / 9.0,
        }
    }

    fn max(self) -> (u32, u32) {
        match self {
            Self::Avatar | Self::Icon => (1024, 1024),
            Self::Role => (256, 256),
            Self::ProfileBanner => (2048, 723),
            Self::ServerBanner | Self::Invite => (2048, 1152),
        }
    }

    fn minimum(self) -> u32 {
        if matches!(self, Self::Role) {
            32
        } else {
            1
        }
    }

    fn moves(self) -> bool {
        !matches!(self, Self::Invite | Self::Role)
    }

    fn round(self) -> bool {
        matches!(self, Self::Avatar | Self::Icon)
    }

    fn fits(self, (w, h): (u32, u32)) -> bool {
        let (mw, mh) = self.max();
        let ratio = self.ratio();
        w <= mw
            && h <= mh
            && ((f64::from(h) * ratio - f64::from(w)).abs() <= 0.5
                || (f64::from(w) / ratio - f64::from(h)).abs() <= 0.5)
    }

    fn output(self, (w, h): (f64, f64)) -> (u32, u32) {
        let (mw, mh) = self.max();
        let k = 1.0f64.min(f64::from(mw) / w).min(f64::from(mh) / h);
        let min = self.minimum();
        (((w * k).round() as u32).clamp(min, mw), ((h * k).round() as u32).clamp(min, mh))
    }
}

impl Target {
    fn kind(self) -> Kind {
        match self {
            Self::Profile(_, "banner") => Kind::ProfileBanner,
            Self::Profile(..) | Self::Webhook(..) => Kind::Avatar,
            Self::Server(_, _, Of::Role(_), _) => Kind::Role,
            Self::Server(_, _, _, "banner") => Kind::ServerBanner,
            Self::Server(_, _, _, "splash" | "embed_splash") => Kind::Invite,
            _ => Kind::Icon,
        }
    }

    fn title(self) -> &'static str {
        match self.kind() {
            Kind::Avatar => "Crop picture",
            Kind::ProfileBanner | Kind::ServerBanner => "Crop banner",
            Kind::Icon => "Crop icon",
            Kind::Invite => "Crop invite picture",
            Kind::Role => "Crop role icon",
        }
    }

    fn valid(self, app: &App, popup: Option<&Popup>) -> bool {
        match self {
            Self::Profile(0, _) => matches!(popup, Some(Popup::Settings { page: crate::me::Page::Profile, .. })),
            Self::Profile(guild, _) => {
                matches!(popup, Some(Popup::Settings { page: crate::me::Page::Here(g), .. }) if *g == guild)
            }
            Self::Group(id) => app.d.channels.get(&id).is_some_and(|c| c.kind == 3),
            Self::Server(page, guild, ..) | Self::Webhook(page, guild, _) => {
                matches!(popup, Some(Popup::Admin(a)) if a.page == page && a.guild == guild)
            }
            Self::NewServer => matches!(popup, Some(Popup::Places(p)) if p.tab == crate::join::Tab::Create),
        }
    }

    fn send(self, app: &mut App, saved: Saved) {
        match self {
            Self::Profile(0, which) => app.own_picture(which, json!(saved.url)),
            Self::Profile(guild, which) => app.here_picture(which, guild, json!(saved.url)),
            Self::Group(chan) => {
                app.request(req("PATCH", format!("/channels/{chan}"), json!({"type": 3, "icon": saved.url}), ""))
            }
            Self::Server(_, guild, of, key) => app.cropped_server_picture(guild, of, key, saved),
            Self::NewServer => app.cropped_new_server(saved),
            Self::Webhook(_, _, id) => app.cropped_hook(id, saved.url),
        }
    }
}

#[cfg(target_os = "android")]
pub(crate) use file::open as open_picked;
pub use file::{Picked, Saved};

pub enum News {
    Picked(u64, Result<Option<Picked>, String>),
    Prepared(u64, Result<Prepared, String>),
    Saved(u64, Result<Saved, Problem>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Do {
    Move,
    Zoom,
    Rotate,
    Save,
    Still,
    Cancel,
}

enum State {
    Preparing,
    Ready(Prepared),
    Saving(Prepared),
    Failed(String),
}

#[derive(Clone, Copy, PartialEq)]
enum Drag {
    Picture,
    Slider,
}

pub struct Editor {
    ticket: u64,
    target: Target,
    stop: Arc<AtomicBool>,
    state: State,
    crop: Crop,
    frame: Rect,
    area: Rect,
    slider: Rect,
    drag: Option<(Drag, (i32, i32))>,
    fingers: [Option<(u64, (i32, i32))>; 2],
    tap: Option<((i32, i32), Instant)>,
    notice: Option<&'static str>,
    offer_still: bool,
}

impl Drop for Editor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Editor {
    fn new(ticket: u64, target: Target) -> Self {
        Self {
            ticket,
            target,
            stop: Arc::new(AtomicBool::new(false)),
            state: State::Preparing,
            crop: Crop::default(),
            frame: Rect::default(),
            area: Rect::default(),
            slider: Rect::default(),
            drag: None,
            fingers: [None, None],
            tap: None,
            notice: None,
            offer_still: false,
        }
    }

    fn ready(&self) -> bool {
        matches!(self.state, State::Ready(_))
    }

    fn drag(&mut self, to: (i32, i32)) {
        let Some((drag, from)) = self.drag else { return };
        self.drag = Some((drag, to));
        match drag {
            Drag::Picture => self.slide(to.0 - from.0, to.1 - from.1),
            Drag::Slider => {
                let x = f64::from(to.0 - self.slider.x) / f64::from(self.slider.w.max(1));
                self.zoom(1.0 + x * (MAX_ZOOM - 1.0), mid(self.frame));
            }
        }
        if to != from {
            self.tap = None;
        }
    }

    fn edited(&mut self, before: Crop) {
        if self.crop != before {
            (self.notice, self.offer_still) = (None, false);
        }
    }

    fn slide(&mut self, dx: i32, dy: i32) {
        let before = self.crop;
        if let State::Ready(p) = &self.state {
            let at = (f64::from(dx) / f64::from(self.frame.w.max(1)), f64::from(dy) / f64::from(self.frame.h.max(1)));
            self.crop.slide(p.source.dims, self.target.kind().ratio(), at);
            self.edited(before);
        }
    }

    fn zoom(&mut self, zoom: f64, (x, y): (i32, i32)) {
        let before = self.crop;
        if let State::Ready(p) = &self.state {
            let (mx, my) = mid(self.frame);
            let at = (
                f64::from(x - mx) / f64::from(self.frame.w.max(1)),
                f64::from(y - my) / f64::from(self.frame.h.max(1)),
            );
            self.crop.zoom(
                p.source.dims,
                self.target.kind().ratio(),
                zoom,
                (at.0.clamp(-0.5, 0.5), at.1.clamp(-0.5, 0.5)),
            );
            self.edited(before);
        }
    }

    fn rotate(&mut self) {
        let State::Ready(p) = &mut self.state else { return };
        let before = self.crop;
        self.crop.rotate(p.source.dims, self.target.kind().ratio());
        rotate_preview(&mut p.image, 1);
        self.edited(before);
    }

    fn reset(&mut self) {
        let State::Ready(p) = &mut self.state else { return };
        let before = self.crop;
        rotate_preview(&mut p.image, (4 - self.crop.turn) % 4);
        self.crop = Crop::default();
        self.edited(before);
    }
}

fn mid(r: Rect) -> (i32, i32) {
    (r.x + r.w / 2, r.y + r.h / 2)
}

fn midpoint(a: (i32, i32), b: (i32, i32)) -> (i32, i32) {
    ((a.0 + b.0) / 2, (a.1 + b.1) / 2)
}

fn span(a: (i32, i32), b: (i32, i32)) -> f64 {
    f64::from(a.0 - b.0).hypot(f64::from(a.1 - b.1))
}

fn rotate_preview(img: &mut Img, turns: u8) {
    for _ in 0..turns {
        let (w, h) = (img.w as usize, img.h as usize);
        let mut pixels = vec![0; img.px.len()];
        for (y, row) in img.px.chunks_exact(w).enumerate() {
            for (x, &p) in row.iter().enumerate() {
                pixels[x * h + h - y - 1] = p;
            }
        }
        (img.w, img.h, img.px) = (img.h, img.w, pixels);
    }
}

fn sample() -> Result<Option<Picked>, String> {
    let im = image::RgbaImage::from_fn(540, 360, |x, y| {
        let light = ((x + 2 * y) / 80) % 3;
        let sky = 96 + y * 120 / 360;
        image::Rgba([
            (32 + x / 3) as u8,
            (sky + light * 12) as u8,
            (224 - y / 3) as u8,
            if (x + 2 * y) % 113 < 8 { 90 } else { 255 },
        ])
    });
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(im).write_to(&mut png, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(Some(("picked.png".into(), crate::upload::Source::Memory(Arc::new(png.into_inner())))))
}

impl App {
    pub fn pick_crop(&mut self, target: Target) {
        if self.cropping() {
            self.close();
        }
        self.nonce += 1;
        let ticket = self.nonce;
        self.crop_pending = Some((ticket, target));
        let tx = self.net.tx.clone();
        let headless = self.headless;
        if !spawn("picture", move || {
            let picked = if headless {
                sample()
            } else {
                #[cfg(target_os = "android")]
                {
                    crate::os::pick_crop()
                }
                #[cfg(not(target_os = "android"))]
                {
                    crate::os::pick(false).and_then(|paths| paths.first().map(|p| file::open(p)).transpose())
                }
            };
            tx(Ev::Crop(Box::new(News::Picked(ticket, picked))));
        }) {
            self.crop_news(News::Picked(ticket, Err("Couldn't choose a picture.".into())));
        }
    }

    pub fn crop_news(&mut self, news: News) {
        match news {
            News::Picked(ticket, picked) => {
                let Some((_, target)) = self.crop_pending.take_if(|(id, _)| *id == ticket) else { return };
                if !target.valid(self, self.popup.as_ref()) {
                    return;
                }
                let (name, data) = match picked {
                    Ok(Some(picked)) => picked,
                    Ok(None) => return,
                    Err(error) => return self.say(error),
                };
                let editor = Editor::new(ticket, target);
                let stop = editor.stop.clone();
                let tx = self.net.tx.clone();
                // Only the small image and a file handle stay in the window.
                let size = (self.size.0.clamp(1, 1200) as u32, self.size.1.clamp(1, 900) as u32);
                self.over(Popup::Crop(Box::new(editor)));
                self.touch.typing = false;
                if !spawn("picture", move || {
                    let read = file::prepare(&name, data, size, &stop);
                    if !stop.load(Ordering::Relaxed) {
                        tx(Ev::Crop(Box::new(News::Prepared(ticket, read))));
                    }
                }) {
                    self.crop_news(News::Prepared(ticket, Err("Couldn't open this picture.".into())));
                }
            }
            News::Prepared(ticket, got) => {
                let Some(Popup::Crop(e)) = &mut self.popup else { return };
                if e.ticket != ticket || !matches!(e.state, State::Preparing) {
                    return;
                }
                e.state = match got {
                    Ok(p) => State::Ready(p),
                    Err(error) => State::Failed(error),
                };
            }
            News::Saved(ticket, got) => {
                let Some(Popup::Crop(e)) = &mut self.popup else { return };
                if e.ticket != ticket || !matches!(e.state, State::Saving(_)) {
                    return;
                }
                match got {
                    Ok(saved) => {
                        let target = e.target;
                        self.close();
                        if target.valid(self, self.popup.as_ref()) {
                            target.send(self, saved);
                        }
                    }
                    Err(problem) => {
                        if let State::Saving(p) = std::mem::replace(&mut e.state, State::Preparing) {
                            e.state = State::Ready(p);
                        }
                        (e.notice, e.offer_still) = match problem {
                            Problem::Still(s) => (Some(s), true),
                            Problem::Error(s) => (Some(s), false),
                        };
                    }
                }
            }
        }
        self.all();
    }

    pub fn crop_act(&mut self, act: Do) {
        let max = self.d.picture_limit.unwrap_or(10 << 20);
        let Some(Popup::Crop(e)) = &mut self.popup else { return };
        match act {
            Do::Cancel => return self.close(),
            Do::Rotate => e.rotate(),
            Do::Save | Do::Still if e.ready() => {
                let State::Ready(p) = std::mem::replace(&mut e.state, State::Preparing) else { return };
                let (ticket, kind, crop) = (e.ticket, e.target.kind(), e.crop);
                let source = p.source.clone();
                let stop = e.stop.clone();
                let tx = self.net.tx.clone();
                let max = if matches!(kind, Kind::Role) { 256 << 10 } else { max };
                let still = act == Do::Still;
                let preview = matches!(e.target, Target::NewServer | Target::Server(..));
                e.state = State::Saving(p);
                (e.notice, e.offer_still, e.drag) = (None, false, None);
                if !spawn("crop", move || {
                    let got = file::export(&source, kind, crop, still, max, preview, &stop);
                    if !stop.load(Ordering::Relaxed) {
                        tx(Ev::Crop(Box::new(News::Saved(ticket, got))));
                    }
                }) {
                    self.crop_news(News::Saved(ticket, Err(Problem::Error("Couldn't save this crop."))));
                }
            }
            _ => {}
        }
        self.all();
    }

    pub fn cropping(&self) -> bool {
        matches!(self.popup, Some(Popup::Crop(_)))
    }

    pub fn crop_view(&mut self, cv: &mut Canvas, e: &mut Editor) {
        let scale = self.scale;
        // Leave room for both the crop and its controls in a short or narrow window.
        self.scale = scale.min((self.size.0 as f32 / 320.0).min(self.size.1 as f32 / 260.0).max(0.25));
        self.crop_controls(cv, e);
        self.scale = scale;
    }

    fn crop_controls(&mut self, cv: &mut Canvas, e: &mut Editor) {
        let c = self.theme.colors.clone();
        let area = self.shell(cv, e.target.title(), vec![]);
        if area.empty() {
            return;
        }
        let gap = self.px(8.0);
        let row = self.target_height(36.0).min((area.h / 3).max(1));
        let y = area.bottom() - row;
        let minimum = self.px(62.0);
        let width = |s: i32| (s + 2 * gap).max(minimum);
        let cancel = width(self.tw("Cancel", Face::Ui)).min((area.w - gap) / 2);
        let label = if e.offer_still { "Save still" } else { "Save" };
        let save = width(self.tw(label, Face::Ui)).min(area.w - cancel - gap);
        let right = area.right();
        self.button(cv, Rect::new(right - cancel, y, cancel, row), "Cancel", Act::Crop(Do::Cancel), false);
        if e.ready() {
            let action = if e.offer_still { Do::Still } else { Do::Save };
            self.button(cv, Rect::new(right - cancel - gap - save, y, save, row), label, Act::Crop(action), true);
        }
        if let State::Preparing | State::Failed(_) = &e.state {
            let message = match &e.state {
                State::Failed(s) => s.as_str(),
                _ => "Preparing…",
            };
            let r = Rect::new(area.x, area.y, area.w, y - gap - area.y);
            self.crop_note(cv, r, message);
            return;
        }
        let kind = e.target.kind();
        let controls = Rect::new(area.x, y - gap - row, area.w, row);
        let notice = e.notice.or(matches!(e.state, State::Saving(_)).then_some("Preparing…"));
        let lines = notice.map_or(0, |s| self.wrap(s, area.w, Face::Ui).len() as i32);
        let high = (lines * self.target_height(22.0).min(row)).min((controls.y - area.y) / 2);
        e.area = Rect::new(area.x, area.y, area.w, controls.y - gap - high - area.y);
        let fit = e.area.inset(gap);
        let ratio = kind.ratio();
        let h = f64::from(fit.h).min(f64::from(fit.w) / ratio).max(1.0);
        let w = (h * ratio).round() as i32;
        let (x, y) = mid(fit);
        e.frame = Rect::new(x - w / 2, y - h as i32 / 2, w, h as i32);
        if let State::Ready(p) | State::Saving(p) = &e.state {
            let r = e.area;
            let f = e.frame;
            let bg = c.input | 0xff00_0000;
            cv.fill(r, bg);
            let old = cv.push_clip(r);
            cv.image(e.crop.placed(f, p.source.dims, ratio), &p.image, 0);
            let dim = with_alpha(0, 155);
            for outside in [
                Rect::new(r.x, r.y, r.w, f.y - r.y),
                Rect::new(r.x, f.bottom(), r.w, r.bottom() - f.bottom()),
                Rect::new(r.x, f.y, f.x - r.x, f.h),
                Rect::new(f.right(), f.y, r.right() - f.right(), f.h),
            ] {
                cv.fill(outside, dim);
            }
            let radius = |r: Rect| if kind.round() { r.w * self.round() / 100 } else { 0 };
            cv.corners(f, radius(f), dim);
            cv.outline(f, radius(f), self.px(1.0).max(1), 0xffee_eeee);
            cv.clip = old;

            let pw = (f64::from(row) * ratio).round().min(f64::from(controls.w / 3)).max(1.0) as i32;
            let ph = (f64::from(pw) / ratio).round().max(1.0) as i32;
            let preview = Rect::new(controls.right() - pw, controls.y + (row - ph) / 2, pw, ph);
            let old = cv.push_clip(preview);
            cv.fill(preview, bg);
            cv.image(e.crop.placed(preview, p.source.dims, ratio), &p.image, 0);
            cv.corners(preview, radius(preview), c.raised | 0xff00_0000);
            cv.outline(preview, radius(preview), self.px(1.0).max(1), c.border);
            cv.clip = old;
            // Rotate sits with the other buttons, or before the zoom where they fill the row.
            let rotate = width(self.tw("Rotate", Face::Ui));
            let below = area.w - cancel - save - 2 * gap >= rotate;
            let rotate = rotate.min(controls.w / 2 - gap);
            let rotate = Rect::new(area.x, if below { area.bottom() - row } else { controls.y }, rotate, row);
            let left = if below { controls.x } else { rotate.right() + gap };
            let free = preview.x - gap - left;
            let name = self.tw("Zoom", Face::Ui);
            let name = if free - name - gap >= minimum { name + gap } else { 0 };
            let slider = Rect::new(left + name, controls.y, free - name, row);
            if e.ready() {
                self.on(r, Act::Crop(Do::Move));
                self.button(cv, rotate, "Rotate", Act::Crop(Do::Rotate), false);
                if name > 0 {
                    self.centre(cv, "Zoom", Rect::new(left, controls.y, name - gap, row), Face::Ui, c.muted);
                }
                if !slider.empty() {
                    let bar = self.px(4.0).max(1);
                    e.slider = Rect::new(slider.x + gap / 2, mid(slider).1 - bar / 2, (slider.w - gap).max(1), bar);
                    let value = ((e.crop.zoom - 1.0) / (MAX_ZOOM - 1.0) * 100.0).round() as i32;
                    self.knob(cv, e.slider, gap / 2, value, 100, c.border);
                    self.on(slider, Act::Crop(Do::Zoom));
                }
            }
        }
        if let Some(s) = notice {
            self.crop_note(cv, Rect::new(area.x, e.area.bottom(), area.w, high), s);
        }
    }

    fn crop_note(&mut self, cv: &mut Canvas, area: Rect, s: &str) {
        let lines = self.wrap(s, area.w, Face::Ui);
        let h = self.px(22.0).min(area.h / (lines.len() as i32).max(1));
        let top = area.y + (area.h - h * lines.len() as i32) / 2;
        for (i, line) in lines.iter().enumerate() {
            self.centre(cv, line, Rect::new(area.x, top + i as i32 * h, area.w, h), Face::Ui, self.theme.colors.muted);
        }
    }

    pub fn crop_key(&mut self, e: &KeyIn) {
        if e.k == K::Tab || e.k == K::Enter && self.keyboard_hit().is_some() {
            self.navigate(e);
            return;
        }
        let Some(Popup::Crop(editor)) = &mut self.popup else { return };
        if e.ctrl || e.alt {
            return;
        }
        let at = mid(editor.frame);
        let step = if e.shift { 0.10 } else { 0.025 };
        let (x, y) =
            ((step * f64::from(editor.frame.w)).ceil() as i32, (step * f64::from(editor.frame.h)).ceil() as i32);
        match (e.k, e.text.as_str()) {
            (K::Esc, _) => return self.close(),
            (K::Enter, _) if !editor.offer_still => return self.crop_act(Do::Save),
            (K::Left, _) => editor.slide(-x, 0),
            (K::Right, _) => editor.slide(x, 0),
            (K::Up, _) => editor.slide(0, -y),
            (K::Down, _) => editor.slide(0, y),
            (K::Char, "+" | "=") => editor.zoom(editor.crop.zoom * 1.15, at),
            (K::Char, "-" | "_") => editor.zoom(editor.crop.zoom / 1.15, at),
            (K::Char, "r" | "R") => editor.rotate(),
            (K::Char, "0") => editor.reset(),
            _ => {}
        }
        self.all();
    }

    pub fn crop_zoom(&mut self, factor: f64, at: (i32, i32)) {
        if let Some(Popup::Crop(e)) = &mut self.popup {
            if e.area.contains(at.0, at.1) && factor.is_finite() {
                e.zoom(e.crop.zoom * factor, at);
                self.all();
            }
        }
    }

    pub fn crop_down(&mut self) -> bool {
        let at = self.mouse;
        let hit = self.hit(at.0, at.1).map(|h| &h.act);
        let drag = match hit {
            Some(Act::Crop(Do::Move)) => Drag::Picture,
            Some(Act::Crop(Do::Zoom)) => Drag::Slider,
            _ => return false,
        };
        let slack = self.px(12.0) as f64;
        let Some(Popup::Crop(e)) = &mut self.popup else { return false };
        if drag == Drag::Picture {
            if e.tap.is_some_and(|(p, t)| span(p, at) < slack && t.elapsed() < Duration::from_millis(400)) {
                e.reset();
                e.tap = None;
            } else {
                e.tap = Some((at, Instant::now()));
            }
        }
        e.drag = Some((drag, at));
        e.drag(at);
        self.all();
        true
    }

    pub fn crop_pull(&mut self) {
        if let Some(Popup::Crop(e)) = &mut self.popup {
            if e.drag.is_some() && self.mouse.0 >= 0 && self.mouse.1 >= 0 {
                e.drag(self.mouse);
                self.all();
            }
        }
    }

    pub fn crop_up(&mut self) {
        if let Some(Popup::Crop(e)) = &mut self.popup {
            e.drag = None;
        }
    }

    pub fn crop_touch(&mut self, phase: TouchPhase, id: u64, at: (i32, i32)) {
        let Some(Popup::Crop(e)) = &mut self.popup else { return };
        let first = e.fingers[0];
        let second = e.fingers[1];
        match phase {
            TouchPhase::Started if first.is_none() => {
                e.fingers[0] = Some((id, at));
                self.pointer(at.0, at.1);
                self.crop_down();
            }
            TouchPhase::Started
                if second.is_none() && e.area.contains(at.0, at.1) && matches!(e.drag, Some((Drag::Picture, _))) =>
            {
                e.fingers[1] = Some((id, at));
                e.tap = None;
            }
            TouchPhase::Moved => {
                let Some((finger, a)) = first else { return };
                if let Some((other, b)) = second {
                    let before = span(a, b);
                    let last = midpoint(a, b);
                    if id == finger {
                        e.fingers[0] = Some((id, at));
                    } else if id == other {
                        e.fingers[1] = Some((id, at));
                    } else {
                        return;
                    }
                    let (a, b) = if id == finger { (at, b) } else { (a, at) };
                    let mid = midpoint(a, b);
                    e.slide(mid.0 - last.0, mid.1 - last.1);
                    if before >= 2.0 {
                        e.zoom(e.crop.zoom * span(a, b) / before, mid);
                    }
                } else if finger == id && e.drag.is_some() {
                    e.drag(at);
                }
                self.all();
            }
            TouchPhase::Ended | TouchPhase::Cancelled => {
                let Some((finger, start)) = first else { return };
                if let Some((other, point)) = second {
                    if id == finger || id == other {
                        e.fingers = [Some(if id == finger { (other, point) } else { (finger, start) }), None];
                        e.drag = Some((Drag::Picture, if id == finger { point } else { start }));
                    }
                } else if id == finger {
                    let tap = e.drag.take().is_none() && phase == TouchPhase::Ended;
                    e.fingers = [None, None];
                    if tap && span(start, at) < f64::from(self.px(12.0)) {
                        self.pointer(at.0, at.1);
                        self.click(false);
                    }
                    self.pointer(-1, -1);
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
    fn fluxer_output_sizes_keep_the_shape_and_do_not_enlarge_photos() {
        assert_eq!(Kind::Avatar.output((1500.0, 1500.0)), (1024, 1024));
        assert_eq!(Kind::Avatar.output((72.0, 72.0)), (72, 72));
        assert_eq!(Kind::ProfileBanner.output((3400.0, 1200.0)), (2048, 723));
        assert_eq!(Kind::ServerBanner.output((3200.0, 1800.0)), (2048, 1152));
        assert_eq!(Kind::Role.output((16.0, 16.0)), (32, 32));
        assert!(Kind::ProfileBanner.fits((680, 240)));
        assert!(!Kind::ProfileBanner.fits((960, 540)));
        assert!(!Kind::Icon.fits((1025, 1025)));
    }

    #[test]
    fn the_controls_fit_small_windows_at_each_end_of_the_size_range() {
        let (net, _ev, _sent) = crate::net::fake(String::new());
        let mut a = App::new(net, crate::app::Config::from_table(Default::default()), 1.0);
        let mut e = Editor::new(1, Target::Profile(0, "banner"));
        let (name, data) = sample().unwrap().unwrap();
        e.state = State::Ready(file::prepare(&name, data, (160, 160), &e.stop).unwrap());
        for (phone, w, h) in [(false, 380, 300), (true, 320, 420), (true, 660, 300)] {
            a.touch.on = phone;
            for size in [50, 100, 300] {
                a.cfg.sizes[crate::app::Sz::Text as usize] = size;
                a.cfg.sizes[crate::app::Sz::Zoom as usize] = size;
                a.resize(w, h, 1.0);
                a.hits.clear();
                let clip = Rect::new(0, 0, w, h);
                let mut pixels = vec![0; (w * h) as usize];
                let mut cv = Canvas { buf: &mut pixels, w, clip };
                a.crop_view(&mut cv, &mut e);
                for action in [Do::Move, Do::Zoom, Do::Rotate, Do::Save, Do::Cancel] {
                    let r = a.hits.iter().find(|h| matches!(h.act, Act::Crop(act) if act == action)).unwrap().r;
                    assert!(!r.empty());
                    assert_eq!(r.intersect(&clip), r);
                    assert!(
                        matches!(a.hit(mid(r).0, mid(r).1).map(|h| &h.act), Some(Act::Crop(act)) if *act == action)
                    );
                }
            }
        }
    }

    #[test]
    fn closing_a_crop_discards_its_answer_and_keeps_the_form() {
        let (net, _ev, _sent) = crate::net::fake(String::new());
        let mut a = App::new(net, crate::app::Config::from_table(Default::default()), 1.0);
        let target = Target::Profile(0, "avatar");
        a.popup = Some(Popup::Settings { page: crate::me::Page::Profile, scroll: 0.0, q: String::new() });
        let mut e = Editor::new(1, target);
        let (name, data) = sample().unwrap().unwrap();
        e.state = State::Saving(file::prepare(&name, data, (40, 40), &e.stop).unwrap());
        let stop = e.stop.clone();
        a.over(Popup::Crop(Box::new(e)));
        a.crop_act(Do::Cancel);
        assert!(stop.load(Ordering::Relaxed));
        a.crop_news(News::Saved(1, Ok(Saved { url: "late".into(), preview: None })));
        assert!(matches!(a.popup, Some(Popup::Settings { page: crate::me::Page::Profile, .. })));
        a.crop_pending = Some((3, target));
        a.crop_news(News::Picked(2, Err("older".into())));
        assert_eq!(a.crop_pending.map(|(n, _)| n), Some(3));
    }
}
