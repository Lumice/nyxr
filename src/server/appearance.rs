//! Server artwork uses the same media host and file picker as profiles.

use super::*;
use crate::canvas::{Canvas, Rect};
use crate::images::ImgReq;
use crate::view::Face;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Art {
    Icon,
    Banner,
    Invite,
    Card,
}

impl Art {
    fn parts(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Icon => ("Icon", "icon", "icons"),
            Self::Banner => ("Banner", "banner", "banners"),
            Self::Invite => ("Invite background", "splash", "splashes"),
            Self::Card => ("Invite preview", "embed_splash", "embed-splashes"),
        }
    }

    fn offered(self, o: &Overview) -> bool {
        let needed = match self {
            Self::Icon => return true,
            Self::Banner => "BANNER",
            Self::Invite | Self::Card => "INVITE_SPLASH",
        };
        o.features.iter().any(|f| f == needed)
    }

    fn hash(self, o: &Overview) -> &str {
        match self {
            Self::Icon => &o.icon,
            Self::Banner => &o.banner,
            Self::Invite => &o.splash,
            Self::Card => &o.embed_splash,
        }
    }
}

const ALL: [Art; 4] = [Art::Icon, Art::Banner, Art::Invite, Art::Card];

impl App {
    pub(crate) fn pick_art(&mut self, kind: Art) {
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        if a.page != Page::Appearance || !self.d.can(a.guild, GUILD) {
            return;
        }
        a.picking = a.guild;
        let receive: fn(String, Vec<u8>) -> Ev = match kind {
            Art::Icon => |n, d| Ev::ServerArt(Art::Icon, n, d),
            Art::Banner => |n, d| Ev::ServerArt(Art::Banner, n, d),
            Art::Invite => |n, d| Ev::ServerArt(Art::Invite, n, d),
            Art::Card => |n, d| Ev::ServerArt(Art::Card, n, d),
        };
        self.pick(false, receive);
    }

    pub(crate) fn art_picked(&mut self, kind: Art, file: String, data: Vec<u8>) {
        let Some(Popup::Admin(a)) = &self.popup else { return };
        let Some(Ok(Rows::Overview(o))) = &a.rows else { return };
        if a.page != Page::Appearance || a.picking != a.guild || !self.d.can(a.guild, GUILD) || !kind.offered(o) {
            return;
        }
        let (title, key, _) = kind.parts();
        let image = match data_url(&file, &data) {
            Ok(url) => url,
            Err(e) => return self.say(e),
        };
        let name = self.d.guild(a.guild).map_or("", |g| g.name.as_str());
        let what = format!("Use {file} as the {} for {name}?", title.to_lowercase());
        let r = req("PATCH", format!("/guilds/{}", a.guild), json!({key:image}), "Server picture updated.");
        self.act(sure(what, r));
    }

    pub(crate) fn art_lines(&self, a: &Admin, g: &Guild) -> Listing {
        let id = g.id;
        let top = vec![("Back", Act::Admin(id, Page::Overview))];
        if !self.d.can(id, GUILD) {
            return ("You cannot change this server.".into(), vec![], vec![]);
        }
        let o = match &a.rows {
            Some(Ok(Rows::Overview(o))) => o,
            Some(Err(e)) => return (e.clone(), vec![("Retry", Act::Admin(id, Page::Appearance))], vec![]),
            _ => return ("Loading".into(), top, vec![]),
        };
        let patch = |body| req("PATCH", format!("/guilds/{id}"), body, "");
        let rename = ask("Rename server".into(), &g.name, "Server name", "name", patch(json!({})));
        let mut rows = vec![Line { text: g.name.clone(), acts: vec![("Rename", rename)], ..Default::default() }];
        for kind in ALL.into_iter().filter(|k| k.offered(o)) {
            let (title, key, _) = kind.parts();
            let mut acts = vec![("Choose picture", Act::ServerArt(kind))];
            if !kind.hash(o).is_empty() {
                let question = format!("Remove the {} from {}?", title.to_lowercase(), g.name);
                acts.push(("Remove", sure(question, patch(json!({key:null})))));
            }
            rows.push(Line { text: title.into(), acts, ..Default::default() });
        }
        if Art::Banner.offered(o) {
            rows.push(o.feature_line(
                id,
                "Show the banner separately",
                "DETACHED_BANNER",
                "Show the banner separately?",
                "Show the banner behind the name?",
            ));
        }
        if Art::Invite.offered(o) {
            let acts = [("Left", 1), ("Centre", 0), ("Right", 2)]
                .map(|(label, n)| (label, Act::Do(Box::new(patch(json!({"splash_card_alignment":n}))))));
            let chosen = [1, 0, 2].iter().position(|n| *n == o.splash_card_alignment);
            rows.push(Line { text: "Invite card position".into(), acts: acts.into(), chosen, ..Default::default() });
        }
        ("Server appearance".into(), top, rows)
    }

    pub(crate) fn art_header(&mut self, cv: &mut Canvas, a: &Admin, r: &mut Rect) {
        let Some(Ok(Rows::Overview(o))) = &a.rows else { return };
        if r.h < self.px(330.0) || r.w < self.px(400.0) || !self.d.can(a.guild, GUILD) {
            return;
        }
        let shown: Vec<_> = ALL.into_iter().filter(|k| k.offered(o) && !k.hash(o).is_empty()).collect();
        if shown.is_empty() {
            return;
        }
        let gap = self.px(12.0);
        let width = (r.w + gap) / shown.len() as i32 - gap;
        let h = self.px(90.0).min(width * 9 / 16);
        let t = self.theme.clone();
        let mut x = r.x;
        for kind in shown {
            let (title, _, base) = kind.parts();
            let url =
                format!("{}/{base}/{}/{}.webp?size=512&animated=false", self.net.http.media, a.guild, kind.hash(o));
            let w = if kind == Art::Icon { h } else { h * 16 / 9 };
            let at = Rect::new(x, r.y, w, h);
            self.pic(cv, at, &ImgReq { url, w: w as u32, h: h as u32, animate: false }, self.px(t.shape.radius as f32));
            self.txt(cv, title, x, at.bottom() + gap, width, Face::Small, t.colors.muted);
            x += w + gap;
        }
        r.y += h + gap * 3;
        r.h -= h + gap * 3;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_supported_images_are_offered() {
        let mut o = Overview::default();
        assert!(Art::Icon.offered(&o));
        assert!(!Art::Banner.offered(&o) && !Art::Invite.offered(&o));
        o.features.push("INVITE_SPLASH".into());
        assert!(Art::Card.offered(&o) && Art::Invite.offered(&o));
        assert!(!Art::Banner.offered(&o));
    }
}
