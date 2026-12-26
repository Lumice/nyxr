//! Timed presence is separate from the expiry of a custom status.
use super::*;
use std::time::{Duration, Instant};

const LENGTHS: [(&str, i64); 9] = [
    ("15 minutes", 15),
    ("30 minutes", 30),
    ("1 hour", 60),
    ("3 hours", 180),
    ("4 hours", 240),
    ("8 hours", 480),
    ("24 hours", 1440),
    ("3 days", 4320),
    ("Until I change it", 0),
];

fn presence(status: &str, until: Option<String>) -> Value {
    let fallback = until.as_ref().map(|_| "online");
    json!({"status": status, "status_resets_at": until, "status_resets_to": fallback})
}

impl CustomStatus {
    pub fn empty(&self) -> bool {
        self.text.is_empty() && self.emoji_id.is_none() && self.emoji_name.is_none()
    }

    pub fn patch(&self) -> Value {
        if self.empty() {
            return Value::Null;
        }
        let mut v = self.wire();
        if self.emoji_id.is_some() {
            v.as_object_mut().unwrap().remove("emoji_name");
        } else {
            v.as_object_mut().unwrap().remove("emoji_id");
        }
        v
    }

    pub fn symbol(&self) -> Option<Emoji> {
        Some(Emoji { id: self.emoji_id.as_ref()?.parse().ok()?, name: String::new(), animated: false })
    }

    pub fn label(&self) -> String {
        match (&self.emoji_id, &self.emoji_name) {
            (None, Some(e)) => format!("{e} {}", self.text),
            _ => self.text.clone(),
        }
    }
}

impl App {
    pub(super) fn appear(&self, id: &str) -> Act {
        self.set(presence(id, None))
    }

    pub(super) fn status_lines(&self) -> Vec<Line> {
        let s = &self.d.set;
        let mut v = vec![crate::admin::heading("How you appear")];
        for (id, name) in STATUS {
            let on = s.status == id;
            let end = s.status_resets_at.as_deref().and_then(iso_secs).filter(|_| on);
            let mut line = Line { text: name.into(), on: Some(on), main: Some(self.appear(id)), ..Default::default() };
            if let Some(t) = end {
                line.sub = format!("Until {}", self.cfg.display.full_time(t));
            }
            if id != "online" {
                line.acts.push(("Set duration", Act::StatusTime(Some(id))));
            }
            v.push(line);
        }
        v.push(crate::admin::heading("What you are doing"));
        let doing = &s.custom_status;
        let mut acts = vec![("Change", self.ask_doing()), ("Emoji", Act::StatusEmoji)];
        if doing.emoji_name.is_some() || doing.emoji_id.is_some() {
            let plain = CustomStatus { emoji_id: None, emoji_name: None, ..doing.clone() };
            acts.push(("Remove emoji", self.set(json!({"custom_status": plain.patch()}))));
        }
        if !doing.empty() {
            acts.push(("Clear", self.set(json!({"custom_status": null}))));
        }
        let text = if doing.empty() { "Nothing set".into() } else { doing.label() };
        v.push(Line { text, emoji: doing.symbol(), acts, ..Default::default() });
        if !doing.empty() {
            let end = doing.expires_at.as_deref().and_then(iso_secs);
            v.push(Line {
                text: "Clears".into(),
                sub: end.map_or_else(|| "never".into(), |t| self.cfg.display.full_time(t)),
                acts: vec![("Set duration", Act::StatusTime(None))],
                ..Default::default()
            });
        }
        v
    }

    pub fn status_time(&mut self, id: Option<&str>) {
        let items = LENGTHS
            .into_iter()
            .map(|(label, mins)| {
                let end = (mins != 0).then(|| iso(crate::now() + 60 * mins));
                let b = match id {
                    Some(id) => presence(id, end),
                    None => {
                        let doing = CustomStatus { expires_at: end, ..self.d.set.custom_status.clone() };
                        json!({"custom_status": doing.patch()})
                    }
                };
                (label.into(), self.set(b))
            })
            .collect();
        self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
    }

    pub fn choosing_status(&self) -> bool {
        matches!(self.under.as_deref(), Some(Popup::Settings { page: Page::Status, .. }))
    }

    pub fn choose_status(&mut self, e: Emoji) {
        let mut doing = self.d.set.custom_status.clone();
        doing.emoji_id = (e.id != 0).then(|| e.id.to_string());
        doing.emoji_name = (e.id == 0).then_some(e.name);
        self.act(Act::Close);
        self.act(self.set(json!({"custom_status": doing.patch()})));
    }

    pub fn status_wake(&self) -> Option<Instant> {
        let at = iso_secs(self.d.set.status_resets_at.as_deref()?)?;
        Instant::now().checked_add(Duration::from_secs((at - crate::now()).max(0) as u64))
    }

    pub fn status_tick(&mut self, now: Instant) {
        if self.status_at.is_none_or(|at| at > now) {
            return;
        }
        self.status_at = None;
        let back = self.d.set.status_resets_to.as_deref().filter(|s| STATUS.iter().any(|(id, _)| id == s));
        let body = presence(back.unwrap_or("online"), None);
        // An automatic reset must leave the current popup alone.
        self.net.job(move |h| h.call("PATCH", "/users/@me/settings", Some(body)).err().map(Ev::Failed));
    }
}
