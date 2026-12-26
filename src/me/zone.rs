//! Fluxer stores an IANA zone and who can see its UTC offset. Following the
//! computer is local, scoped to this account and the last zone we wrote.
use super::*;
use std::time::Instant;

#[derive(Clone, Default, serde::Deserialize)]
#[serde(default)]
pub struct Zone {
    #[serde(deserialize_with = "nul")]
    pub timezone: String,
    #[serde(deserialize_with = "crate::reply::flags")]
    pub timezone_privacy_flags: Option<u8>,
}

impl Account {
    pub(super) fn may_customize(&self, http: &crate::net::Http) -> bool {
        !self.account_limited
            && (http.enforced
                || !matches!(self.account_tier.as_str(), "unclaimed" | "unverified")
                    && self.user.claimed != Some(false))
    }
}

impl Zone {
    fn still_following(&self, last: &str) -> bool {
        !last.is_empty() && self.timezone == last
    }

    fn patch(&self, before: &Self) -> Value {
        let mut b = json!({});
        if self.timezone != before.timezone {
            b["timezone"] = if self.timezone.is_empty() { Value::Null } else { json!(&self.timezone) };
        }
        if !self.timezone.is_empty()
            && (before.timezone.is_empty() || self.timezone_privacy_flags != before.timezone_privacy_flags)
        {
            b["timezone_privacy_flags"] = json!(self.timezone_privacy_flags.unwrap_or(1));
        }
        b
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Open,
    Find,
    Back,
    Pick(&'static str),
    Follow,
    Clear,
    Toggle(u8),
    Save,
}

pub struct Panel {
    before: Zone,
    now: Zone,
    system: Option<String>,
    follow: bool,
    pub search: Option<String>,
    pub scroll: f32,
}

// Names from the public-domain IANA zone.tab, plus UTC. Fluxer validates
// against the time-zone database installed on the instance.
fn matches(q: &str) -> impl Iterator<Item = &'static str> {
    let q = q.trim().replace(' ', "_").to_lowercase();
    include_str!("zones.txt").lines().filter(move |s| q.is_empty() || s.to_lowercase().contains(&q))
}

fn system(headless: bool) -> Option<String> {
    if headless {
        return Some("Europe/Paris".into());
    }
    let zone = iana_time_zone::get_timezone().ok()?;
    Some(match zone.as_str() {
        "Etc/UTC" | "Etc/GMT" | "GMT" => "UTC".into(),
        _ => zone,
    })
}

pub struct Saved {
    pub at: Instant,
    pub follow: bool,
    pub manual: bool,
    pub result: Result<Zone, String>,
}

impl App {
    fn zone_key(&self) -> String {
        format!("{} {} ", self.d.me.id, self.net.http.api)
    }

    pub fn edit_zone(&mut self, action: Action) {
        if self.cfg.streamer || self.zone_pending.is_some() {
            return;
        }
        if let Action::Open = action {
            let Some(f) = self.edits.as_ref().filter(|f| f.guild == 0 && f.was.may_customize(&self.net.http)) else {
                return;
            };
            let now = f.was.zone.clone();
            let follow = self.cfg.follow_zone.strip_prefix(&self.zone_key()).is_some_and(|s| now.still_following(s));
            return self.over(Popup::Zone(Panel {
                before: now.clone(),
                now,
                system: system(self.headless),
                follow,
                search: None,
                scroll: 0.0,
            }));
        }
        let Some(Popup::Zone(p)) = &mut self.popup else { return };
        match action {
            Action::Open => return,
            Action::Find => p.search = Some(String::new()),
            Action::Back => p.search = None,
            Action::Pick(s) => {
                p.now.timezone = s.to_string();
                p.search = None;
                p.follow = false;
            }
            Action::Clear => {
                p.now.timezone.clear();
                p.follow = false;
            }
            Action::Follow => {
                if let Some(zone) = &p.system {
                    p.follow = !p.follow;
                    if p.follow {
                        p.now.timezone.clone_from(zone);
                    }
                }
            }
            Action::Toggle(bit) => {
                let flags = p.now.timezone_privacy_flags.unwrap_or(1);
                p.now.timezone_privacy_flags = Some(flags ^ bit);
            }
            Action::Save => {
                let (zone, before, follow) = (p.now.clone(), p.before.clone(), p.follow);
                let patch = zone.patch(&before);
                let at = Instant::now();
                self.zone_pending = Some(at);
                self.net.job(move |h| {
                    let result = if patch == json!({}) { Ok(zone) } else { patch_me(h, patch).map(|a| a.zone) };
                    Some(Ev::Zone(Saved { at, follow, manual: true, result }))
                });
            }
        }
        p.scroll = 0.0;
    }

    pub fn zone_keypress(&mut self, e: &KeyIn) {
        let Some(Popup::Zone(p)) = &mut self.popup else { return };
        if let Some(q) = &mut p.search {
            if e.k == K::Esc {
                p.search = None;
            } else if e.k == K::Enter {
                if let Some(name) = matches(q).next() {
                    self.edit_zone(Action::Pick(name));
                }
            } else if edit_line(q, e) {
                p.scroll = 0.0;
            }
            self.all();
        } else if e.k == K::Esc {
            self.act(Act::Close);
        }
    }

    pub fn sync_zone(&mut self) {
        if self.cfg.follow_zone.is_empty()
            || self.zone_pending.is_some()
            || self.d.me.id == 0
            || self.screen != Screen::Main
            || matches!(self.popup, Some(Popup::Zone(_)))
        {
            return;
        }
        let Some(old) = self.cfg.follow_zone.strip_prefix(&self.zone_key()) else { return };
        let Some(zone) = system(self.headless).filter(|s| s != old) else { return };
        let old = old.to_string();
        let at = Instant::now();
        self.zone_pending = Some(at);
        self.net.job(move |h| {
            let mut follow = true;
            let result = h.get::<Zone>("/users/@me").and_then(|current| {
                // Don't restore a zone removed or changed in another client.
                if !current.still_following(&old) {
                    follow = false;
                    return Ok(current);
                }
                patch_me(h, json!({"timezone":zone})).map(|a| a.zone)
            });
            Some(Ev::Zone(Saved { at, follow, manual: false, result }))
        });
    }

    pub fn zone_saved(&mut self, saved: Saved) {
        if self.zone_pending != Some(saved.at) {
            return;
        }
        self.zone_pending = None;
        let zone = match saved.result {
            Ok(zone) => zone,
            Err(e) => return self.say(format!("Couldn't save the time zone. {e}")),
        };
        self.cfg.follow_zone =
            if saved.follow && !zone.timezone.is_empty() { self.zone_key() + &zone.timezone } else { String::new() };
        self.cfg.save();
        if let Some(f) = self.edits.as_mut().filter(|f| f.guild == 0) {
            f.was.zone = zone;
        }
        if saved.manual && matches!(self.popup, Some(Popup::Zone(_))) {
            self.act(Act::Close);
            self.say("Profile time updated.");
        }
        self.all();
    }

    pub fn zone_view(&mut self, cv: &mut Canvas, p: &mut Panel) {
        let mut area = self.shell(cv, "Profile local time", vec![]);
        if self.cfg.streamer {
            self.txt(
                cv,
                "Hidden in streamer mode",
                area.x,
                area.y + self.px(18.0),
                area.w,
                Face::Ui,
                self.theme.colors.muted,
            );
            return;
        }
        let act = Act::Zone;
        let mut rows = vec![];
        if let Some(q) = &p.search {
            let h = self.px(36.0);
            let back = self.px(78.0);
            self.field(cv, Rect::new(area.x, area.y, area.w - back, h), q, "Search by city or region");
            self.button(cv, Rect::new(area.right() - back, area.y, back, h), "Back", act(Action::Back), false);
            area.y += h;
            area.h -= h;
            rows.extend(matches(q).map(|s| Line {
                text: s.replace('_', " "),
                main: Some(act(Action::Pick(s))),
                ..Default::default()
            }));
            if rows.is_empty() {
                rows.push(crate::admin::heading("No matches. Try another city."));
            }
            p.scroll = self.rows_view(cv, area, (String::new(), vec![], rows), p.scroll);
            return;
        }
        let mut first = Line {
            text: if p.now.timezone.is_empty() { "No time zone".into() } else { p.now.timezone.replace('_', " ") },
            acts: vec![("Choose", act(Action::Find))],
            ..Default::default()
        };
        let set = !p.now.timezone.is_empty();
        if set {
            first.acts.push(("Remove", act(Action::Clear)));
        }
        rows.push(first);
        if let Some(zone) = &p.system {
            rows.push(Line {
                text: "Follow this computer".into(),
                sub: zone.replace('_', " "),
                on: Some(p.follow),
                main: Some(act(Action::Follow)),
                ..Default::default()
            });
        }
        if set {
            rows.push(crate::admin::heading("Who can see your local time"));
            let flags = p.now.timezone_privacy_flags.unwrap_or(1);
            for (bit, label) in
                [(1, "Everyone who can see your full profile"), (2, "Friends"), (4, "People from shared servers")]
            {
                rows.push(Line {
                    text: label.into(),
                    on: Some(flags & (bit | 1) != 0),
                    main: (bit == 1 || flags & 1 == 0).then_some(act(Action::Toggle(bit))),
                    ..Default::default()
                });
            }
            if flags == 0 {
                rows.push(crate::admin::heading("Your local time is hidden."));
            }
        }
        let top = if self.zone_pending.is_some() {
            vec![]
        } else {
            vec![("Cancel", Act::Close), ("Save", act(Action::Save))]
        };
        p.scroll = self.rows_view(cv, area, ("Only your UTC offset is shared.".into(), top, rows), p.scroll);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn choosing_hiding_and_removing_a_zone() {
        assert_eq!(matches("new york").next(), Some("America/New_York"));
        let blank = Zone::default();
        let hidden = Zone { timezone: "UTC".into(), timezone_privacy_flags: Some(0) };
        let visible = Zone { timezone: "UTC".into(), timezone_privacy_flags: Some(2) };
        assert!(hidden.still_following("UTC"));
        assert!(!hidden.still_following("Europe/Paris"));
        assert!(!blank.still_following("UTC"));
        assert_eq!(hidden.patch(&blank), json!({"timezone":"UTC","timezone_privacy_flags":0}));
        assert_eq!(visible.patch(&hidden), json!({"timezone_privacy_flags":2}));
        assert_eq!(blank.patch(&visible), json!({"timezone":null}));
    }
}
