//! Less common server-wide controls. A change to history or access needs
//! a second click, with the consequence spelled out.

use super::*;

impl App {
    pub(crate) fn advanced_lines(&self, a: &Admin, g: &Guild) -> Listing {
        let id = g.id;
        let top = vec![("Back", Act::Admin(id, Page::Overview))];
        if !self.d.can(id, GUILD) {
            return ("You cannot change this server.".into(), vec![], vec![]);
        }
        let o = match &a.rows {
            Some(Ok(Rows::Overview(o))) => o,
            Some(Err(e)) => return (e.clone(), vec![("Retry", Act::Admin(id, Page::Advanced))], vec![]),
            _ => return ("Loading".into(), top, vec![]),
        };
        let patch = |body| req("PATCH", format!("/guilds/{id}"), body, "");
        let flag = |name, key, yes, no| o.feature_line(id, name, key, yes, no);
        let mut rows = vec![
            heading("Joining and privacy"),
            flag(
                "Pause invites",
                "INVITES_DISABLED",
                "Stop people joining through invite links?",
                "Allow people to join through invite links again?",
            ),
            flag(
                "Block new direct messages through this server",
                "MEMBER_DMS_DISABLED",
                "Stop members starting chats through this server?",
                "Allow members to start chats through this server?",
            ),
            heading("Content"),
        ];
        let age = if g.nsfw { "Remove the server's 18+ restriction?" } else { "Restrict this server to adults?" };
        rows.push(Line {
            text: "18+ server".into(),
            on: Some(g.nsfw),
            main: Some(sure(age.into(), patch(json!({"nsfw":!g.nsfw})))),
            ..Default::default()
        });
        let warn = o.content_warning_level == 1;
        let what = if warn {
            "Turn off the server content warning?"
        } else {
            "Show a content warning when entering this server?"
        };
        let set = patch(json!({"content_warning_level":u8::from(!warn)}));
        rows.push(Line {
            text: "Show a content warning".into(),
            on: Some(warn),
            main: Some(sure(what.into(), set)),
            ..Default::default()
        });
        if warn {
            let text = &o.content_warning_text;
            let edit = ask(
                "Content warning".into(),
                text,
                "Empty for the default warning",
                "content_warning_text",
                patch(json!({})),
            );
            rows.push(Line {
                text: "Warning text".into(),
                sub: if text.is_empty() { "Default".into() } else { text.clone() },
                acts: vec![("Edit", edit)],
                ..Default::default()
            });
        }
        rows.push(heading("For members without permission to read older messages"));
        let cutoff = iso_secs(&o.message_history_cutoff);
        let date = cutoff.map(|t| iso(crate::local(t).0 * 86400)[..10].to_string()).unwrap_or_default();
        let change = ask(
            "Share history from midnight on".into(),
            &date,
            "YYYY-MM-DD, today or yesterday",
            "message_history_cutoff",
            patch(json!({})),
        );
        let mut acts = vec![("Set date", change)];
        if cutoff.is_some() {
            let reset = patch(json!({"message_history_cutoff":null}));
            acts.push(("Clear", sure("Hide all history from members without history permission?".into(), reset)));
        }
        let sub = cutoff.map_or_else(|| "No history".into(), |t| format!("After {}", self.cfg.display.full_time(t)));
        rows.push(Line { text: "Message history".into(), sub, acts, ..Default::default() });
        rows.push(heading("Names and appearance"));
        rows.push(flag(
            "Allow spaces and capitals in text channel names",
            "TEXT_CHANNEL_FLEXIBLE_NAMES",
            "Allow spaces and capitals in channel names?",
            "Restrict new channel names to lowercase?",
        ));
        rows.push(flag(
            "Hide the owner's crown",
            "HIDE_OWNER_CROWN",
            "Hide the owner's crown?",
            "Show the owner's crown?",
        ));
        rows.push(heading("Copying to other servers"));
        rows.push(flag(
            "Allow copying emoji",
            "CLONE_EMOJI_ENABLED",
            "Let members copy emoji to other servers?",
            "Stop members copying emoji to other servers?",
        ));
        rows.push(flag(
            "Allow copying stickers",
            "CLONE_STICKER_ENABLED",
            "Let members copy stickers to other servers?",
            "Stop members copying stickers to other servers?",
        ));
        if self.d.me.id == g.owner {
            rows.push(heading("Moderation"));
            rows.push(Line {
                text: "Require two-factor authentication".into(),
                sub: "Change in Fluxer".into(),
                on: Some(o.mfa_level == 1),
                ..Default::default()
            });
        }
        ("Advanced settings".into(), top, rows)
    }

    pub(crate) fn share_history(&mut self, mut r: Req, date: String) {
        let Some(Popup::Admin(a)) = self.under.as_deref() else { return };
        if a.page != Page::Advanced || !self.d.can(a.guild, GUILD) {
            return;
        }
        let start = match cutoff(a.guild, &date, crate::now()) {
            Ok(t) => t,
            Err(e) => return self.say(e),
        };
        r.body["message_history_cutoff"] = json!(iso(start));
        let what = format!(
            "Let members without history permission read messages after {}?",
            self.cfg.display.full_time(start)
        );
        self.act(sure(what, r));
    }
}

fn cutoff(g: Id, date: &str, now: i64) -> Result<i64, &'static str> {
    let Some((t, _)) = crate::find::day(&date.to_lowercase()) else {
        return Err("Use YYYY-MM-DD, today or yesterday.");
    };
    if t < unix_secs(g) {
        return Err("Choose a date after the server was created.");
    }
    if t > now {
        return Err("Choose today or an earlier date.");
    }
    Ok(t)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_starts_at_a_real_midnight_during_the_servers_lifetime() {
        let today = crate::find::day("today").unwrap().0;
        let old = first_id(today - 3600);
        assert_eq!(cutoff(old, "today", today), Ok(today));
        assert!(cutoff(old, "yesterday", today).is_err());
        assert!(cutoff(old, "today", today - 1).is_err());
        assert!(cutoff(old, "2026-02-31", today).is_err());
    }
}
