//! Who can add you to a group or start a conversation through a server.
use super::*;

const GROUPS: [(u8, &str); 6] = [
    (16, "Nobody"),
    (8, "Only friends"),
    (1, "Friends and their friends"),
    (2, "Friends and server members"),
    (3, "Friends, their friends and server members"),
    (4, "Everyone"),
];

fn group_label(flags: u8) -> &'static str {
    // When several bits are set, the first matching base rule wins.
    let rule = [16, 4, 8].into_iter().find(|bit| flags & bit != 0).unwrap_or(flags & 3);
    GROUPS.iter().find(|(value, _)| *value == rule).map_or("Only friends", |&(_, label)| label)
}

fn guild_switch(g: &Guild, bots: bool, restricted: &[Id]) -> Line {
    let disabled = !bots && g.member_dms_disabled;
    let on = !disabled && !restricted.contains(&g.id);
    let who = if bots { "Bots in" } else { "Members of" };
    Line {
        text: format!("{who} {}", g.name),
        sub: if disabled { "Off for this server".into() } else { String::new() },
        on: Some(on),
        main: (!disabled).then_some(Act::GuildDms { guild: g.id, bots, allow: !on }),
        ..Default::default()
    }
}

fn restriction_patch(s: &Settings, guild: Id, bots: bool, allow: bool) -> Value {
    let (key, restricted) = if bots {
        ("bot_restricted_guilds", &s.bot_restricted_guilds)
    } else {
        ("restricted_guilds", &s.restricted_guilds)
    };
    let mut ids: Vec<_> = restricted.iter().filter(|&&id| id != guild).map(Id::to_string).collect();
    if !allow {
        ids.push(guild.to_string());
    }
    json!({key: ids})
}

impl App {
    pub(super) fn message_lines(&self, rows: &mut Vec<Line>) {
        let s = &self.d.set;
        if let Some(flags) = s.group_dm_add_permission_flags {
            let choices = GROUPS
                .into_iter()
                .map(|(value, label)| (label.into(), self.set(json!({"group_dm_add_permission_flags": value}))))
                .collect();
            rows.push(crate::admin::heading("Who can add you to group chats"));
            rows.push(Line {
                text: group_label(flags).into(),
                acts: vec![("Change", Act::More(choices))],
                ..Default::default()
            });
        }
        rows.push(crate::admin::heading("Who can message you first, besides friends"));
        for g in &self.d.guilds {
            rows.push(guild_switch(g, false, &s.restricted_guilds));
            rows.push(guild_switch(g, true, &s.bot_restricted_guilds));
        }
    }

    pub fn guild_dms(&self, guild: Id, bots: bool, allow: bool) {
        if self.d.guild(guild).is_none_or(|g| !bots && g.member_dms_disabled) {
            return;
        }
        // Each change replaces a whole list. Read it on the ordered queue so
        // two quick clicks on different servers can't undo one another.
        self.net.job(move |h| {
            let path = "/users/@me/settings";
            let result = h
                .get::<Settings>(path)
                .and_then(|s| h.call("PATCH", path, Some(restriction_patch(&s, guild, bots, allow))));
            result.err().map(Ev::Failed)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn member_and_bot_restrictions_are_independent() {
        let s: Settings = serde_json::from_value(json!({
            "restricted_guilds": [1, "3"], "bot_restricted_guilds": ["2", 3],
            "group_dm_add_permission_flags": "16"
        }))
        .unwrap();
        assert_eq!(restriction_patch(&s, 3, true, true), json!({"bot_restricted_guilds": ["2"]}));
        assert_eq!(restriction_patch(&s, 2, false, false), json!({"restricted_guilds": ["1","3","2"]}));
        assert_eq!(restriction_patch(&s, 3, true, false), json!({"bot_restricted_guilds": ["2","3"]}));
        assert_eq!(group_label(s.group_dm_add_permission_flags.unwrap()), "Nobody");
        assert_eq!(group_label(7), "Everyone");
        assert_eq!(group_label(0), "Only friends");
        for (flags, name) in GROUPS {
            assert_eq!(group_label(flags), name);
        }
    }

    #[test]
    fn a_server_can_turn_off_member_messages_without_affecting_bots() {
        let props: GuildProps = serde_json::from_value(json!({"features": ["MEMBER_DMS_DISABLED"]})).unwrap();
        let g = Guild { id: 1, member_dms_disabled: props.member_dms_disabled().unwrap(), ..Default::default() };
        let row = guild_switch(&g, false, &[]);
        assert_eq!(row.on, Some(false));
        assert!(row.main.is_none());
        let bots = guild_switch(&g, true, &[]);
        assert_eq!(bots.on, Some(true));
        assert!(matches!(bots.main, Some(Act::GuildDms { guild: 1, bots: true, allow: false })));
        assert_eq!(GuildProps::default().member_dms_disabled(), None);
    }
}
