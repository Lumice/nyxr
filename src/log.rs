//! The audit log: who changed what in a server.

use crate::admin::{Line, Page, Rows};
use crate::app::*;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;
use serde_json::Value;

const PAGE: usize = 50;

const KINDS: &[(u32, &str)] = &[
    (0, "All actions"),
    (24, "Timeouts and nicknames"),
    (20, "Kicks"),
    (22, "Bans"),
    (23, "Unbans"),
    (72, "Deleted messages"),
    (73, "Messages deleted at once"),
    (25, "Member role changes"),
    (11, "Channel changes"),
    (31, "Role changes"),
    (1, "Server changes"),
    (10, "New channels"),
    (12, "Deleted channels"),
    (13, "New channel permissions"),
    (14, "Changed channel permissions"),
    (15, "Reset channel permissions"),
    (21, "Inactive members removed"),
    (26, "Voice moves"),
    (27, "Voice disconnections"),
    (28, "Bots added"),
    (30, "New roles"),
    (32, "Deleted roles"),
    (40, "New invites"),
    (41, "Changed invites"),
    (42, "Revoked invites"),
    (50, "New webhooks"),
    (51, "Changed webhooks"),
    (52, "Deleted webhooks"),
    (60, "New emoji"),
    (61, "Changed emoji"),
    (62, "Deleted emoji"),
    (74, "Pinned messages"),
    (75, "Unpinned messages"),
    (83, "Stages started"),
    (84, "Changed stages"),
    (85, "Stages ended"),
    (90, "New stickers"),
    (91, "Changed stickers"),
    (92, "Deleted stickers"),
    (110, "New threads"),
    (111, "Changed threads"),
    (112, "Deleted threads"),
    (130, "New soundboard sounds"),
    (131, "Changed soundboard sounds"),
    (132, "Deleted soundboard sounds"),
];

pub fn kinds(g: Id, by: Id) -> Vec<(String, Act)> {
    KINDS.iter().map(|&(kind, label)| (label.into(), Act::Admin(g, Page::Log(kind, by)))).collect()
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Log {
    audit_log_entries: Vec<Entry>,
    #[serde(deserialize_with = "nul")]
    users: Vec<User>,
    #[serde(deserialize_with = "nul")]
    threads: Vec<Channel>,
    #[serde(skip)]
    more: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Entry {
    #[serde(deserialize_with = "id")]
    id: Id,
    #[serde(rename = "action_type")]
    kind: u32,
    #[serde(deserialize_with = "oid")]
    user_id: Id,
    #[serde(deserialize_with = "nul")]
    target_id: String,
    #[serde(deserialize_with = "nul")]
    reason: String,
    #[serde(deserialize_with = "nul")]
    options: Value,
    #[serde(deserialize_with = "nul")]
    changes: Vec<Change>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Change {
    #[serde(deserialize_with = "nul")]
    key: String,
    old_value: Value,
    new_value: Value,
}

/// Something that was done to someone before.
pub struct Past {
    pub at: i64,
    pub what: &'static str,
    pub why: String,
}

/// What moderators did to someone, newest first. None if that isn't known.
pub fn past(h: &crate::net::Http, guild: Id, user: Id) -> Option<Vec<Past>> {
    let mut all = Vec::new();
    for kind in [20, 22, 24] {
        let l = h.get::<Log>(&format!("/guilds/{guild}/audit-logs?limit=100&action_type={kind}")).ok()?;
        all.extend(l.audit_log_entries.iter().filter_map(|e| e.past(user)));
    }
    all.sort_by_key(|p| std::cmp::Reverse(p.at));
    Some(all)
}

impl Entry {
    fn past(&self, user: Id) -> Option<Past> {
        if self.target_id.parse() != Ok(user) {
            return None;
        }
        let what = match self.kind {
            20 => "kicked",
            22 => "banned",
            24 => {
                let c = self.changes.iter().find(|c| c.key == "communication_disabled_until")?;
                c.new_value.as_str()?;
                "timed out"
            }
            _ => return None,
        };
        Some(Past { at: unix_secs(self.id), what, why: self.reason.clone() })
    }
}

impl Log {
    /// Adds an older page, or replaces everything with a new first one.
    pub fn join(mut self, new: Log) -> Log {
        let last = self.audit_log_entries.last().map_or(0, |e| e.id);
        if new.audit_log_entries.first().is_some_and(|e| e.id >= last) {
            return new;
        }
        self.audit_log_entries.extend(new.audit_log_entries);
        self.users.extend(new.users);
        self.threads.extend(new.threads);
        self.more = new.more;
        self
    }
}

/// What happened, in words that go between a person and its target.
fn verb(kind: u32) -> &'static str {
    match kind {
        1 => "changed the server",
        10 => "made the channel",
        11 => "changed the channel",
        12 => "deleted the channel",
        13..=15 => "changed who can use",
        20 => "kicked",
        21 => "removed inactive members",
        22 => "banned",
        23 => "unbanned",
        24 => "changed",
        25 => "changed the roles of",
        26 => "moved someone in voice",
        27 => "disconnected someone from voice",
        28 => "added the bot",
        30 => "made the role",
        31 => "changed the role",
        32 => "deleted the role",
        40 => "made the invite",
        41 => "changed the invite",
        42 => "revoked the invite",
        50 => "made the webhook",
        51 => "changed the webhook",
        52 => "deleted the webhook",
        60 => "added the emoji",
        61 => "changed the emoji",
        62 => "deleted the emoji",
        72 => "deleted a message in",
        73 => "deleted many messages in",
        74 => "pinned a message in",
        75 => "unpinned a message in",
        83 => "started a stage",
        84 => "changed a stage",
        85 => "ended a stage",
        90 => "added the sticker",
        91 => "changed the sticker",
        92 => "deleted the sticker",
        110 => "started the thread",
        111 => "changed the thread",
        112 => "deleted the thread",
        130 => "added the sound",
        131 => "changed the sound",
        132 => "deleted the sound",
        _ => "did something this version doesn't know",
    }
}

/// A changed value, if it can be said in a few words.
fn short(v: &Value) -> Option<String> {
    let s = match v {
        Value::Null => "nothing".into(),
        Value::Bool(b) => if *b { "yes" } else { "no" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) if s.is_empty() => "nothing".into(),
        Value::String(s) => s.split_whitespace().collect::<Vec<_>>().join(" "),
        _ => return None,
    };
    let cut: String = s.chars().take(40).collect();
    Some(if cut.len() < s.len() { cut + "…" } else { cut })
}

/// Names of permissions, as Fluxer lists them, in a few words.
fn listed(v: &Value) -> Vec<String> {
    let all = v.as_array().into_iter().flatten().filter_map(|s| s.as_str());
    all.map(|s| s.to_lowercase().replace('_', " ")).collect()
}

fn told(c: &Change) -> Option<String> {
    let key = c.key.trim_end_matches("_diff").replace('_', " ");
    for v in [&c.new_value, &c.old_value] {
        if v.is_object() {
            let mut parts = Vec::new();
            for (k, sign) in [("added", "+"), ("removed", "-")] {
                parts.extend(listed(&v[k]).into_iter().map(|s| format!("{sign}{s}")));
            }
            return (!parts.is_empty()).then(|| format!("{key}: {}", parts.join(", ")));
        }
    }
    // Hashes, IDs and bits say nothing to a person.
    let dull = key.ends_with("id")
        || key.ends_with("ids")
        || key.contains("hash")
        || key.contains("permission")
        || key == "code";
    if dull || matches!(c.key.as_str(), "type" | "flags" | "position") {
        return None;
    }
    let new = short(&c.new_value)?;
    Some(match short(&c.old_value) {
        Some(old) if !c.old_value.is_null() => format!("{key}: {old} to {new}"),
        _ => format!("{key}: {new}"),
    })
}

impl App {
    /// Fetches the log, or what is older than what is shown.
    pub fn fetch_log(&mut self, guild: Id, older: bool) {
        let Some(Popup::Admin(a)) = &self.popup else { return };
        let page = a.page;
        let Page::Log(kind, by) = page else { return };
        let mut path = format!("/guilds/{guild}/audit-logs?limit={PAGE}");
        if kind != 0 {
            path += &format!("&action_type={kind}");
        }
        if by != 0 {
            path += &format!("&user_id={by}");
        }
        if older {
            let Some(Ok(Rows::Log(l))) = &a.rows else { return };
            let Some(e) = l.audit_log_entries.last() else { return };
            path += &format!("&before={}", e.id);
        }
        self.net.side(move |h| {
            let rows = h.get::<Log>(&path).map(|mut l| {
                l.more = l.audit_log_entries.len() >= PAGE;
                Rows::Log(l)
            });
            Some(Ev::AdminRows { guild, page, rows })
        });
    }

    fn log_name(&self, g: Id, l: &Log, id: Id) -> Option<String> {
        if self.d.users.contains_key(&id) {
            return Some(self.d.user_name(id, g));
        }
        l.users.iter().find(|u| u.id == id).map(|u| u.display().to_string())
    }

    /// What an entry is about, if it still has a name.
    fn log_target(&self, g: Id, l: &Log, e: &Entry) -> String {
        let id: Id = e.target_id.parse().unwrap_or(0);
        let opt = |k: &str| e.options[k].as_str().unwrap_or_default().to_string();
        // What is gone is only named in the changes.
        let was = |k: &str| {
            let c = e.changes.iter().find(|c| c.key == k);
            c.and_then(|c| [&c.new_value, &c.old_value].into_iter().find_map(|v| v.as_str())).map(str::to_string)
        };
        let chan = |id: Id| {
            let known = self.d.channels.get(&id).or_else(|| l.threads.iter().find(|t| t.id == id));
            known.map(|c| format!("{}{}", c.mark(), c.name))
        };
        let name = match e.kind {
            10..=15 | 110..=112 => chan(id).or_else(|| was("name")),
            20 | 22..=25 | 28 => self.log_name(g, l, id),
            30..=32 => {
                let known = self.d.guild(g).and_then(|g| g.roles.get(&id)).map(|r| r.name.clone());
                known.or_else(|| was("name")).or_else(|| Some(opt("role_name")))
            }
            40..=42 if self.cfg.streamer => Some("(hidden)".into()),
            40..=42 => was("code").or_else(|| Some(e.target_id.clone())),
            50..=52 | 60..=62 | 90..=92 | 130..=132 => was("name"),
            72..=75 => chan(opt("channel_id").parse().unwrap_or(id)),
            _ => return String::new(),
        };
        name.filter(|n| !n.is_empty()).unwrap_or_else(|| "something that is gone".into())
    }

    pub fn log_page(&self, a: &crate::admin::Admin, kind: u32, by: Id) -> crate::admin::Listing {
        let g = a.guild;
        let mut top = vec![("Filter", Act::Judge(crate::judge::Do::Kinds(g, by)))];
        if by != 0 {
            top.push(("Everyone", Act::Admin(g, Page::Log(kind, 0))));
        }
        if kind != 0 {
            top.push(("Show all", Act::Admin(g, Page::Log(0, 0))));
        }
        let mut note = KINDS.iter().find(|k| k.0 == kind).map_or(String::new(), |k| k.1.into());
        if by != 0 {
            note += &format!(" by {}", self.d.user_name(by, g));
        }
        match &a.rows {
            None => ("Loading".into(), top, vec![]),
            Some(Err(e)) => (e.clone(), top, vec![]),
            Some(Ok(Rows::Log(l))) => {
                let rows = self.log_lines(g, l, kind, by);
                if rows.is_empty() {
                    note += " (none)";
                }
                (note, top, rows)
            }
            _ => (note, top, vec![]),
        }
    }

    fn log_lines(&self, g: Id, l: &Log, kind: u32, by: Id) -> Vec<Line> {
        let mut day = String::new();
        let mut rows = Vec::new();
        for e in &l.audit_log_entries {
            let t = unix_secs(e.id);
            let d = crate::day_name(t);
            if d != day {
                rows.push(Line { text: d.clone(), head: true, ..Default::default() });
                day = d;
            }
            let who = self.log_name(g, l, e.user_id).unwrap_or_else(|| "Someone".into());
            let text = format!("{who} {} {}", verb(e.kind), self.log_target(g, l, e));
            let mut sub = vec![self.cfg.display.clock(t)];
            if e.kind == 72 {
                // Whose message it was.
                let whose = e.target_id.parse().ok().and_then(|u| self.log_name(g, l, u));
                sub.extend(whose.map(|w| format!("by {w}")));
            }
            if let Some(n) = e.options["count"].as_u64().filter(|n| *n > 1) {
                sub.push(format!("{n} times"));
            }
            if !e.reason.is_empty() {
                sub.push(format!("because: {}", e.reason));
            }
            // The name of what was made or deleted is already there.
            let named = |c: &&Change| c.key == "name" && (c.old_value.is_null() || c.new_value.is_null());
            sub.extend(e.changes.iter().filter(|c| !named(c)).filter_map(told));
            let mut acts = Vec::new();
            if by == 0 && e.user_id != 0 {
                acts.push(("Only theirs", Act::Admin(g, Page::Log(kind, e.user_id))));
            }
            rows.push(Line { text: text.trim_end().into(), sub: sub.join(", "), acts, ..Default::default() });
        }
        if l.more {
            rows.push(Line { text: "Show older".into(), main: Some(Act::OlderLog(g)), ..Default::default() });
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn log(ids: &[u64]) -> Log {
        let v: Vec<Value> = ids.iter().map(|i| json!({"id": i.to_string(), "action_type": 1})).collect();
        serde_json::from_value(json!({"audit_log_entries": v, "users": null})).unwrap()
    }

    #[test]
    fn older_pages_are_added_and_new_ones_replace() {
        let ids = |l: &Log| l.audit_log_entries.iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids(&log(&[9, 8]).join(log(&[7, 6]))), [9, 8, 7, 6]);
        assert_eq!(ids(&log(&[9, 8]).join(log(&[10, 9]))), [10, 9]);
        assert_eq!(ids(&log(&[9]).join(log(&[]))), [9]);
    }

    #[test]
    fn changes_in_words() {
        let say = |v: Value| told(&serde_json::from_value::<Change>(v).unwrap());
        assert_eq!(say(json!({"key": "name", "old_value": "a", "new_value": "b"})).unwrap(), "name: a to b");
        assert_eq!(say(json!({"key": "nsfw", "new_value": true})).unwrap(), "nsfw: yes");
        assert_eq!(say(json!({"key": "icon_hash", "new_value": "ab12"})), None);
        let diff = json!({"key": "permissions_diff", "new_value": {"added": ["KICK_MEMBERS"], "removed": []}});
        assert_eq!(say(diff).unwrap(), "permissions: +kick members");
    }
}
