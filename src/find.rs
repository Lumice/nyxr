//! What is typed into the search field: the filters in it, what they ask Fluxer
//! for, and what is offered while typing.

use crate::app::{Act, App, Data, KeyIn, K};
use crate::canvas::{Canvas, Rect};
use crate::model::{first_id, iso, iso_secs, Channel, Id, User};
use crate::view::Face;
use serde_json::{json, Value};

mod tools;
pub use tools::{Sort, Tool};

/// Each filter, what it is about, and the field it fills. One with a second field
/// can also leave out, with "-" before it.
type Filter = (&'static str, &'static str, &'static str, &'static str);

const FILTERS: [Filter; 17] = [
    ("from", "who wrote it", "author_id", "exclude_author_id"),
    ("in", "a channel", "channel_ids", "exclude_channel_id"),
    ("has", "image, link, file ...", "has", "exclude_has"),
    ("mentions", "who is named in it", "mentions", "exclude_mentions"),
    ("before", "a date", "max_id", ""),
    ("after", "a date", "min_id", ""),
    ("on", "a date", "min_id", ""),
    ("pinned", "true or false", "pinned", ""),
    ("link", "a site, such as example.org", "link_hostname", "exclude_link_hostname"),
    ("filename", "the name of a file", "attachment_filename", "exclude_attachment_filename"),
    ("ext", "png, pdf ...", "attachment_extension", "exclude_attachment_extension"),
    ("during", "a date or date..date", "min_id", ""),
    ("author-type", "user, bot or webhook", "author_type", "exclude_author_type"),
    ("embed-type", "kind of preview", "embed_type", "exclude_embed_type"),
    ("embed-provider", "who made a preview", "embed_provider", "exclude_embed_provider"),
    ("sort", "timestamp or relevance", "sort_by", ""),
    ("order", "newest or oldest first", "sort_order", ""),
];

/// What a message can have, in Fluxer's words and in others.
const HAS: [(&str, &str); 9] = [
    ("image", ""),
    ("video", ""),
    ("sound", ""),
    ("file", ""),
    ("link", ""),
    ("embed", "a preview"),
    ("sticker", ""),
    ("poll", ""),
    ("forward", "a forwarded message"),
];

const AUTHORS: [(&str, &str); 3] = [("user", ""), ("bot", ""), ("webhook", "")];
const EMBEDS: [(&str, &str); 4] = [("image", ""), ("video", ""), ("sound", ""), ("article", "")];
const SORT: [(&str, &str); 2] = [("timestamp", "by date"), ("relevance", "best matches first")];

/// The most lines that are offered.
const MOST: usize = 8;
const VIEW: u8 = 10;

/// A line of the list under the field.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub label: String,
    pub about: String,
    /// What takes the place of the last word.
    put: String,
    recent: bool,
}

/// The words of a search. Quotes hold several together.
fn words(q: &str) -> Vec<&str> {
    let (mut out, mut from, mut quoted) = (Vec::new(), 0, false);
    for (i, c) in q.char_indices() {
        quoted ^= c == '"';
        if c.is_whitespace() && !quoted {
            out.push(&q[from..i]);
            from = i + c.len_utf8();
        }
    }
    out.push(&q[from..]);
    out
}

/// "from:mira" as whether it leaves out, its filter and its value.
fn filter(word: &str) -> Option<(bool, &'static Filter, String)> {
    let (key, value) = word.split_once(':')?;
    let not = key.starts_with('-');
    let key = key.strip_prefix('-').unwrap_or(key).to_lowercase();
    let f = FILTERS.iter().find(|f| f.0 == key && !(not && f.3.is_empty()))?;
    Some((not, f, value.replace('"', "")))
}

/// When a day begins and ends here, for a date or "today".
pub(crate) fn day(s: &str) -> Option<(i64, i64)> {
    let today = crate::local(crate::now()).0;
    let n = match s {
        "today" => today,
        "yesterday" => today - 1,
        _ => {
            let at = iso_secs(&format!("{s}T00:00:00Z"))?;
            // There is no 31st of February, and nothing may stand after the date.
            iso(at).strip_suffix("T00:00:00.000Z").filter(|d| *d == s)?;
            at / 86400
        }
    };
    let midnight = |n: i64| {
        let mut t = n * 86400;
        // Twice, for days on which the clocks change.
        for _ in 0..2 {
            let (d, h, m, ..) = crate::local(t);
            t += (n - d) * 86400 - i64::from(h) * 3600 - i64::from(m) * 60;
        }
        t
    };
    Some((midnight(n), midnight(n + 1)))
}

fn add(b: &mut Value, field: &str, v: Value) {
    match b[field].as_array_mut() {
        Some(a) if a.contains(&v) => {}
        Some(a) => a.push(v),
        None => b[field] = json!([v]),
    }
}

/// Turns `from:mira in:general has:image words` into a request.
pub fn body(d: &Data, q: &str, guild: Id, chan: Id) -> Result<Value, String> {
    let mut b = json!({"hits_per_page": 25, "scope": "current", "context_channel_id": chan.to_string()});
    if guild != 0 {
        b["context_guild_id"] = json!(guild.to_string());
    }
    let mut plain = Vec::new();
    for w in words(q).into_iter().filter(|w| !w.is_empty()) {
        let Some((not, f, value)) = filter(w).filter(|f| !f.2.trim_matches(['@', '#', ' ']).is_empty()) else {
            match w.strip_prefix('"').and_then(|w| w.strip_suffix('"')).filter(|w| !w.trim().is_empty()) {
                Some(phrase) => add(&mut b, "exact_phrases", json!(phrase)),
                None => plain.push(w),
            }
            continue;
        };
        let low = value.trim_start_matches(['@', '#']).to_lowercase();
        let field = if not { f.3 } else { f.2 };
        match f.0 {
            "mentions" if !not && matches!(&*low, "everyone" | "here") => b["mention_everyone"] = json!(true),
            "from" | "mentions" => {
                let ids = d.people_called(&value, guild);
                if ids.is_empty() {
                    return Err(format!("nyxr hasn't seen anyone called {value} yet."));
                }
                ids.into_iter().take(20).for_each(|id| add(&mut b, field, json!(id.to_string())));
            }
            "in" => {
                let here =
                    |c: &&Channel| c.guild_id == guild && c.has_text() && d.chan_name(c.id).to_lowercase() == low;
                let mut ids: Vec<Id> = d.channels.values().filter(here).map(|c| c.id).collect();
                ids.sort_unstable();
                if ids.is_empty() {
                    return Err(format!("There is no channel called {value} here."));
                }
                ids.into_iter().for_each(|id| add(&mut b, field, json!(id.to_string())));
            }
            "has" | "author-type" | "embed-type" => {
                let allowed: &[_] = match f.0 {
                    "has" => &HAS,
                    "author-type" => &AUTHORS,
                    _ => &EMBEDS,
                };
                if low.split(',').all(|v| allowed.iter().any(|a| a.0 == v)) {
                    for v in low.split(',') {
                        add(&mut b, field, json!(if v == "forward" { "snapshot" } else { v }));
                    }
                } else {
                    plain.push(w);
                }
            }
            "sort" if SORT.iter().any(|s| s.0 == low) => b[field] = json!(low),
            "sort" => plain.push(w),
            "before" | "after" | "on" | "during" => {
                let date = |s: &str| day(s).ok_or("Write a date as 2026-12-31, today or yesterday.");
                if let Some((a, z)) = low.split_once("..") {
                    let (start, end) = (date(a)?.0, date(z)?.1);
                    if start >= end {
                        return Err("Put the earlier date first.".into());
                    }
                    b["min_id"] = json!(first_id(start).to_string());
                    b["max_id"] = json!(first_id(end).saturating_sub(1).to_string());
                } else {
                    let (start, end) = date(&low)?;
                    if f.0 != "after" {
                        let last = first_id(if f.0 == "before" { start } else { end }).saturating_sub(1);
                        b["max_id"] = json!(last.to_string());
                    }
                    if f.0 != "before" {
                        b["min_id"] = json!(first_id(if f.0 == "after" { end } else { start }).to_string());
                    }
                }
            }
            "pinned" => match &*low {
                "true" | "yes" | "1" => b[field] = json!(true),
                "false" | "no" | "0" => b[field] = json!(false),
                _ => return Err("pinned: takes true or false.".into()),
            },
            "order" => match &*low {
                "oldest" | "asc" => b[field] = json!("asc"),
                "newest" | "desc" => b[field] = json!("desc"),
                _ => return Err("order: takes newest or oldest.".into()),
            },
            "ext" => add(&mut b, field, json!(low.trim_start_matches('.'))),
            _ => add(&mut b, field, json!(value.trim())),
        }
    }
    if !plain.is_empty() {
        b["content"] = json!(plain.join(" "));
    }
    Ok(b)
}

impl Data {
    /// Everyone with this name. "@" before it asks for the one account that has it
    /// for a username, if there is one.
    fn people_called(&self, name: &str, guild: Id) -> Vec<Id> {
        if name.eq_ignore_ascii_case("@me") {
            return vec![self.me.id];
        }
        let low = name.trim_start_matches('@').to_lowercase();
        if name.starts_with('@') {
            if let Some(u) = self.users.values().find(|u| u.username.to_lowercase() == low) {
                return vec![u.id];
            }
        }
        let named = |u: &&User| {
            [&u.username, &u.global_name].iter().any(|n| n.to_lowercase() == low)
                || self.user_name(u.id, guild).to_lowercase() == low
        };
        let mut ids: Vec<Id> = self.users.values().filter(named).map(|u| u.id).collect();
        ids.sort_unstable();
        ids
    }

    /// What to offer for the last word of a search.
    pub fn offers(&self, q: &str, guild: Id, chan: Id) -> Vec<Offer> {
        let last = words(q).pop().unwrap_or_default();
        let Some((not, f, value)) = filter(last) else {
            let (minus, start) = last.strip_prefix('-').map_or(("", last), |s| ("-", s));
            let start = start.to_lowercase();
            let fits = |f: &&Filter| {
                f.0.starts_with(&start) && !(minus == "-" && f.3.is_empty()) && !(guild == 0 && f.0 == "in")
            };
            let one = |f: &Filter| {
                let put = format!("{minus}{}:", f.0);
                Offer { recent: false, label: put.clone(), about: f.1.into(), put }
            };
            return FILTERS.iter().filter(fits).map(one).collect();
        };
        let low = value.trim_start_matches(['@', '#']).to_lowercase();
        let key = format!("{}{}", if not { "-" } else { "" }, f.0);
        let one = |label: String, about: String, v: &str| {
            let v = if v.contains(char::is_whitespace) { format!("\"{v}\"") } else { v.to_string() };
            Offer { recent: false, label, about, put: format!("{key}:{v} ") }
        };
        let fixed = |all: &[(&str, &str)]| -> Vec<Offer> {
            let fits = all.iter().filter(|v| v.0.starts_with(&low));
            fits.map(|v| one(v.0.into(), v.1.into(), v.0)).collect()
        };
        match f.0 {
            "from" | "mentions" => {
                let ids: Vec<Id> = match self.guild(guild) {
                    Some(g) => g.members.keys().copied().collect(),
                    None => self
                        .channels
                        .get(&chan)
                        .map_or(vec![], |c| c.recipients.iter().map(|u| u.id).chain([self.me.id]).collect()),
                };
                let mut found: Vec<(bool, String, &str, Id)> = ids
                    .into_iter()
                    .filter_map(|id| {
                        let (n, u) = (self.user_name(id, guild), self.users.get(&id)?.username.as_str());
                        let (a, b) = (n.to_lowercase(), u.to_lowercase());
                        let starts = a.starts_with(&low) || b.starts_with(&low);
                        (starts || a.contains(&low)).then_some((!starts, n, u, id))
                    })
                    .collect();
                found.sort_by_key(|f| (f.0, f.1.to_lowercase(), f.3));
                found.dedup_by_key(|f| f.3);
                let everyone = f.0 == "mentions" && !not && guild != 0 && "everyone".starts_with(&low);
                let all = everyone.then(|| one("everyone".into(), String::new(), "everyone"));
                let me = "me".starts_with(&low).then(|| one("@me".into(), "your account".into(), "@me"));
                let people = found.into_iter().take(MOST - usize::from(everyone) - usize::from(me.is_some()));
                people.map(|(_, n, u, _)| one(n, format!("@{u}"), &format!("@{u}"))).chain(all).chain(me).collect()
            }
            "in" if guild != 0 => {
                let mut found: Vec<&Channel> = self
                    .channels
                    .values()
                    .filter(|c| c.guild_id == guild && c.has_text() && c.name.to_lowercase().contains(&low))
                    .filter(|c| c.is_thread() || self.can_in(c.id, VIEW))
                    .collect();
                found.sort_by_key(|c| (!c.name.to_lowercase().starts_with(&low), c.is_thread(), c.position, c.id));
                let line = |c: &Channel| one(format!("{}{}", c.mark(), c.name), String::new(), &c.name);
                found.into_iter().take(MOST).map(line).collect()
            }
            "has" => fixed(&HAS),
            "author-type" => fixed(&AUTHORS),
            "embed-type" => fixed(&EMBEDS),
            "sort" => fixed(&SORT),
            "before" | "after" | "on" | "during" => {
                let mut v = fixed(&[("today", ""), ("yesterday", "")]);
                // A date in this year is most of the typing.
                let year = crate::local(crate::now()).5;
                if low.is_empty() {
                    v.push(Offer {
                        recent: false,
                        label: format!("{year}-"),
                        about: "year, month and day: 2026-12-31".into(),
                        put: format!("{key}:{year}-"),
                    });
                }
                v
            }
            "pinned" => fixed(&[("true", ""), ("false", "")]),
            "order" => fixed(&[("newest", ""), ("oldest", "")]),
            "ext" => fixed(&["png", "jpg", "gif", "mp4", "mp3", "pdf", "zip", "txt"].map(|e| (e, ""))),
            _ => vec![],
        }
    }
}

impl App {
    /// Renews what is offered after the text of the search changed.
    pub fn offer(&mut self) {
        let (guild, chan) = (self.guild_of(self.chan), self.chan);
        let Some(s) = &self.search else { return };
        let asked = s.done.as_deref() == Some(s.q.trim());
        let on = s.focus && !asked;
        let mut offers = if on { self.d.offers(&s.q, guild, chan) } else { vec![] };
        let last = words(&s.q).pop().and_then(filter);
        // A name that is still being typed is worth nothing by itself, so the first
        // line is chosen for it. Anything else waits for an arrow key.
        let half = last.as_ref().is_some_and(|(_, f, v)| match f.0 {
            _ if v.is_empty() => false,
            "from" | "mentions" => self.d.people_called(v, guild).is_empty(),
            "in" | "has" | "author-type" | "embed-type" | "sort" | "during" | "before" | "after" | "on" | "pinned"
            | "order" => {
                !offers.iter().any(|o| o.label.trim_start_matches('#').eq_ignore_ascii_case(v.trim_start_matches('#')))
            }
            _ => false,
        });
        let sel = (half && !offers.is_empty()).then_some(0);
        if on && guild != 0 && offers.len() < MOST {
            if let Some((_, _, name)) = last.filter(|l| matches!(l.1 .0, "from" | "mentions")) {
                self.ask_for_names(guild, &name.trim_start_matches('@').to_lowercase());
            }
        }
        if on && !half {
            let query = self.search.as_ref().unwrap().q.clone();
            if let Some(history) = self.history() {
                let found = history.matches(crate::recent::scope(guild, chan), &query);
                if !found.is_empty() {
                    let mut recent: Vec<_> = found
                        .into_iter()
                        .map(|q| Offer { label: q.clone(), about: "Recent".into(), put: q, recent: true })
                        .collect();
                    recent.push(Offer {
                        label: "Clear recent searches".into(),
                        about: String::new(),
                        put: String::new(),
                        recent: true,
                    });
                    recent.append(&mut offers);
                    offers = recent;
                }
            }
        }
        if let Some(s) = &mut self.search {
            (s.offers, s.pick) = (offers, sel);
        }
    }

    /// Takes a line of the list.
    pub fn take_offer(&mut self, i: usize) {
        let Some(s) = &mut self.search else { return };
        let Some(o) = s.offers.get(i) else { return };
        if o.recent {
            if o.put.is_empty() {
                self.remember_search("");
                self.offer();
                self.all();
            } else {
                s.q.clone_from(&o.put);
                self.find(false);
            }
            return;
        }
        let keep = s.q.len() - words(&s.q).pop().map_or(0, str::len);
        s.q.truncate(keep);
        s.q += &o.put;
        s.focus = true;
        self.offer();
        self.all();
    }

    /// A key that the list takes instead of the field.
    pub fn offer_key(&mut self, e: &KeyIn) -> bool {
        let Some(s) = &mut self.search else { return false };
        let n = s.offers.len();
        if n == 0 {
            return false;
        }
        match (e.k, s.pick) {
            (K::Down, p) => s.pick = Some(p.map_or(0, |p| (p + 1) % n)),
            (K::Up, p) => s.pick = Some(p.map_or(n - 1, |p| (p + n - 1) % n)),
            (K::Tab, p) => {
                self.take_offer(p.unwrap_or(0));
                return true;
            }
            (K::Enter, Some(p)) => {
                self.take_offer(p);
                return true;
            }
            _ => return false,
        }
        self.all();
        true
    }

    /// The list under the search field.
    pub fn offers_view(&mut self, cv: &mut Canvas, under: Rect) {
        let Some((offers, pick)) = self.search.as_ref().filter(|s| s.focus).map(|s| (s.offers.clone(), s.pick)) else {
            return;
        };
        if offers.is_empty() {
            return;
        }
        let t = self.theme.clone();
        let c = &t.colors;
        let (rh, p, gap) = (self.px(28.0), self.px(4.0), self.px(8.0));
        let n = ((self.size.1 - under.bottom() - 3 * p) / rh).max(1) as usize;
        let start = (pick.unwrap_or(0) + 1).saturating_sub(n);
        let r = Rect::new(under.x, under.bottom() + p, under.w, offers.len().min(n) as i32 * rh + 2 * p);
        self.panel(cv, r);
        for (i, o) in offers.into_iter().enumerate().skip(start).take(n) {
            let row = Rect::new(r.x + p, r.y + p + (i - start) as i32 * rh, r.w - 2 * p, rh);
            let on = pick == Some(i);
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let (x, mid) = (row.x + gap, row.y + rh / 2);
            let w =
                self.txt(cv, &o.label, x, mid, row.w - 2 * gap, Face::Ui, if on { c.selected_text } else { c.text });
            let left = row.right() - gap - (x + w + gap);
            if left > 0 && !o.about.is_empty() {
                let col = if on { c.selected_text } else { c.muted };
                self.txt(cv, &o.about, x + w + gap, mid, left, Face::Small, col);
            }
            self.on(row, Act::Offer(i));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Guild, Member, Role};

    fn data() -> Data {
        let mut d = Data { me: User { id: 9, ..Default::default() }, ..Default::default() };
        let role = Role { id: 2, permissions: 1 << VIEW, ..Default::default() };
        let mut g = Guild { id: 2, roles: [(2, role)].into(), ..Default::default() };
        for (id, user, shown) in [(3, "mira", "Mira"), (4, "miro", "Night Owl"), (5, "theo", "Mira")] {
            let u = User { id, username: user.into(), global_name: shown.into(), ..Default::default() };
            d.users.insert(id, u);
            g.members.insert(id, Member::default().into());
        }
        d.guilds.push(g);
        for (id, name) in [(1, "general"), (6, "night log")] {
            d.channels.insert(id, Channel { id, guild_id: 2, name: name.into(), ..Default::default() });
        }
        d
    }

    #[test]
    fn a_search_becomes_a_request() {
        let d = data();
        let b = |q: &str| body(&d, q, 2, 1).unwrap();
        let v = b(r#"from:@mira in:"night log" -has:image has:forward cold "wet tea" soup: -link:x.org"#);
        assert_eq!((&v["author_id"], &v["channel_ids"]), (&json!(["3"]), &json!(["6"])));
        assert_eq!((&v["exclude_has"], &v["has"]), (&json!(["image"]), &json!(["snapshot"])));
        assert_eq!((&v["content"], &v["exact_phrases"]), (&json!("cold soup:"), &json!(["wet tea"])));
        assert_eq!(v["exclude_link_hostname"], json!(["x.org"]));
        // Without "@" everyone who goes by that name counts.
        assert_eq!(b("from:mira")["author_id"], json!(["3", "5"]));
        assert_eq!(b("mentions:everyone order:oldest pinned:true")["mention_everyone"], json!(true));
        assert_eq!(b("https://x.org has:wings")["content"], json!("https://x.org has:wings"));
        for wrong in ["from:nobody", "in:nowhere", "before:soon", "on:2026-02-31", "pinned:maybe"] {
            assert!(body(&d, wrong, 2, 1).is_err(), "{wrong}");
        }
    }

    #[test]
    fn fluxer_search_filters() {
        let d = data();
        let b = |q: &str| body(&d, q, 2, 1).unwrap();
        let v = b("from:@me -mentions:@me author-type:user,bot -author-type:webhook sort:relevance tea");
        assert_eq!(v["author_id"], json!(["9"]));
        assert_eq!(v["exclude_mentions"], json!(["9"]));
        assert_eq!(v["author_type"], json!(["user", "bot"]));
        assert_eq!(v["exclude_author_type"], json!(["webhook"]));
        assert_eq!(v["sort_by"], "relevance");
        assert_eq!(v["content"], "tea");
        let v = b("embed-type:article -embed-provider:example.org has:image,forward pinned:1");
        assert_eq!(v["embed_type"], json!(["article"]));
        assert_eq!(v["exclude_embed_provider"], json!(["example.org"]));
        assert_eq!(v["has"], json!(["image", "snapshot"]));
        assert_eq!(v["pinned"], true);
        assert_eq!(b("during:today"), b("on:today"));
        let v = b("during:2026-03-28..2026-03-30");
        assert_eq!(v["min_id"], b("on:2026-03-28")["min_id"]);
        assert_eq!(v["max_id"], b("on:2026-03-30")["max_id"]);
        assert!(body(&d, "during:today..yesterday", 2, 1).is_err());
    }

    #[test]
    fn days_begin_at_midnight_here() {
        for s in ["2026-12-25", "2026-03-29", "2026-10-25", "today", "yesterday"] {
            let (a, b) = day(s).unwrap();
            let (from, to) = (crate::local(a), crate::local(b));
            assert_eq!((from.1, from.2, to.1, to.2, to.0 - from.0), (0, 0, 0, 0, 1), "{s}");
        }
        assert_eq!(crate::local(day("2026-12-25").unwrap().0).3, 25);
        let v = body(&data(), "on:2026-12-25", 2, 1).unwrap();
        let id = |k: &str| v[k].as_str().unwrap().parse::<Id>().unwrap();
        assert!(id("min_id") < id("max_id"));
    }

    #[test]
    fn what_is_offered_fits_what_was_typed() {
        let d = data();
        let puts = |q: &str| d.offers(q, 2, 1).into_iter().map(|o| o.put).collect::<Vec<_>>();
        assert_eq!(puts("tea fr"), ["from:"]);
        assert_eq!(puts("-h"), ["-has:"]);
        assert_eq!(puts("").len(), FILTERS.len());
        assert!(puts("tea").is_empty() && puts("-be").is_empty());
        // Names that begin like it first.
        assert_eq!(puts("from:mi"), ["from:@mira ", "from:@theo ", "from:@miro "]);
        assert_eq!(puts("from:@me"), ["from:@me "]);
        assert_eq!(puts("-author-type:b"), ["-author-type:bot "]);
        assert_eq!(puts("sort:re"), ["sort:relevance "]);
        assert_eq!(puts("from:owl"), ["from:@miro "]);
        assert_eq!(puts("in:ni"), ["in:\"night log\" "]);
        assert_eq!(puts("x -has:im"), ["-has:image "]);
        assert!(!d.offers("", 0, 1).iter().any(|o| o.put == "in:"));
    }
}
