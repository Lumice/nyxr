//! Following announcements creates a webhook in a text channel.

use super::*;

impl Data {
    /// Stricter destinations can receive less restricted announcements.
    fn warning(&self, c: &Channel) -> u64 {
        let parent = self.channels.get(&c.parent_id).filter(|p| p.kind == 4 && p.guild_id == c.guild_id);
        let guild = self.guild(c.guild_id);
        let adult = c
            .nsfw_override
            .or_else(|| parent.and_then(|p| p.nsfw_override))
            .unwrap_or_else(|| guild.is_some_and(|g| g.nsfw));
        if adult {
            2
        } else {
            c.content_warning_level
                .max(parent.map_or(0, |p| p.content_warning_level))
                .max(guild.map_or(0, |g| g.warning))
        }
    }

    fn destination(&self, c: &Channel, warning: u64) -> bool {
        let need = (1 << WEBHOOKS) | (1 << 10);
        c.kind == 0
            && c.guild_id != 0
            && self.can(c.guild_id, WEBHOOKS)
            && self.powers_in(c.id).is_some_and(|p| p & need == need)
            && self.warning(c) >= warning
    }

    pub(crate) fn follow_item(&self, id: Id) -> Option<(String, Act)> {
        let c = self.channels.get(&id)?;
        if c.kind != 5 || self.guild(c.guild_id)?.announcements_off || !self.sees(id) || self.gate(id).is_some() {
            return None;
        }
        let warning = self.warning(c);
        self.channels
            .values()
            .any(|target| self.destination(target, warning))
            .then(|| ("Follow announcements".into(), Act::Admin(c.guild_id, Page::Follow(id))))
    }
}

impl App {
    pub(crate) fn follow_lines(&self, id: Id) -> Listing {
        let Some(c) = self.d.channels.get(&id).filter(|_| self.d.follow_item(id).is_some()) else {
            return ("No channels can receive these announcements.".into(), vec![], vec![]);
        };
        let warning = self.d.warning(c);
        let mut rows = vec![];
        for g in self.d.guilds.iter().filter(|g| self.d.can(g.id, WEBHOOKS)) {
            let mut first = true;
            for to in crate::view::guild_rows(&self.d, g.id, &Default::default(), 0) {
                let target = &self.d.channels[&to];
                if !self.d.destination(target, warning) {
                    continue;
                }
                if first {
                    rows.push(heading(&g.name));
                    first = false;
                }
                let body = json!({"webhook_channel_id":to.to_string()});
                let r = req(
                    "POST",
                    format!("/channels/{id}/followers"),
                    body,
                    "Following announcements. Stop in Webhooks.",
                );
                let question = format!("Follow !{} in #{} on {}?", c.name, target.name, g.name);
                let sub = self.d.channels.get(&target.parent_id).map(|p| p.name.clone()).unwrap_or_default();
                rows.push(Line {
                    text: format!("#{}", target.name),
                    sub,
                    main: Some(sure(question, r)),
                    ..Default::default()
                });
            }
        }
        (format!("Where should published posts from !{} go?", c.name), vec![], rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_eligible_text_channels_can_receive_announcements() {
        let mut d = Data::default();
        d.me.id = 1;
        d.guilds.push(Guild { id: 9, owner: 1, ..Default::default() });
        let mut c = Channel { id: 2, guild_id: 9, parent_id: 3, ..Default::default() };
        d.channels.insert(2, c.clone());
        assert!(d.destination(&c, 0));
        assert!(!d.destination(&c, 1));
        d.channels.insert(3, Channel { id: 3, guild_id: 9, kind: 4, content_warning_level: 1, ..Default::default() });
        assert!(d.destination(&c, 1));
        assert!(!d.destination(&c, 2));
        c.nsfw_override = Some(true);
        assert!(d.destination(&c, 2));
        c.kind = 5;
        assert!(!d.destination(&c, 0));
        c.kind = 0;
        d.guilds[0].owner = 7;
        assert!(!d.destination(&c, 0));
    }
}
