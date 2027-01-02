//! Local chat preferences and a sample drawn like the messages behind Settings.
use super::*;
use crate::admin::{heading, Line, Listing};
use crate::me::Flip;

pub(super) const SAMPLE: u8 = 8;
/// The settings slider with no person or device attached.
pub const SATURATION: Id = 0;
const GAPS: [i32; 6] = [0, 4, 8, 12, 16, 24];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Font {
    Interface,
    Names,
    Code,
}

const FONT_KEYS: [&str; 3] = ["interface_font", "names_font", "code_font"];

pub struct Display {
    pub compact: bool,
    pub fonts: [String; 3],
    pub saturation: i32,
    /// What the reader chose, comfortable and compact.
    gaps: [Option<usize>; 2],
    twelve: bool,
    pub(super) seconds: bool,
    pub underline: bool,
    pub previews: bool,
    pub uploads: bool,
    /// The picture of someone's highest role beside their name.
    pub role_icons: bool,
    /// Long messages end in a button that shows the rest.
    pub fold: bool,
    /// Whether the menu of a message can have it translated.
    pub translate: bool,
    roles: Roles,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Roles {
    Names,
    Dots,
    Off,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Change {
    Compact(bool),
    Gap(Option<usize>),
    Twelve(bool),
    Seconds,
    Underline,
    Previews,
    Uploads,
    RoleIcons,
    Fold,
    Translate,
    Colour(Roles),
    Saturation(i32),
}

impl Default for Display {
    fn default() -> Self {
        Self::load(&toml::Table::new())
    }
}

impl Display {
    pub fn load(t: &toml::Table) -> Self {
        let on = |key: &str| t.get(key).and_then(|v| v.as_bool()).unwrap_or(false);
        let gap = |key: &str| {
            let px = t.get(key).and_then(|v| v.as_integer());
            GAPS.iter().position(|&n| Some(i64::from(n)) == px)
        };
        Self {
            compact: on("compact"),
            saturation: t.get("saturation").and_then(|v| v.as_integer()).unwrap_or(100).clamp(0, 100) as i32,
            fonts: FONT_KEYS.map(|key| t.get(key).and_then(|v| v.as_str()).unwrap_or_default().into()),
            gaps: [gap("message_gap"), gap("compact_gap")],
            twelve: on("twelve_hour"),
            seconds: on("show_seconds"),
            underline: on("underline_links"),
            previews: !on("hide_link_previews"),
            uploads: !on("hide_uploads"),
            role_icons: !on("hide_role_icons"),
            fold: !on("whole_messages"),
            translate: !on("hide_translate"),
            roles: match t.get("role_colours").and_then(|v| v.as_str()) {
                Some("dots") => Roles::Dots,
                Some("off") => Roles::Off,
                _ => Roles::Names,
            },
        }
    }

    pub fn save(&self, t: &mut toml::Table) {
        t.insert("compact".into(), self.compact.into());
        t.insert("saturation".into(), self.saturation.into());
        for (key, family) in FONT_KEYS.into_iter().zip(&self.fonts) {
            if !family.is_empty() {
                t.insert(key.into(), family.clone().into());
            }
        }
        for (key, gap) in ["message_gap", "compact_gap"].into_iter().zip(self.gaps) {
            if let Some(i) = gap {
                t.insert(key.into(), GAPS[i].into());
            }
        }
        t.insert("twelve_hour".into(), self.twelve.into());
        t.insert("show_seconds".into(), self.seconds.into());
        t.insert("underline_links".into(), self.underline.into());
        t.insert("hide_link_previews".into(), (!self.previews).into());
        t.insert("hide_uploads".into(), (!self.uploads).into());
        t.insert("hide_role_icons".into(), (!self.role_icons).into());
        t.insert("whole_messages".into(), (!self.fold).into());
        t.insert("hide_translate".into(), (!self.translate).into());
        let roles = match self.roles {
            Roles::Names => "names",
            Roles::Dots => "dots",
            Roles::Off => "off",
        };
        t.insert("role_colours".into(), roles.into());
    }

    pub fn change(&mut self, change: Change) {
        match change {
            Change::Compact(v) => self.compact = v,
            Change::Gap(i) => self.gaps[self.compact as usize] = i,
            Change::Twelve(v) => self.twelve = v,
            Change::Seconds => self.seconds = !self.seconds,
            Change::Underline => self.underline = !self.underline,
            Change::Previews => self.previews = !self.previews,
            Change::Uploads => self.uploads = !self.uploads,
            Change::RoleIcons => self.role_icons = !self.role_icons,
            Change::Fold => self.fold = !self.fold,
            Change::Translate => self.translate = !self.translate,
            Change::Colour(v) => self.roles = v,
            Change::Saturation(v) => self.saturation = v.clamp(0, 100),
        }
    }

    /// Room above a group of messages. `theme` is what the theme asks for.
    pub fn gap(&self, theme: i32) -> f32 {
        let auto = if self.compact { 0 } else { theme };
        self.gaps[self.compact as usize].map_or(auto, |i| GAPS[i]) as f32
    }

    pub fn clock(&self, secs: i64) -> String {
        let (_, hour, minute, ..) = crate::local(secs);
        self.time(hour, minute, secs.rem_euclid(60))
    }

    pub(super) fn by_name(&self, secs: i64, today: i64) -> String {
        let day = match today - crate::local(secs).0 {
            0 => "Today".into(),
            1 => "Yesterday".into(),
            _ => crate::date(secs),
        };
        format!("{day} at {}", self.clock(secs))
    }

    /// The instant has already been shifted to the profile's time zone.
    pub(super) fn utc_clock(&self, secs: i64) -> String {
        let s = secs.rem_euclid(86400) as i32;
        self.time(s / 3600, s / 60 % 60, i64::from(s % 60))
    }

    pub fn when(&self, secs: i64) -> String {
        let day = crate::day_name(secs);
        if day == "today" {
            self.clock(secs)
        } else {
            day
        }
    }

    pub fn full_time(&self, secs: i64) -> String {
        format!("{}, {}", crate::date(secs), self.clock(secs))
    }

    /// All there is to say about a moment, for the hint over it.
    pub fn exact_time(&self, secs: i64) -> String {
        let day = crate::text::stamp::weekday(crate::local(secs).0);
        format!("{day}, {}, {}", crate::date(secs), self.exact_clock(secs))
    }

    /// Long timestamp styles and exact time hints always include seconds.
    pub fn exact_clock(&self, secs: i64) -> String {
        let (_, hour, minute, ..) = crate::local(secs);
        self.format_time(hour, minute, secs.rem_euclid(60), true)
    }

    pub(super) fn time(&self, hour: i32, minute: i32, second: i64) -> String {
        self.format_time(hour, minute, second, self.seconds)
    }

    fn format_time(&self, hour: i32, minute: i32, second: i64, seconds: bool) -> String {
        let mut s = if self.twelve {
            format!("{}:{minute:02}", (hour + 11) % 12 + 1)
        } else {
            format!("{hour:02}:{minute:02}")
        };
        if seconds {
            use std::fmt::Write;
            let _ = write!(s, ":{second:02}");
        }
        if self.twelve {
            s.push_str(if hour >= 12 { " PM" } else { " AM" });
        }
        s
    }

    pub fn listing(&self) -> Listing {
        use Change::*;
        let act = |change| Act::Flip(Flip::Chat(change));
        let choice = |text: &str, chosen: usize, options: Vec<(&'static str, Change)>| Line {
            text: text.into(),
            acts: options.into_iter().map(|(s, a)| (s, act(a))).collect(),
            chosen: Some(chosen),
            ..Default::default()
        };
        let gaps = ["0", "4", "8", "12", "16", "24"].into_iter().enumerate().map(|(i, s)| (s, Gap(Some(i))));
        let gaps = std::iter::once(("Auto", Gap(None))).chain(gaps).collect();
        let switch = |text: &str, on, change| Line {
            text: text.into(),
            on: Some(on),
            main: Some(act(change)),
            ..Default::default()
        };
        let mut rows = vec![
            heading("Messages"),
            choice("Style", self.compact as usize, vec![("Comfortable", Compact(false)), ("Compact", Compact(true))]),
            choice("Space between groups, in pixels", self.gaps[self.compact as usize].map_or(0, |i| i + 1), gaps),
            choice(
                "Role colours",
                self.roles as usize,
                vec![("On names", Colour(Roles::Names)), ("As dots", Colour(Roles::Dots)), ("Off", Colour(Roles::Off))],
            ),
            Line {
                text: "Strength of colours".into(),
                slide: Some(SATURATION),
                acts: vec![("Reset", act(Saturation(100)))],
                ..Default::default()
            },
            switch("Show role icons beside names", self.role_icons, RoleIcons),
            switch("Shorten long messages with a \"Show more\" button", self.fold, Fold),
            switch("Offer to translate messages with Google", self.translate, Translate),
            heading("Time"),
            choice("Clock", self.twelve as usize, vec![("24 hour", Twelve(false)), ("12 hour", Twelve(true))]),
            switch("Show seconds", self.seconds, Seconds),
            heading("Links and media"),
            switch("Always underline links", self.underline, Underline),
            switch("Show link previews", self.previews, Previews),
            switch("Show uploaded pictures and videos in chat", self.uploads, Uploads),
            heading("Fonts"),
        ];
        for (kind, label) in [(Font::Interface, "Interface"), (Font::Names, "Names"), (Font::Code, "Code")] {
            let name = &self.fonts[kind as usize];
            rows.push(Line {
                text: label.into(),
                now: if name.is_empty() { "From the theme".into() } else { name.clone() },
                acts: vec![("Choose", Act::ChooseFont(kind))],
                ..Default::default()
            });
        }
        (String::new(), vec![], rows)
    }
}

impl App {
    pub fn chat_change(&mut self, change: Change) {
        self.cfg.display.change(change);
        if !self.cfg.display.translate && matches!(change, Change::Translate) {
            self.cfg.translate_channels.clear();
            self.cfg.translate_revision = self.cfg.translate_revision.wrapping_add(1);
            self.stop_translating();
        }
        if matches!(change, Change::Saturation(_)) {
            Rc::make_mut(&mut self.theme).saturate(self.cfg.display.saturation);
        } else {
            self.sel = None;
        }
        self.lay.clear();
    }

    /// The colour to use for a person's name and the optional dot before it.
    pub(super) fn role_ink(&self, role: Option<Color>, plain: Color) -> (Color, Option<Color>) {
        match (role, self.cfg.display.roles) {
            (Some(col), Roles::Names) => (self.theme.readable(col), None),
            (Some(col), Roles::Dots) => (plain, Some(self.theme.readable(col))),
            _ => (plain, None),
        }
    }

    pub(super) fn role_dot(&self, out: &mut Vec<Part>, x: &mut i32, cy: i32, col: Color) {
        let d = self.px(8.0 * self.cfg.size(Sz::Text));
        let r = Rect::new(*x, cy - d / 2, d, d);
        out.push(Part { r, k: Pk::Box(col, col, d / 2), act: None });
        *x += d + self.px(5.0);
    }

    /// Keep the controls still when the messages get shorter.
    pub fn chat_sample(&mut self, cv: &mut Canvas, area: Rect) -> Rect {
        let h = self.px(144.0 * self.cfg.size(Sz::Text).max(1.0));
        if area.h < h + self.px(160.0) || area.w < self.px(320.0) {
            return area;
        }
        let r = Rect { h, ..area };
        let old = cv.push_clip(r);
        let t = self.theme.clone();
        let rad = self.px(t.shape.radius as f32);
        if t.shape.rule == crate::theme::Rule::Double {
            // The window has the same colour.
            cv.boxed(r, rad, self.px(1.0), t.colors.border, t.colors.bg);
        } else {
            cv.rrect(r, rad, t.colors.bg);
        }
        let lays = [("Mira", "Tea in the [garden](https://example.org)?"), ("Robin", "I'll bring the cups.")].map(
            |(name, content)| {
                let m = Message {
                    author: User { username: name.into(), ..Default::default() },
                    content: content.into(),
                    ..Default::default()
                };
                self.lay_message(&m, HEAD | SAMPLE, r.w)
            },
        );
        // In the middle, not counting the room above the first.
        let gap = self.px(self.cfg.display.gap(t.shape.message_gap));
        let mut y = r.y + (r.h - lays.iter().map(|l| l.h).sum::<i32>() - gap) / 2;
        let hits = self.hits.len();
        for lay in lays {
            self.parts_view(cv, &lay.parts, (r.x, y), r, 0, 0);
            y += lay.h;
        }
        self.hits.truncate(hits);
        cv.clip = old;
        let below = h + self.px(8.0);
        Rect { y: r.y + below, h: area.h - below, ..area }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn by_name_uses_local_days_and_the_chosen_clock() {
        let mut d = Display::default();
        let at = 1_742_345_678;
        let today = crate::local(at).0;
        for twelve in [false, true] {
            d.change(Change::Twelve(twelve));
            for _ in 0..2 {
                let time = d.clock(at);
                assert_eq!(d.by_name(at, today), format!("Today at {time}"));
                assert_eq!(d.by_name(at, today + 1), format!("Yesterday at {time}"));
                assert_eq!(d.by_name(at, today + 2), format!("{} at {time}", crate::date(at)));
                d.change(Change::Seconds);
            }
        }
    }

    #[test]
    fn chat_clock_and_spacing_round_trip() {
        let mut d = Display::load(&toml::Table::new());
        assert_eq!(d.time(0, 3, 5), "00:03");
        assert_eq!(d.gap(14), 14.0);
        d.change(Change::Compact(true));
        assert_eq!(d.gap(14), 0.0);
        d.change(Change::Gap(Some(2)));
        d.change(Change::Twelve(true));
        d.change(Change::Seconds);
        let mut t = toml::Table::new();
        d.save(&mut t);
        let mut d = Display::load(&t);
        assert_eq!(d.time(0, 3, 5), "12:03:05 AM");
        assert_eq!(d.utc_clock(-1), "11:59:59 PM");
        assert_eq!(d.utc_clock(43201), "12:00:01 PM");
        assert_eq!(d.time(12, 0, 0), "12:00:00 PM");
        assert_eq!(d.time(23, 59, 59), "11:59:59 PM");
        assert_eq!(d.gap(14), 8.0);
        d.change(Change::Compact(false));
        assert_eq!(d.gap(14), 14.0);
    }
}
