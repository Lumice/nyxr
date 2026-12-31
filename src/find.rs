//! What is typed into the search field: the filters in it, what they ask Fluxer
//! for, and what is offered while typing.

use crate::app::{Act, App, Data, KeyIn, K};
use crate::canvas::{Canvas, Rect};
use crate::icons::Sign;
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
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Offer {
    pub label: String,
    pub about: String,
    /// What takes the place of the last word.
    put: String,
    recent: bool,
    /// Someone, shown with their picture.
    who: Option<Id>,
}

/// Who and what was used last, the latest first.
#[derive(Default)]
pub struct Recent {
    pub people: Vec<Id>,
    pub channels: Vec<Id>,
}

/// The ID in a value such as `1578738405259354114`, `<@1578738405259354114>` or `<#1>`.
/// A short number may be a name, so it needs the brackets.
pub(crate) fn an_id(v: &str) -> Option<Id> {
    let inner = v.strip_prefix('<').and_then(|v| v.strip_suffix('>'));
    let digits = inner.unwrap_or(v).trim_start_matches(['@', '#', '!']);
    let ok = digits.bytes().all(|b| b.is_ascii_digit()) && (inner.is_some() || digits.len() > 14);
    ok.then(|| digits.parse().ok())?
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
                if let Some(id) = an_id(&value) {
                    if d.channels.get(&id).is_none_or(|c| c.guild_id != guild) {
                        return Err(format!("There is no channel with the ID {id} here."));
                    }
                    add(&mut b, field, json!(id.to_string()));
                    continue;
                }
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
        if let Some(id) = an_id(name) {
            return vec![id];
        }
        let low = name.trim_start_matches('@').to_lowercase();
        if low.contains('#') {
            if let Some(u) = self.users.values().find(|u| u.handle().to_lowercase() == low) {
                return vec![u.id];
            }
        }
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

    /// Someone as an offer that fills in `key`.
    fn person_offer(&self, key: &str, id: Id, guild: Id) -> Option<Offer> {
        let handle = self.users.get(&id)?.handle();
        let put = match handle.contains(char::is_whitespace) {
            true => format!("{key}:\"@{handle}\" "),
            false => format!("{key}:@{handle} "),
        };
        Some(Offer { label: self.user_name(id, guild), about: handle, put, recent: false, who: Some(id) })
    }

    /// What to offer for the last word of a search.
    pub fn offers(&self, q: &str, guild: Id, chan: Id, recent: &Recent) -> Vec<Offer> {
        let last = words(q).pop().unwrap_or_default();
        let Some((not, f, value)) = filter(last) else {
            // An ID by itself says whom or what it is about, but not how.
            if let Some(id) = an_id(last) {
                if let Some(c) = self.channels.get(&id).filter(|c| guild != 0 && c.guild_id == guild) {
                    let label = format!("in:{}{}", c.mark(), c.name);
                    return vec![Offer { label, put: format!("in:{id} "), ..Offer::default() }];
                }
                let one = |key: &str| {
                    let o = self.person_offer(key, id, guild)?;
                    Some(Offer { label: format!("{key}: {}", o.label), ..o })
                };
                return ["from", "mentions"].into_iter().filter_map(one).collect();
            }
            let (minus, start) = last.strip_prefix('-').map_or(("", last), |s| ("-", s));
            let start = start.to_lowercase();
            let fits = |f: &&Filter| {
                f.0.starts_with(&start) && !(minus == "-" && f.3.is_empty()) && !(guild == 0 && f.0 == "in")
            };
            let one = |f: &Filter| {
                let put = format!("{minus}{}:", f.0);
                Offer { label: put.clone(), about: f.1.into(), put, ..Offer::default() }
            };
            return FILTERS.iter().filter(fits).map(one).collect();
        };
        let low = value.trim_start_matches(['@', '#']).to_lowercase();
        let key = format!("{}{}", if not { "-" } else { "" }, f.0);
        let one = |label: String, about: String, v: &str| {
            let v = if v.contains(char::is_whitespace) { format!("\"{v}\"") } else { v.to_string() };
            Offer { label, about, put: format!("{key}:{v} "), ..Offer::default() }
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
                if let Some(id) = an_id(&value) {
                    return self.person_offer(&key, id, guild).into_iter().collect();
                }
                let mut found: Vec<(bool, usize, String, Id)> = ids
                    .into_iter()
                    .filter_map(|id| {
                        let n = self.user_name(id, guild).to_lowercase();
                        let starts =
                            n.starts_with(&low) || self.users.get(&id)?.handle().to_lowercase().starts_with(&low);
                        // Those of the conversation first, as long as no name says who is meant.
                        let last = recent.people.iter().position(|u| *u == id).filter(|_| low.is_empty());
                        (starts || n.contains(&low)).then_some((!starts, last.unwrap_or(usize::MAX), n, id))
                    })
                    .collect();
                found.sort_unstable();
                found.dedup_by_key(|f| f.3);
                let everyone = f.0 == "mentions" && !not && guild != 0 && "everyone".starts_with(&low);
                let all = everyone.then(|| one("everyone".into(), String::new(), "everyone"));
                let me = "me".starts_with(&low).then(|| one("@me".into(), "your account".into(), "@me"));
                let people = found.into_iter().take(MOST - usize::from(everyone) - usize::from(me.is_some()));
                people.filter_map(|f| self.person_offer(&key, f.3, guild)).chain(all).chain(me).collect()
            }
            "in" if guild != 0 => {
                if let Some(c) = an_id(&value).and_then(|id| self.channels.get(&id)) {
                    let label = format!("{}{}", c.mark(), c.name);
                    let known = c.guild_id == guild;
                    return known.then(|| one(label, String::new(), &c.id.to_string())).into_iter().collect();
                }
                let mut found: Vec<&Channel> = self
                    .channels
                    .values()
                    .filter(|c| c.guild_id == guild && c.has_text() && c.name.to_lowercase().contains(&low))
                    .filter(|c| c.is_thread() || self.can_in(c.id, VIEW))
                    .collect();
                // This one, then those that were open last.
                let last = |c: &Channel| match recent.channels.iter().position(|r| *r == c.id) {
                    _ if c.id == chan => 0,
                    n => n.map_or(usize::MAX, |n| n + 1),
                };
                found.sort_by_key(|c| {
                    (!c.name.to_lowercase().starts_with(&low), last(c), c.is_thread(), c.position, c.id)
                });
                let line = |c: &Channel| {
                    let about = if c.id == chan { "this channel" } else { "" };
                    one(format!("{}{}", c.mark(), c.name), about.into(), &c.name)
                };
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
                        label: format!("{year}-"),
                        about: "year, month and day: 2026-12-31".into(),
                        put: format!("{key}:{year}-"),
                        ..Offer::default()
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
        self.touch.filter_scroll = 0.;
        let (guild, chan) = (self.guild_of(self.chan), self.chan);
        let recent = Recent { people: self.talkers(), channels: self.opened_last() };
        let Some(s) = &self.search else { return };
        let asked = s.done.as_deref() == Some(s.q.trim());
        let on = s.focus && !asked;
        let mut offers = if on { self.d.offers(&s.q, guild, chan, &recent) } else { vec![] };
        let last = words(&s.q).pop().and_then(filter);
        let about = words(&s.q).pop().map(|w| last.as_ref().map_or(w, |l| l.2.as_str()));
        let id = about.and_then(an_id).filter(|id| on && !self.d.channels.contains_key(id));
        // A name that is still being typed is worth nothing by itself, so the first
        // line is chosen for it. Anything else waits for an arrow key.
        let half = last.as_ref().is_some_and(|(_, f, v)| match f.0 {
            _ if v.is_empty() => false,
            "from" | "mentions" => an_id(v).is_some() || self.d.people_called(v, guild).is_empty(),
            "in" if an_id(v).is_some() => true,
            "in" | "has" | "author-type" | "embed-type" | "sort" | "during" | "before" | "after" | "on" | "pinned"
            | "order" => {
                !offers.iter().any(|o| o.label.trim_start_matches('#').eq_ignore_ascii_case(v.trim_start_matches('#')))
            }
            _ => false,
        });
        let sel = (half && !offers.is_empty()).then_some(0);
        if let Some(id) = id {
            // Their name comes later, and the list then starts anew.
            self.ask.want(guild, id);
            self.look_up([id]);
        } else if on && guild != 0 && offers.len() < MOST {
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
                        .map(|q| Offer { label: q.clone(), about: "Recent".into(), put: q, recent: true, who: None })
                        .collect();
                    recent.push(Offer {
                        label: "Clear recent searches".into(),
                        about: String::new(),
                        put: String::new(),
                        recent: true,
                        who: None,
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
        if let Some(s) = &mut self.search {
            s.focus = true;
        }
        self.same_field();
        let Some(s) = &mut self.search else { return };
        let Some(o) = s.offers.get(i) else { return };
        if o.recent {
            if o.put.is_empty() {
                self.remember_search("");
                self.offer();
                self.all();
            } else {
                let put = o.put.clone();
                self.line.set(&mut s.q, put);
                self.find(None);
            }
            return;
        }
        let keep = s.q.len() - words(&s.q).pop().map_or(0, str::len);
        let to = format!("{}{}", &s.q[..keep], o.put);
        self.line.set(&mut s.q, to);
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
        let (p, gap, guild) = (self.px(4.0), self.px(8.0), self.guild_of(self.chan));
        let (line, tall) = (self.target_height(28.0), self.target_height(36.0));
        let height = |o: &Offer| if o.who.is_some() { tall } else { line };
        // The people have a title above them.
        let first = offers.iter().position(|o| o.who.is_some());
        let room = self.size.1 - under.bottom() - 3 * p - if first.is_some() { line } else { 0 };
        // What is chosen stays in sight: lines above it go when there is no room.
        let upto: i32 = offers.iter().take(pick.unwrap_or(0) + 1).map(height).sum();
        let (mut start, mut over) = (0, upto - room);
        while over > 0 && start < pick.unwrap_or(0) {
            over -= height(&offers[start]);
            start += 1;
        }
        let (mut h, mut end) = (0, start);
        while end < offers.len() && (end == start || h + height(&offers[end]) <= room) {
            h += height(&offers[end]);
            end += 1;
        }
        if self.touch.on {
            self.touch.filter_max = offers.len().saturating_sub(end - start) as f32 * line as f32;
            self.touch.filter_scroll = self.touch.filter_scroll.min(self.touch.filter_max);
            let count = end - start;
            start = (self.touch.filter_scroll / line as f32).round() as usize;
            end = start + count;
        }
        let title = first.map(|f| f.max(start)).filter(|f| *f < end && offers[*f].who.is_some());
        h += if title.is_some() { line } else { 0 };
        let r = Rect::new(under.x, under.bottom() + p, under.w, h + 2 * p);
        self.panel(cv, r);
        let mut y = r.y + p;
        if self.touch.on {
            self.touch.filters = r;
        }
        for (i, o) in offers.into_iter().enumerate().take(end).skip(start) {
            if title == Some(i) {
                let s = self.px(14.0);
                self.drawing(cv, Sign::Search, Rect::new(r.x + p + gap, y + (line - s) / 2, s, s), s, c.muted);
                let x = r.x + p + 2 * gap + s;
                self.txt(cv, "Users", x, y + line / 2, r.right() - x - gap, Face::Small, c.muted);
                y += line;
            }
            let row = Rect::new(r.x + p, y, r.w - 2 * p, height(&o));
            y += row.h;
            let on = pick == Some(i);
            if on || self.hot(&row) {
                cv.rrect(row, self.px(t.shape.radius as f32), if on { c.selected } else { c.hover });
            }
            let (mut x, mid, mut end) = (row.x + gap, row.y + row.h / 2, row.right() - gap);
            let (col, faint) = if on { (c.selected_text, c.selected_text) } else { (c.text, c.muted) };
            let user = o.who.and_then(|u| self.d.users.get(&u).cloned());
            if let Some(u) = &user {
                let s = self.px(24.0);
                self.avatar_in(cv, &row, Rect::new(x, mid - s / 2, s, s), u, guild);
                x += s + gap;
                let s = self.px(14.0);
                end -= s;
                self.drawing(cv, Sign::Plus, Rect::new(end, mid - s / 2, s, s), s, faint);
                end -= gap;
            }
            let face = if user.is_some() { Face::Name } else { Face::Ui };
            // A long name leaves some room for the one it is known by.
            let most = if user.is_some() { (end - x) * 3 / 5 } else { end - x };
            let w = self.txt(cv, &o.label, x, mid, most, face, col);
            let left = end - (x + w + gap);
            if left > 0 && !o.about.is_empty() {
                self.txt(cv, &o.about, x + w + gap, mid, left, Face::Small, faint);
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
    fn ids_stand_for_people_and_channels() {
        let mut d = data();
        assert_eq!(an_id("1578738405259354114"), Some(1578738405259354114));
        assert_eq!((an_id("<@!3>"), an_id("<#6>"), an_id("@123"), an_id("mira")), (Some(3), Some(6), None, None));
        let v = body(&d, "from:<@3> mentions:1578738405259354114 in:<#6> tea", 2, 1).unwrap();
        assert_eq!((&v["author_id"], &v["mentions"]), (&json!(["3"]), &json!(["1578738405259354114"])));
        assert_eq!((&v["channel_ids"], &v["content"]), (&json!(["6"]), &json!("tea")));
        assert!(body(&d, "in:<#77>", 2, 1).is_err());
        // Two with the same name are told apart by their digits.
        for (id, tag) in [(20, 7), (21, 550)] {
            d.users.insert(id, User { id, username: "Hugo".into(), tag, ..Default::default() });
            d.guilds[0].members.insert(id, Member::default().into());
        }
        let puts = |q: &str| {
            let v = d.offers(q, 2, 1, &Recent::default());
            v.into_iter().map(|o| (o.label, o.about, o.put)).collect::<Vec<_>>()
        };
        let offer = |a: &str, b: &str, c: &str| (a.to_string(), b.to_string(), c.to_string());
        assert_eq!(puts("from:hugo#05"), [offer("Hugo", "Hugo#0550", "from:@Hugo#0550 ")]);
        assert_eq!(puts("-from:<@21>"), [offer("Hugo", "Hugo#0550", "-from:@Hugo#0550 ")]);
        assert_eq!(puts("in:<#6>"), [offer("#night log", "", "in:6 ")]);
        assert_eq!(puts("<@3>").len(), 2);
        assert_eq!(body(&d, "from:@hugo#0550", 2, 1).unwrap()["author_id"], json!(["21"]));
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
        let last = Recent { people: vec![4, 3], channels: vec![1, 6] };
        let puts = |q: &str| d.offers(q, 2, 1, &last).into_iter().map(|o| o.put).collect::<Vec<_>>();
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
        // Who spoke last comes first, and so does the channel that is open.
        assert_eq!(puts("from:")[..2], ["from:@miro ", "from:@mira "]);
        assert_eq!(puts("in:"), ["in:general ", "in:\"night log\" "]);
        assert!(!d.offers("", 0, 1, &last).iter().any(|o| o.put == "in:"));
    }
}
