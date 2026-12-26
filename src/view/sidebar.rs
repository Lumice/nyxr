//! Per-server visibility in the sidebar. Settings and search still list every channel.

use crate::admin::req;
use crate::app::{Act, Data};
use crate::model::*;
use serde_json::json;
use std::collections::HashSet;

impl Data {
    pub(crate) fn hide_muted_item(&self, g: Id) -> (String, Act) {
        let hidden = self.gset.get(&g).is_some_and(|s| s.hide_muted_channels);
        let label = if hidden { "Show muted channels" } else { "Hide muted channels" };
        let path = format!("/users/@me/guilds/{g}/settings");
        let body = json!({"hide_muted_channels": !hidden});
        (label.into(), Act::Do(Box::new(req("PATCH", path, body, ""))))
    }

    pub(crate) fn unread_in(&self, g: Id, category: Option<Id>) -> Vec<(Id, Id)> {
        self.channels
            .values()
            .filter(|c| g != 0 && c.guild_id == g && category.is_none_or(|id| c.parent_id == id))
            .filter(|c| c.last_message_id != 0 && (self.unread(c.id) || self.mentions(c.id) > 0))
            .map(|c| (c.id, c.last_message_id))
            .collect()
    }

    pub(crate) fn hidden_by_mute(&self, id: Id) -> bool {
        let Some(c) = self.channels.get(&id) else { return false };
        if !self.gset.get(&c.guild_id).is_some_and(|s| s.hide_muted_channels) || self.badge_mentions(id) > 0 {
            return false;
        }
        let parent = if c.is_thread() { self.channels.get(&c.parent_id).unwrap_or(c) } else { c };
        self.hushed(id) || self.hushed(parent.parent_id)
    }

    pub(crate) fn sidebar_rows(&self, g: Id, collapsed: &HashSet<Id>, open: Id, call: Id) -> Vec<Id> {
        if !self.gset.get(&g).is_some_and(|s| s.hide_muted_channels) {
            return super::guild_rows(self, g, collapsed, open);
        }
        let mut rows = super::guild_rows(self, g, &HashSet::new(), open);
        let keep = |id| id == open || id == call || self.badge_mentions(id) > 0;
        // A selected thread or one with mentions also needs its parent.
        let parents: HashSet<_> = rows
            .iter()
            .map(|id| &self.channels[id])
            .filter(|c| c.is_thread() && keep(c.id))
            .map(|c| c.parent_id)
            .collect();
        let mut occupied = HashSet::new();
        let mut visible = HashSet::new();
        rows.retain(|id| {
            let c = &self.channels[id];
            if c.kind == 4 {
                return true;
            }
            if c.is_thread() {
                return keep(*id) || visible.contains(&c.parent_id) && !self.hushed(*id);
            }
            occupied.insert(c.parent_id);
            let active = keep(*id) || parents.contains(id);
            if !active && (self.hushed(*id) || self.hushed(c.parent_id)) {
                return false;
            }
            visible.insert(c.parent_id);
            if !active && collapsed.contains(&c.parent_id) && !self.lit(*id) {
                return false;
            }
            visible.insert(*id);
            true
        });
        // Keep genuinely empty categories and those that are merely folded.
        rows.retain(|id| !occupied.contains(id) || visible.contains(id));
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn muted_categories_keep_open_channels_calls_and_mentions() {
        let mut d = Data::default();
        for (id, kind, parent_id) in [(1, 4, 0), (2, 0, 1), (3, 2, 1), (4, 0, 1), (5, 0, 0), (6, 11, 2)] {
            d.channels
                .insert(id, Channel { id, kind, parent_id, guild_id: 9, last_message_id: 27, ..Default::default() });
        }
        d.gset.insert(
            9,
            serde_json::from_value(
                json!({"muted":true, "hide_muted_channels":true, "channel_overrides":{"1":{"muted":true}}}),
            )
            .unwrap(),
        );
        let folded = HashSet::from([1]);
        assert_eq!(d.sidebar_rows(9, &folded, 0, 0), [5]);
        d.reads.insert(4, (22, 1));
        assert_eq!(d.sidebar_rows(9, &folded, 6, 3), [5, 1, 2, 6, 4, 3]);
        d.reads.insert(5, (22, 1));
        assert_eq!(d.unread_in(9, Some(1)), [(4, 27)]);
        assert_eq!(d.unread_in(9, None).len(), 2);
    }
}
