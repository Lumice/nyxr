//! Permission to upload includes editing one's own emoji and stickers.

use super::*;
use crate::server::CREATE_EXPRESSIONS;

#[derive(Deserialize)]
struct Uploaded {
    #[serde(deserialize_with = "id")]
    id: Id,
    user: Option<User>,
}

/// Expression limits depend on server features, not the uploader's plan.
fn upload_limit(limits: &Value, features: &[String], sticker: bool) -> u64 {
    let key = if sticker { "sticker_max_size" } else { "emoji_max_size" };
    let stock = 512 * 1024;
    let (mut base, mut raised) = (stock, 0);
    for rule in limits["rules"].as_array().into_iter().flatten() {
        let filters = &rule["filters"];
        if filters["traits"].as_array().is_some_and(|v| !v.is_empty()) {
            continue;
        }
        let size = rule["overrides"][key].as_u64().unwrap_or(stock);
        let needed = filters["guildFeatures"].as_array().map_or(&[][..], Vec::as_slice);
        if needed.is_empty() {
            base = size;
        } else if needed.iter().all(|f| features.iter().any(|name| f == name)) {
            raised = raised.max(size);
        }
    }
    base.max(raised)
}

impl App {
    /// Only creators without Manage need the extra list of uploaders.
    pub(super) fn own_emoji(&self, guild: Id) {
        if self.d.can(guild, EXPRESSIONS) || !self.d.can(guild, CREATE_EXPRESSIONS) {
            return;
        }
        let me = self.d.me.id;
        self.net.side(move |h| {
            let rows = h.get::<Vec<Uploaded>>(&format!("/guilds/{guild}/emojis")).map(|all| {
                let mine = all.into_iter().filter(|e| e.user.as_ref().is_some_and(|u| u.id == me));
                Rows::OwnEmoji(mine.map(|e| e.id).collect())
            });
            Some(Ev::AdminRows { guild, page: Page::Emoji, rows })
        });
    }

    pub(super) fn emoji_lines(&self, a: &Admin, guild: &Guild) -> Listing {
        let g = guild.id;
        let create = self.d.can(g, CREATE_EXPRESSIONS);
        let manage = self.d.can(g, EXPRESSIONS);
        let mut top = vec![];
        if create {
            top.push(("Add emoji", Act::PickEmoji));
            top.push(("Add several", Act::PickManyEmoji));
        }
        let mut note = String::new();
        let mine = match &a.rows {
            Some(Ok(Rows::OwnEmoji(v))) => v.as_slice(),
            Some(Err(e)) => {
                note.clone_from(e);
                top.push(("Retry", Act::Admin(g, Page::Emoji)));
                &[]
            }
            _ => &[],
        };
        let rows = guild.emojis.iter().map(|e| {
            let mut acts = vec![];
            if manage || create && mine.contains(&e.id) {
                let path = format!("/guilds/{g}/emojis/{}", e.id);
                let name = ask(
                    format!("Rename {}", e.name),
                    &e.name,
                    "Letters, digits and _",
                    "emoji_name",
                    req("PATCH", path.clone(), json!({}), ""),
                );
                let del = sure(format!("Delete {} for everyone", e.name), req("DELETE", path, Value::Null, ""));
                acts = vec![("Rename", name), ("Delete", del)];
            }
            Line { text: e.name.clone(), emoji: Some(e.clone()), acts, ..Default::default() }
        });
        let mut all = Vec::new();
        if self.d.can(g, GUILD) {
            let hint = "Members can take them along to servers of their own.";
            all.push(self.feature_line(a, "CLONE_EMOJI_ENABLED", "Let others copy the emoji", hint));
        }
        all.extend(rows);
        (note, top, all)
    }

    pub(crate) fn pick_expression(&mut self, sticker: bool, many: bool) {
        let Some(Popup::Admin(a)) = &mut self.popup else { return };
        self.nonce += 1;
        let pick = self.nonce;
        a.expression_pick = pick;
        self.pick(many, move |n, d| Ev::Expression(pick, sticker, many, n, d));
    }

    pub(crate) fn upload_expression(&mut self, pick: u64, file: &str, data: &[u8], sticker: bool, many: bool) {
        let Some(Popup::Admin(a)) = &self.popup else { return };
        let g = a.guild;
        let page = if sticker { Page::Stickers } else { Page::Emoji };
        if a.page != page || a.expression_pick != pick || !self.d.can(g, CREATE_EXPRESSIONS) {
            return;
        }
        let Some(guild) = self.d.guild(g) else { return };
        let limit = upload_limit(&self.net.http.limits, &guild.features, sticker);
        if data.len() as u64 > limit {
            return self.say(format!("{file} is too large. Choose a picture up to {}.", crate::view::bytes(limit)));
        }
        let stem = file.rsplit_once('.').map_or(file, |f| f.0);
        let image = match data_url(file, data) {
            Ok(url) => url,
            Err(e) => return self.say(e),
        };
        let (mut name, title, field, mut r) = if sticker {
            let mut name = String::new();
            for c in stem.chars() {
                if name.encode_utf16().count() + c.len_utf16() > 30 {
                    break;
                }
                name.push(c);
            }
            let r = req("POST", format!("/guilds/{g}/stickers"), json!({"image":image,"tags":[]}), "Sticker added.");
            (name, "Name this sticker", "sticker_name", r)
        } else {
            let name = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).take(32).collect();
            let r = req("POST", format!("/guilds/{g}/emojis"), json!({"image":image}), "Emoji added.");
            (name, "Name this emoji", "emoji_name", r)
        };
        while name.encode_utf16().count() < 2 {
            name.push('_');
        }
        if many {
            r.body["name"] = json!(name);
            self.request(r);
        } else {
            self.over(Popup::Ask(Ask {
                title: title.into(),
                q: name,
                hint: "Name",
                field,
                req: r,
                pending_favorite: None,
            }));
            self.all();
        }
    }
}

pub(super) fn check_name(field: &str, q: &str) -> Result<(), &'static str> {
    match field {
        "emoji_name" if !(2..=32).contains(&q.len()) || !q.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') => {
            Err("Use 2 to 32 letters A to Z, digits or underscores.")
        }
        "sticker_name" if !(2..=30).contains(&q.encode_utf16().count()) => {
            Err("Use 2 to 30 characters for the sticker name.")
        }
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn upload_sizes_follow_server_features_only() {
        let limits = json!({"rules":[
            {"filters":{"guildFeatures":["LARGE"]},"overrides":{"emoji_max_size":800000}},
            {"filters":{"traits":["premium"]},"overrides":{"emoji_max_size":900000}},
            {"overrides":{"emoji_max_size":600000}}
        ]});
        assert_eq!(upload_limit(&limits, &[], false), 600000);
        assert_eq!(upload_limit(&limits, &["LARGE".into()], false), 800000);
        assert_eq!(upload_limit(&limits, &[], true), 512 * 1024);
    }

    #[test]
    fn expression_names_have_different_limits() {
        assert!(check_name("emoji_name", "wave_2").is_ok());
        assert!(check_name("emoji_name", "Big wave").is_err());
        assert!(check_name("emoji_name", &"a".repeat(33)).is_err());
        assert!(check_name("sticker_name", "Big wave").is_ok());
        assert!(check_name("sticker_name", "z").is_err());
        assert!(check_name("sticker_name", &"a".repeat(31)).is_err());
    }
}
