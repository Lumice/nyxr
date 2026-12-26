//! Member-facing information, fetched only while this server's page is open.

use super::*;
use crate::canvas::{Canvas, Rect};
use crate::images::ImgReq;
use crate::view::Face;

fn messages(label: &str, g: Id, key: &str, restricted: &[Id], disabled: bool) -> Line {
    let allowed = !disabled && !restricted.contains(&g);
    let main = (!disabled).then(|| {
        let mut ids: Vec<_> = restricted.iter().filter(|id| **id != g).map(Id::to_string).collect();
        if allowed {
            ids.push(g.to_string());
        }
        Act::Do(Box::new(req("PATCH", "/users/@me/settings".into(), json!({key: ids}), "")))
    });
    let sub = if disabled { "Turned off by the server" } else { "" };
    Line { text: label.into(), sub: sub.into(), main, on: Some(allowed), ..Default::default() }
}

impl App {
    pub(crate) fn server_info(&self, a: &Admin) -> Listing {
        let g = a.guild;
        let Some(guild) = self.d.guild(g) else { return ("You left this server.".into(), vec![], vec![]) };
        let o = match &a.rows {
            Some(Ok(Rows::Overview(o))) => o,
            Some(Err(e)) => return (e.clone(), vec![("Retry", Act::Admin(g, Page::Info))], vec![]),
            _ => return ("Loading".into(), vec![], vec![]),
        };
        let has = |name| o.features.iter().any(|f| f == name);
        let mut rows = vec![];
        if let Some(c) =
            self.d.channels.get(&o.rules_channel_id).filter(|c| c.guild_id == g && c.has_text() && self.d.sees(c.id))
        {
            rows.push(Line {
                text: "Server rules".into(),
                sub: format!("#{}", c.name),
                acts: vec![("Read", Act::Open(c.id))],
                ..Default::default()
            });
        }
        if o.can_pick(&self.d, guild) {
            rows.push(Line {
                text: "Choose your roles".into(),
                acts: vec![("Choose", Act::Admin(g, Page::Choices))],
                ..Default::default()
            });
        }
        let level = o.verification_level.max(u8::from(has("DISCOVERABLE")));
        if let Some(label) = LEVELS.get(usize::from(level)) {
            rows.push(Line { text: "Who may write".into(), sub: (*label).into(), ..Default::default() });
        }
        if guild.owner != 0 {
            rows.push(Line { text: "Owner".into(), sub: self.d.user_name(guild.owner, g), ..Default::default() });
        }
        rows.push(heading("Allow direct messages from"));
        let s = &self.d.set;
        rows.push(messages("Other members", g, "restricted_guilds", &s.restricted_guilds, has("MEMBER_DMS_DISABLED")));
        rows.push(messages("Bots", g, "bot_restricted_guilds", &s.bot_restricted_guilds, false));
        rows.push(heading("Notifications"));
        rows.push(Line {
            text: "Mentions and mobile alerts".into(),
            acts: vec![("Change", Act::ServerAlerts(g))],
            ..Default::default()
        });
        (String::new(), vec![], rows)
    }

    pub(crate) fn info_header(&mut self, cv: &mut Canvas, a: &Admin, r: &mut Rect) {
        let Some(Ok(Rows::Overview(o))) = &a.rows else { return };
        let Some(g) = self.d.guild(a.guild) else { return };
        if r.h < self.px(260.0) {
            return;
        }
        let (name, count) = (g.name.clone(), g.count);
        let t = self.theme.clone();
        let gap = self.px(14.0);
        let mut x = r.x;
        let h = self.px(108.0).min(r.w / 4);
        if !o.banner.is_empty() && h > 0 {
            let at = Rect::new(x, r.y, h * 16 / 9, h);
            let url = format!("{}/banners/{}/{}.webp?size=512&animated=false", self.net.http.media, a.guild, o.banner);
            let req = ImgReq { url, w: at.w as u32, h: at.h as u32, animate: false };
            self.pic(cv, at, &req, self.px(t.shape.radius as f32));
            x = at.right() + gap;
        }
        let y = r.y + h / 2;
        self.txt(cv, &name, x, y - gap, r.right() - x, Face::Name, t.colors.bright);
        if let Some((online, members)) = count {
            let s = format!("{online} online, {members} members");
            self.txt(cv, &s, x, y + gap, r.right() - x, Face::Small, t.colors.muted);
        }
        r.y += h + gap;
        r.h -= h + gap;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_changes_just_one_server_and_respects_disabled_member_dms() {
        let change = |ids| messages("Bots", 2, "bot_restricted_guilds", ids, false);
        let Some(Act::Do(add)) = change(&[1, 3]).main else { panic!() };
        assert_eq!(add.body, json!({"bot_restricted_guilds":["1","3","2"]}));
        let Some(Act::Do(remove)) = change(&[1, 2, 3]).main else { panic!() };
        assert_eq!(remove.body, json!({"bot_restricted_guilds":["1","3"]}));
        let off = messages("Members", 2, "restricted_guilds", &[], true);
        assert!(off.main.is_none() && off.on == Some(false));
    }
}
