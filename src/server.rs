//! A server's own settings: who may write, the media filter, default
//! notifications, where joins are announced, its own invite link and its
//! stickers.

use crate::admin::*;
use crate::app::*;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;
use serde_json::{json, Value};

mod advanced;
mod appearance;
pub(crate) use appearance::Art;
mod choices;
pub(crate) use choices::Edit;
mod info;

/// The permission to add stickers, and to change one's own.
pub const CREATE_EXPRESSIONS: u8 = 43;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Overview {
    #[serde(deserialize_with = "nul")]
    self_assignable_role_sections: Vec<choices::Section>,
    #[serde(deserialize_with = "oid")]
    content_warning_level: u64,
    #[serde(deserialize_with = "nul")]
    content_warning_text: String,
    #[serde(deserialize_with = "nul")]
    message_history_cutoff: String,
    #[serde(deserialize_with = "oid")]
    mfa_level: u64,
    #[serde(skip)]
    draft: Option<choices::Section>,
    #[serde(skip)]
    problem: String,
    #[serde(deserialize_with = "nul")]
    banner: String,
    #[serde(deserialize_with = "nul")]
    icon: String,
    #[serde(deserialize_with = "nul")]
    splash: String,
    #[serde(deserialize_with = "nul")]
    embed_splash: String,
    #[serde(deserialize_with = "oid")]
    splash_card_alignment: u64,
    #[serde(deserialize_with = "oid")]
    rules_channel_id: Id,
    #[serde(deserialize_with = "oid")]
    system_channel_id: Id,
    #[serde(deserialize_with = "nul")]
    pub(crate) system_channel_flags: u64,
    #[serde(deserialize_with = "nul")]
    default_message_notifications: u8,
    #[serde(deserialize_with = "nul")]
    verification_level: u8,
    #[serde(deserialize_with = "nul")]
    explicit_content_filter: u8,
    #[serde(deserialize_with = "nul")]
    features: Vec<String>,
    /// The server's own invite code, where it may have one.
    #[serde(skip)]
    vanity: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Vanity {
    #[serde(deserialize_with = "nul")]
    code: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Sticker {
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
    #[serde(deserialize_with = "nul")]
    description: String,
    #[serde(deserialize_with = "nul")]
    tags: Vec<String>,
    animated: bool,
    #[serde(deserialize_with = "nul")]
    user: User,
}

const LEVELS: [&str; 4] = [
    "Anyone",
    "Those with a verified email address",
    "Verified, with an account at least 5 minutes old",
    "Verified, and a member for at least 10 minutes",
];

const FILTERS: [&str; 3] = ["Scan nothing", "Scan what members without a role send", "Scan what everyone sends"];

impl Sticker {
    // Fluxer clears missing descriptions and tags, even on PATCH.
    fn fields(&self) -> Value {
        json!({"name":self.name, "description":(!self.description.is_empty()).then_some(&self.description),
            "tags":self.tags})
    }

    fn changed(&self, before: &Value, field: &str, value: Value) -> Result<Value, String> {
        let mut current = self.fields();
        if current[field] != before[field] {
            return Err("The sticker changed elsewhere. Check it and try again.".into());
        }
        current[field] = value;
        Ok(current)
    }
}

impl Overview {
    fn feature_line(&self, g: Id, text: &str, feature: &'static str, enable: &str, disable: &str) -> Line {
        let on = self.features.iter().any(|f| f == feature);
        let question = if on { disable } else { enable };
        let items = vec![(question.into(), Act::GuildFeature(g, feature, !on)), ("Cancel".into(), Act::Close)];
        Line { text: text.into(), on: Some(on), main: Some(Act::More(items)), ..Default::default() }
    }
}

impl App {
    /// This endpoint replaces every feature. Read the current set on the
    /// serial queue so two quick changes don't undo one another.
    pub(crate) fn guild_feature(&self, g: Id, feature: &'static str, enabled: bool) {
        if !self.d.can(g, GUILD) || feature == "SELF_ASSIGNABLE_ROLES_ENABLED" && !self.d.can(g, ROLES) {
            return;
        }
        let page = self.admin_page();
        self.net.job(move |h| {
            let path = format!("/guilds/{g}");
            let update = h.get::<Overview>(&path).and_then(|o| {
                let mut features = o.features;
                if features.iter().any(|f| f == feature) == enabled {
                    return Ok("");
                }
                if enabled {
                    features.push(feature.into());
                } else {
                    features.retain(|f| f != feature);
                }
                h.call("PATCH", &path, Some(json!({"features":features}))).map(|_| "")
            });
            Some(Ev::Done(page, update))
        });
    }

    pub fn fetch_overview(&self, guild: Id, page: Page) {
        self.net.side(move |h| {
            let rows = h.get::<Overview>(&format!("/guilds/{guild}")).and_then(|mut o| {
                if page == Page::Overview && o.features.iter().any(|f| f == "VANITY_URL") {
                    o.vanity = h.get::<Vanity>(&format!("/guilds/{guild}/vanity-url"))?.code;
                }
                Ok(Rows::Overview(Box::new(o)))
            });
            Some(Ev::AdminRows { guild, page, rows })
        });
    }

    pub fn fetch_stickers(&self, guild: Id, page: Page) {
        self.net.side(move |h| {
            let rows = h.get(&format!("/guilds/{guild}/stickers")).map(Rows::Stickers);
            Some(Ev::AdminRows { guild, page, rows })
        });
    }

    pub fn overview_lines(&self, a: &Admin) -> Listing {
        let g = a.guild;
        let o = match &a.rows {
            Some(Ok(Rows::Overview(o))) => o,
            Some(Err(e)) => return (e.clone(), vec![], vec![]),
            _ => return ("Loading".into(), vec![], vec![]),
        };
        let edit = |b: Value| Act::Do(Box::new(req("PATCH", format!("/guilds/{g}"), b, "")));
        let head = |s: &str| Line { text: s.into(), head: true, ..Default::default() };
        let switch = |s: &str, on: bool, act: Option<Act>| Line {
            text: s.into(),
            on: Some(on),
            main: act,
            ..Default::default()
        };
        let mut v = vec![head("New members")];
        let chan = self.d.channels.get(&o.system_channel_id);
        v.push(Line {
            text: "Announced in".into(),
            sub: chan.map_or("no channel".into(), |c| format!("{}{}", c.mark(), c.name)),
            acts: vec![("Change", Act::Admin(g, Page::SystemChannel))],
            ..Default::default()
        });
        let joins = o.system_channel_flags & 1 == 0;
        let flags = o.system_channel_flags ^ 1;
        let set = req("PATCH", format!("/guilds/{g}"), json!({"system_channel_flags": flags}), "");
        v.push(switch("Say when someone joins", joins, Some(Act::Do(Box::new(set.changing(Change::Joins(joins)))))));
        v.push(head("Notify members of"));
        for (n, name) in [(0, "All messages"), (1, "Only mentions")] {
            let on = o.default_message_notifications == n;
            v.push(switch(name, on, Some(edit(json!({"default_message_notifications": n})))));
        }
        v.push(head("Who may write"));
        // A server people can find has to ask for something.
        let found = o.features.iter().any(|f| f == "DISCOVERABLE");
        for (n, name) in LEVELS.iter().enumerate() {
            let act = (!found || n > 0).then(|| edit(json!({"verification_level": n})));
            v.push(switch(name, usize::from(o.verification_level) == n, act));
        }
        v.push(head("Explicit media"));
        for (n, name) in FILTERS.iter().enumerate() {
            let on = if found { n == 2 } else { usize::from(o.explicit_content_filter) == n };
            v.push(switch(name, on, (!found).then(|| edit(json!({"explicit_content_filter": n})))));
        }
        if o.features.iter().any(|f| f == "VANITY_URL") {
            v.push(head("The server's own invite link"));
            let path = format!("/guilds/{g}/vanity-url");
            let link = format!("{}/{}", self.net.http.invite, o.vanity);
            let (text, some) = match o.vanity.as_str() {
                "" => ("None".to_string(), false),
                _ if self.cfg.streamer => ("Hidden invite".to_string(), false),
                _ => (link.clone(), true),
            };
            let r = req("PATCH", path.clone(), json!({}), "Invite link changed.");
            let hint = "Letters, digits and -";
            let was = if self.cfg.streamer { "" } else { &o.vanity };
            let mut acts = vec![("Change", ask("Invite link ends with".into(), was, hint, "code", r))];
            if some {
                acts.insert(0, ("Copy", Act::CopyText(link)));
            }
            if !o.vanity.is_empty() {
                let r = req("PATCH", path, json!({"code": null}), "Invite link removed.");
                let name = self.d.guild(g).map_or("", |guild| guild.name.as_str());
                acts.push(("Remove", sure(format!("Remove the invite link for {name}?"), r)));
            }
            v.push(Line { text, acts, ..Default::default() });
        }
        let mut top =
            vec![("Appearance", Act::Admin(g, Page::Appearance)), ("Advanced", Act::Admin(g, Page::Advanced))];
        if o.sections_allowed(&self.d, g) {
            top.push(("Role sections", Act::Admin(g, Page::Sections)));
        }
        (String::new(), top, v)
    }

    /// Where joins can be announced.
    pub fn system_channels(&self, g: Id) -> Listing {
        let pick =
            |id: Value| Act::Do(Box::new(req("PATCH", format!("/guilds/{g}"), json!({"system_channel_id": id}), "")));
        let all = crate::view::guild_rows(&self.d, g, &Default::default(), 0);
        let mut rows = vec![Line { text: "No channel".into(), main: Some(pick(Value::Null)), ..Default::default() }];
        rows.extend(all.into_iter().filter(|id| matches!(self.d.channels[id].kind, 0 | 5)).map(|id| {
            let c = &self.d.channels[&id];
            let main = Some(pick(json!(id.to_string())));
            Line { text: format!("{}{}", c.mark(), c.name), main, ..Default::default() }
        }));
        ("Where are new members announced?".into(), vec![("Back", Act::Admin(g, Page::Overview))], rows)
    }

    pub(crate) fn edit_sticker(&mut self, r: Req, field: &'static str, value: Value) {
        self.popup = self.under.take().map(|p| *p);
        self.all();
        if r.body[field] == value {
            return;
        }
        let page = self.admin_page();
        self.net.job(move |h| {
            let (path, id) = r.path.rsplit_once('/')?;
            let id = id.parse::<Id>().ok()?;
            let result = h.get::<Vec<Sticker>>(path).and_then(|list| {
                let current = list.iter().find(|s| s.id == id).ok_or("This sticker was deleted.")?;
                let body = current.changed(&r.body, field, value)?;
                h.call("PATCH", &r.path, Some(body)).map(|_| "")
            });
            Some(Ev::Done(page, result))
        });
    }

    pub fn sticker_lines(&self, a: &Admin) -> Listing {
        let g = a.guild;
        let mut top = Vec::new();
        if self.d.can(g, CREATE_EXPRESSIONS) {
            top.push(("Add sticker", Act::PickSticker));
        }
        let list = match &a.rows {
            Some(Ok(Rows::Stickers(v))) => v,
            Some(Err(e)) => return (e.clone(), top, vec![]),
            _ => return ("Loading".into(), top, vec![]),
        };
        let rows: Vec<Line> = list
            .iter()
            .map(|s| {
                let mine = s.user.id == self.d.me.id;
                let may = self.d.can(g, EXPRESSIONS) || mine && self.d.can(g, CREATE_EXPRESSIONS);
                let mut acts = Vec::new();
                if may {
                    let path = format!("/guilds/{g}/stickers/{}", s.id);
                    let edit = || req("PATCH", path.clone(), s.fields(), "");
                    let title = |what: &str| format!("{what} {}", s.name);
                    acts.push(("Rename", ask(title("Rename"), &s.name, "Sticker name", "sticker_name", edit())));
                    let about = ask(title("Describe"), &s.description, "Empty for none", "description", edit());
                    acts.push(("Describe", about));
                    let tags = ask(title("Tags of"), &s.tags.join(", "), "Words, with commas", "tags", edit());
                    acts.push(("Tags", tags));
                    let del = req("DELETE", path, Value::Null, "");
                    acts.push(("Delete", sure(format!("Delete {} for everyone", s.name), del)));
                }
                let sub = [s.tags.join(", "), s.description.clone()];
                let sub = sub.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" - ");
                let picture = Emoji { id: s.id, name: s.name.clone(), animated: s.animated };
                Line { text: s.name.clone(), sub, emoji: Some(picture), sticker: true, acts, ..Default::default() }
            })
            .collect();
        let note = if rows.is_empty() { "There are no stickers.".into() } else { String::new() };
        (note, top, rows)
    }
}

/// Sticker tags as they are typed: at most ten words or phrases.
pub fn tags(s: &str) -> Vec<String> {
    let tags = s.split(',').map(str::trim).filter(|t| !t.is_empty());
    tags.map(|t| t.chars().take(30).collect()).take(10).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn sticker_rename_keeps_new_tags_and_detects_a_concurrent_rename() {
        use super::*;
        let mut s = Sticker { name: "First".into(), ..Default::default() };
        let before = s.fields();
        s.tags.push("new".into());
        assert_eq!(
            s.changed(&before, "name", json!("Second")).unwrap(),
            json!({"name":"Second", "description":null, "tags":["new"]})
        );
        s.name = "Third".into();
        assert!(s.changed(&before, "name", json!("Second")).is_err());
    }

    #[test]
    fn tags_are_split_and_cut() {
        assert_eq!(super::tags(" wave, ,hello there,"), ["wave", "hello there"]);
        assert_eq!(super::tags(&"a,".repeat(20)).len(), 10);
        assert_eq!(super::tags(&"x".repeat(40))[0].len(), 30);
    }
}
