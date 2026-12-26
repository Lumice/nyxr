//! Gift previews. Only the instance can say whether a link still works.
//! Claiming a gift stays on its website.

use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::model::{nul, oid, Id, Message, Snow, User};
use crate::net::Ev;
use crate::view::Face;
use serde::Deserialize;
use std::time::{Duration, Instant};

#[derive(Deserialize, Default)]
#[serde(default)]
struct Community {
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Rules {
    recipient: Option<User>,
    guild: Option<Community>,
    #[serde(deserialize_with = "nul")]
    non_premium_only: bool,
}

#[derive(Deserialize)]
struct Gift {
    duration_type: String,
    duration_quantity: Snow,
    redeemed: bool,
    expired: bool,
    created_by: Option<User>,
    #[serde(default, deserialize_with = "nul")]
    rules: Rules,
}

impl Gift {
    fn title(&self) -> String {
        let n = self.duration_quantity.0;
        if n == 0 {
            return "Lifetime premium".into();
        }
        let unit = match self.duration_type.as_str() {
            "days" | "weeks" | "months" | "years" => self.duration_type.trim_end_matches('s'),
            _ => return "Premium gift".into(),
        };
        format!("{n} {unit}{} of premium", if n == 1 { "" } else { "s" })
    }

    fn status(&self, me: Id, member: impl Fn(Id) -> bool) -> (String, bool) {
        if self.redeemed {
            return ("Already redeemed".into(), false);
        }
        if self.expired {
            return ("Gift expired".into(), false);
        }
        let mut rules = Vec::new();
        let mut allowed = true;
        if let Some(u) = &self.rules.recipient {
            allowed = u.id == me;
            rules.push(if allowed { "For you".into() } else { format!("For {}", u.display()) });
        }
        if let Some(g) = &self.rules.guild {
            allowed &= member(g.id);
            let name = if g.name.is_empty() { "one server" } else { &g.name };
            rules.push(format!("Members of {name}"));
        }
        if self.rules.non_premium_only {
            rules.push("For people without premium".into());
        }
        if rules.is_empty() {
            rules.push(match &self.created_by {
                Some(u) if u.id == me => "Your gift is unclaimed".into(),
                Some(u) => format!("Unclaimed gift from {}", u.display()),
                None => "Unclaimed gift".into(),
            });
        }
        (rules.join(" · "), allowed)
    }
}

pub struct Card {
    title: String,
    status: String,
    open: bool,
}

pub enum State {
    Loading,
    Checked(Instant, Card),
}

pub fn bases(endpoint: &str, web: &str) -> Vec<String> {
    let bare = |s: &str| s.split_once("://").map_or(s, |(_, host)| host).trim_end_matches('/').to_ascii_lowercase();
    let mut bases = vec![bare(endpoint)];
    if !web.is_empty() {
        bases.push(format!("{}/gift", bare(web)));
    }
    if bare(endpoint) == "fluxer.gift" {
        for h in [
            "fluxer.app",
            "canary.fluxer.app",
            "web.fluxer.app",
            "web.canary.fluxer.app",
            "fluxer.com",
            "canary.fluxer.com",
            "fluxer.gift",
        ] {
            bases.push(format!("{h}/gift"));
        }
    }
    bases.retain(|b| !b.is_empty());
    bases.sort_by_key(|s| std::cmp::Reverse(s.len()));
    bases.dedup();
    bases
}

impl App {
    pub fn gift_codes(&self, m: &Message) -> Vec<String> {
        let http = &self.net.http;
        if self.cfg.streamer || m.previews_hidden() || !crate::web(&http.gift) || !m.displayed().contains("://") {
            return Vec::new();
        }
        crate::join::codes(m.displayed(), &bases(&http.gift, &http.web))
    }

    fn check_gift(&mut self, code: &str) {
        match self.gifts.get(code) {
            Some(State::Loading) => return,
            Some(State::Checked(at, _)) if at.elapsed() < Duration::from_secs(60) => return,
            _ => {}
        }
        if self.gifts.len() >= 256 {
            let oldest = self
                .gifts
                .iter()
                .filter_map(|(k, s)| match s {
                    State::Checked(at, _) => Some((*at, k.clone())),
                    State::Loading => None,
                })
                .min();
            let Some((_, key)) = oldest else { return };
            self.gifts.remove(&key);
        }
        self.gifts.insert(code.into(), State::Loading);
        let code = code.to_owned();
        self.net.side(move |h| {
            let result = h.ask::<Gift>(&format!("/gifts/{code}")).map(Box::new).map_err(|(reason, _)| reason);
            Some(Ev::Gift(code, Reply(result)))
        });
    }

    pub fn gift_known(&mut self, code: String, reply: Reply) {
        let Some(state) = self.gifts.get_mut(&code) else { return };
        let card = match reply.0 {
            Ok(g) => {
                let (status, open) = g.status(self.d.me.id, |id| self.d.guild(id).is_some());
                Card { title: g.title(), status, open }
            }
            Err(reason) => {
                let status = match reason.as_str() {
                    "UNKNOWN_GIFT_CODE" => "Invalid or already claimed",
                    "GIFT_CODE_ALREADY_REDEEMED" => "Already redeemed",
                    _ => "Could not check this gift",
                };
                Card { title: "Premium gift".into(), status: status.into(), open: false }
            }
        };
        *state = State::Checked(Instant::now(), card);
        self.dirty = self.dirty.union(&self.area_msgs);
    }

    pub fn gift_card(&mut self, cv: &mut Canvas, r: Rect, code: &str, area: Rect) {
        if r.intersect(&area).empty() || self.cfg.streamer {
            return;
        }
        self.check_gift(code);
        let t = self.theme.clone();
        let c = &t.colors;
        let p = self.px(12.0);
        let mid = r.y + r.h / 2;
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
        let (title, status, open) = match self.gifts.get(code) {
            Some(State::Checked(_, c)) => (c.title.clone(), c.status.clone(), c.open),
            _ => ("Premium gift".into(), "Checking gift".into(), false),
        };
        let mut w = r.w - 2 * p;
        if open && w >= self.px(190.0) {
            let bw = self.px(100.0);
            let button = Rect::new(r.right() - p - bw, mid - self.px(16.0), bw, self.px(32.0));
            let url = format!("{}/{code}", self.net.http.gift);
            self.button(cv, button, "Open gift", Act::Url(url), true);
            if let Some(hit) = self.hits.last_mut() {
                hit.r = hit.r.intersect(&area);
            }
            w -= bw + p;
        }
        self.txt(cv, &title, r.x + p, mid - r.h / 6, w, Face::MsgName, c.bright);
        self.txt(cv, &status, r.x + p, mid + r.h / 6, w, Face::MsgSmall, c.muted);
    }
}

pub struct Reply(Result<Box<Gift>, String>);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_instances_visible_links_count() {
        let own = bases("https://gifts.example", "https://app.example");
        let s = "https://gifts.example/ok https://app.example/gift/ok https://fluxer.gift/other \
                 ||https://gifts.example/spoiler|| `https://gifts.example/code` <https://gifts.example/quiet> \
                 https://gifts.example.evil/ignored";
        assert_eq!(crate::join::codes(s, &own), ["ok"]);
        let official = bases("https://fluxer.gift", "https://web.fluxer.app");
        assert_eq!(
            crate::join::codes("https://fluxer.gift/gift/test https://fluxer.com/gift/test", &official),
            ["test"]
        );
    }

    #[test]
    fn durations_and_restrictions() {
        let mut g: Gift = serde_json::from_str(
            r#"{
            "duration_type":"months","duration_quantity":"1","expired":false,"redeemed":false,
            "created_by":null,"rules":{"recipient":{"id":"3","username":"Jules"},"guild":{"id":"7","name":"Club"}}
        }"#,
        )
        .unwrap();
        assert_eq!(g.title(), "1 month of premium");
        assert!(!g.status(2, |_| true).1);
        assert!(!g.status(3, |_| false).1);
        assert!(g.status(3, |id| id == 7).1);
        g.duration_quantity = Snow(0);
        assert_eq!(g.title(), "Lifetime premium");
        g.expired = true;
        assert_eq!(g.status(3, |_| true), ("Gift expired".into(), false));
        g.redeemed = true;
        assert_eq!(g.status(3, |_| true), ("Already redeemed".into(), false));
        assert!(serde_json::from_str::<Gift>(r#"{"expired":false,"redeemed":false}"#).is_err());
    }
}
