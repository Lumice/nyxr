//! The gateway sends a separate, ordered list for a stage's audience.
//! Keep one window while the list is open, even on a very large stage.

use crate::app::{Act, App, Popup};
use crate::canvas::{Canvas, Rect};
use crate::model::{nul, oid, Id, User};
use crate::view::Face;
use serde::Deserialize;
use serde_json::json;

const SPAN: u64 = 100;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Update {
    #[serde(deserialize_with = "oid")]
    guild_id: Id,
    #[serde(deserialize_with = "oid")]
    channel_id: Id,
    #[serde(deserialize_with = "oid")]
    count: u64,
    #[serde(deserialize_with = "nul")]
    ops: Vec<Sync>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Sync {
    op: String,
    range: [u64; 2],
    #[serde(deserialize_with = "nul")]
    items: Vec<Listener>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Listener {
    #[serde(deserialize_with = "oid")]
    user_id: Id,
    #[serde(deserialize_with = "nul")]
    user: User,
    #[serde(deserialize_with = "nul")]
    nick: String,
    #[serde(deserialize_with = "nul")]
    avatar: String,
    #[serde(deserialize_with = "nul")]
    moderator: bool,
    #[serde(deserialize_with = "nul")]
    request_to_speak_timestamp: String,
    #[serde(deserialize_with = "nul")]
    suppress: bool,
}

#[derive(Default)]
pub struct List {
    guild: Id,
    channel: Id,
    count: u64,
    start: Option<u64>,
    rows: Vec<Listener>,
}

impl List {
    fn apply(&mut self, update: Update) {
        if (self.guild, self.channel) != (update.guild_id, update.channel_id) {
            return;
        }
        let Some(start) = self.start else { return };
        self.count = update.count.min(u32::MAX.into());
        for op in update.ops {
            if op.op == "SYNC" && op.range == [start, start + SPAN - 1] {
                self.rows = op.items;
            }
        }
        self.rows.truncate(self.count.saturating_sub(start).min(SPAN) as usize);
    }

    fn send(&self, app: &App, start: Option<u64>) {
        let ranges: Vec<_> = start.into_iter().map(|n| [n, n + SPAN - 1]).collect();
        let request =
            json!({"subscriptions": {self.guild.to_string(): {"stage_audience": {self.channel.to_string(): ranges}}}});
        app.net.gateway(14, request);
    }
}

impl App {
    pub fn in_stage(&self, channel: Id) -> bool {
        self.voice
            .call
            .as_ref()
            .is_some_and(|c| c.chan == channel && self.d.voices.get(&c.conn).is_some_and(|v| v.channel_id == channel))
            && self.my_part().is_some()
    }

    pub fn audience_open(&mut self, channel: Id) {
        if !self.in_stage(channel) {
            return;
        }
        let count = self.d.stages.get(&channel).map_or(0, |s| u64::from(s.listeners));
        self.d.audience = Some(Box::new(List { guild: self.guild_of(channel), channel, count, ..List::default() }));
        self.popup = Some(Popup::Audience { scroll: 0.0 });
    }

    pub fn audience_update(&mut self, update: Update) {
        if let Some(list) = &mut self.d.audience {
            list.apply(update);
        }
    }

    /// A profile, a disconnect or a move may also close the list.
    pub fn check_audience(&mut self) {
        let open = matches!(self.popup, Some(Popup::Audience { .. }));
        if let Some(list) = &self.d.audience {
            if open && self.offline.is_none() && self.in_stage(list.channel) {
                return;
            }
            list.send(self, None);
            self.d.audience = None;
        }
        if open {
            self.popup = None;
        }
    }

    pub fn audience_view(&mut self, cv: &mut Canvas, scroll: &mut f32) {
        let Some(mut list) = self.d.audience.take() else { return };
        let t = self.theme.clone();
        let c = &t.colors;
        let pad = self.px(14.0);
        let rh = self.px(42.0);
        let w = self.px(400.0).min(self.size.0 - 2 * pad);
        let head = self.px(48.0);
        let rows = list.count.clamp(1, 10) as i32;
        let h = (head + rows * rh + pad).min(self.size.1 - 2 * pad);
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let area = Rect::new(r.x + pad, r.y + head, w - 2 * pad, (h - head - pad).max(1));
        let title = format!("{} listening", list.count);
        self.txt(cv, &title, area.x, r.y + head / 2, area.w - head, Face::Name, c.bright);
        let side = self.px(28.0);
        self.cross(cv, Rect::new(area.right() - side, r.y + (head - side) / 2, side, side), Act::Close);
        *scroll = scroll.clamp(0.0, (list.count as f32 * rh as f32 - area.h as f32).max(0.0));
        let first = (*scroll / rh as f32) as u64;
        let step = SPAN / 2;
        // Keep the last visible row inside the subscription across page boundaries.
        let start = first / step * step;
        if list.start != Some(start) {
            list.start = Some(start);
            list.rows.clear();
            list.send(self, Some(start));
        }
        if list.rows.is_empty() {
            let hint = if list.count == 0 { "No listeners." } else { "Loading listeners" };
            self.centre(cv, hint, area, Face::Ui, c.muted);
        }
        let old = cv.push_clip(area);
        let mut y = area.y - (*scroll % rh as f32) as i32;
        for row in list.rows.iter_mut().skip((first - start) as usize) {
            if y >= area.bottom() {
                break;
            }
            let at = Rect::new(area.x, y, area.w, rh);
            let hit = at.intersect(&area);
            if self.hot(&hit) {
                cv.rrect(at, self.px(t.shape.radius as f32), c.hover);
            }
            row.user.id = row.user_id;
            let name = if !row.nick.is_empty() { row.nick.as_str() } else { row.user.display() };
            let fallback;
            let name = if name.is_empty() {
                fallback = self.d.user_name(row.user_id, list.guild);
                &fallback
            } else {
                name
            };
            let av = Rect::new(at.x + self.px(6.0), y + (rh - side) / 2, side, side);
            if row.avatar.is_empty() {
                self.avatar_in(cv, &at, av, &row.user, list.guild);
            } else {
                let url = format!(
                    "{}/guilds/{}/users/{}/avatars/{}.webp?size=128&animated=false",
                    self.net.http.media, list.guild, row.user_id, row.avatar
                );
                self.icon(cv, av, Some(url), name, row.user_id, side * self.round() / 100);
            }
            let status = if !row.request_to_speak_timestamp.is_empty() {
                if row.suppress {
                    "hand up"
                } else {
                    "invited"
                }
            } else if row.moderator {
                "moderator"
            } else {
                ""
            };
            let sw = self.tw(status, Face::Small);
            let right = area.right() - sw - self.px(6.0);
            let x = av.right() + self.px(10.0);
            self.txt(cv, name, x, y + rh / 2, right - x - pad, Face::Ui, c.text);
            self.txt(cv, status, right, y + rh / 2, sw, Face::Small, c.muted);
            self.on(hit, Act::Profile(row.user_id));
            y += rh;
        }
        cv.clip = old;
        self.d.audience = Some(list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_requested_stage_and_range_can_replace_the_rows() {
        let mut list = List { guild: 1, channel: 2, start: Some(100), ..List::default() };
        let update = |channel: u64, start: u64, count: &str| {
            serde_json::from_value(json!({
                "guild_id": "1", "channel_id": channel, "count": count,
                "ops": [{"op": "SYNC", "range": [start, start + 99],
                         "items": [{"user_id": "4", "nick": null, "user": {"username": "Jay"}}]}]
            }))
            .unwrap()
        };
        list.apply(update(3, 100, "200"));
        assert_eq!(list.count, 0);
        list.apply(update(2, 0, "200"));
        assert!(list.rows.is_empty());
        list.apply(update(2, 100, "200"));
        assert_eq!(list.rows[0].user_id, 4);
        list.apply(update(2, 100, "100"));
        assert!(list.rows.is_empty());
    }
}
