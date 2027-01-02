//! Getting into servers: invites (the popup and the card under an invite
//! link), making a new server and the public list.

use crate::admin::kit::{Item, Show, Style};
use crate::app::{Act, App, KeyIn, Popup, K};
use crate::canvas::{Canvas, Img, Rect};
use crate::model::*;
use crate::net::{enc, Ev};
use crate::text::{self, Span};
use crate::view::Face;
use serde::Deserialize;
use serde_json::json;
use std::rc::Rc;

mod discover;
use discover::{Field, Filter, Sort};

const PAGE: usize = 24;
/// Fluxer shows at most this many cards under one message.
const MOST: usize = 10;

#[derive(Clone, Debug)]
pub enum Do {
    Open,
    Explore,
    Tab(Tab),
    Preview,
    Accept(String),
    ChoosePicture,
    DropPicture,
    /// Nothing but the field with the name.
    Name,
    Create,
    Search,
    Categories,
    Filter(Field),
    Sort(Sort),
    Language(String),
    Tag(String),
    Category(Option<Id>),
    More,
    JoinListed(Id),
}

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Tab {
    #[default]
    Join,
    Create,
    Discover,
}

/// The "Add a server" window.
#[derive(Default)]
pub struct Panel {
    pub tab: Tab,
    pub scroll: f32,
    /// What is typed in each tab's field.
    q: String,
    name: String,
    find: String,
    /// Zero is a category, so only None means all of them.
    category: Option<Id>,
    filter: Filter,
    categories: Vec<Category>,
    loading_categories: bool,
    query: String,
    /// The invite being previewed.
    code: Option<String>,
    /// The new server's picture as it is sent, and as it is shown here.
    picture: Option<String>,
    shown: Option<Rc<Img>>,
    busy: bool,
    listed: Vec<Found>,
    total: usize,
    want: Option<String>,
    error: Option<String>,
}

impl Panel {
    fn field(&mut self) -> &mut String {
        match self.tab {
            Tab::Join => &mut self.q,
            Tab::Create => &mut self.name,
            Tab::Discover => &mut self.find,
        }
    }

    pub fn paste(&mut self, line: &mut crate::line::Line, s: &str) {
        line.put(self.field(), s);
    }
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Invite {
    guild: Option<Place>,
    channel: Room,
    #[serde(deserialize_with = "nul")]
    member_count: u32,
    #[serde(deserialize_with = "nul")]
    presence_count: u32,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Place {
    #[serde(deserialize_with = "id")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
    #[serde(deserialize_with = "nul")]
    icon: String,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Room {
    #[serde(deserialize_with = "id")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
    #[serde(deserialize_with = "nul")]
    recipients: Vec<User>,
}

#[derive(Deserialize)]
pub struct Category {
    #[serde(deserialize_with = "id")]
    id: Id,
    #[serde(default, deserialize_with = "nul")]
    name: String,
}

/// One server of the public list.
#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Found {
    #[serde(deserialize_with = "id")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
    #[serde(deserialize_with = "nul")]
    icon: String,
    #[serde(deserialize_with = "nul")]
    description: String,
    #[serde(deserialize_with = "nul")]
    member_count: u32,
    #[serde(deserialize_with = "nul")]
    online_count: u32,
    #[serde(deserialize_with = "nul")]
    primary_language: String,
    #[serde(deserialize_with = "nul")]
    custom_tags: Vec<String>,
}

#[derive(Deserialize, Default, Debug)]
#[serde(default)]
pub struct Page {
    guilds: Vec<Found>,
    total: usize,
}

/// What is known about one invite.
pub enum Info {
    Loading,
    Bad(String),
    Got(Box<Invite>),
}

pub enum Reply {
    Invite(String, Result<Box<Invite>, String>),
    /// Joining did not work.
    Refused(String),
    Made(Result<Id, String>),
    Listed(String, Result<Page, String>),
    Categories(Result<Vec<Category>, String>),
}

/// The part of a link that comes before the code, as written on this instance.
pub fn bases(invite: &str, web: &str) -> Vec<String> {
    let bare = |u: &str| u.split_once("://").map_or(u, |x| x.1).trim_end_matches('/').to_ascii_lowercase();
    let mut v = vec![bare(invite), format!("{}/invite", bare(web))];
    // The names Fluxer's own instance answers to.
    if bare(invite) == "fluxer.gg" {
        v.push("fluxer.gg/invite".into());
        for h in ["", "canary.", "web.", "web.canary."] {
            v.push(format!("{h}fluxer.app/invite"));
        }
        for h in ["", "canary."] {
            v.push(format!("{h}fluxer.com/invite"));
        }
    }
    v.retain(|b| !b.is_empty() && !b.starts_with('/'));
    // The longer of two that start alike wins.
    v.sort_by_key(|b| std::cmp::Reverse(b.len()));
    v.dedup();
    v
}

fn is_code(s: &str) -> bool {
    (2..=32).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// The invite code in a link to one of `bases`.
pub fn code_in(url: &str, bases: &[String]) -> Option<String> {
    let mut rest = url.split_once("://").map_or(url, |x| x.1).to_string();
    // The app's own links may have "/#" right after the host.
    if let Some(i) = rest.find('/').filter(|&i| rest[i..].starts_with("/#/")) {
        rest.replace_range(i..i + 2, "");
    }
    bases.iter().find_map(|b| {
        let head = rest.get(..b.len()).filter(|h| h.eq_ignore_ascii_case(b))?;
        let tail = rest[head.len()..].strip_prefix('/')?;
        let n = tail.find(|c: char| !c.is_ascii_alphanumeric() && c != '-').unwrap_or(tail.len());
        is_code(&tail[..n]).then(|| tail[..n].to_string())
    })
}

/// The codes of the invite links a message shows. Links in `<>`, in code and
/// behind a spoiler don't count.
pub fn codes(content: &str, bases: &[String]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if !content.contains("://") {
        return v;
    }
    for run in text::parse(content).iter().flat_map(|b| &b.runs) {
        let Some(Span::Link(url)) = &run.span else { continue };
        if content.contains(&format!("<{url}>")) {
            continue;
        }
        if let Some(c) = code_in(url, bases).filter(|c| !v.contains(c)) {
            v.push(c);
        }
    }
    v.truncate(MOST);
    v
}

fn counts(online: u32, members: u32) -> String {
    format!("{online} online, {members} {}", if members == 1 { "member" } else { "members" })
}

impl App {
    fn panel_mut(&mut self) -> Option<&mut Panel> {
        match (&mut self.popup, self.under.as_deref_mut()) {
            (Some(Popup::Places(p)), _) | (_, Some(Popup::Places(p))) => Some(p),
            _ => None,
        }
    }

    pub fn join_act(&mut self, d: Do) {
        match d {
            Do::Open => self.over(Popup::Places(Panel::default())),
            Do::Explore => {
                if self.net.http.discovery {
                    self.over(Popup::Places(Panel::default()));
                    return self.join_act(Do::Tab(Tab::Discover));
                }
            }
            Do::Tab(t) => {
                let Some(p) = self.panel_mut() else { return };
                (p.tab, p.scroll, p.error, p.busy) = (t, 0.0, None, false);
                if t == Tab::Discover {
                    let empty = p.listed.is_empty();
                    if p.categories.is_empty() {
                        self.load_categories();
                    }
                    if empty {
                        return self.browse(false);
                    }
                }
            }
            Do::Preview => return self.preview_invite(),
            Do::Accept(code) => return self.accept_invite(&code),
            Do::ChoosePicture => return self.pick_crop(crate::crop::Target::NewServer),
            Do::DropPicture => {
                if let Some(p) = self.panel_mut() {
                    (p.picture, p.shown) = (None, None);
                }
            }
            Do::Name => {}
            Do::Create => return self.create_guild(),
            Do::Search => return self.browse(false),
            Do::Categories => {
                let Some(p) = self.panel_mut() else { return };
                if p.categories.is_empty() {
                    return self.load_categories();
                }
                let mut items = vec![("All categories".into(), Act::Servers(Do::Category(None)))];
                for c in &p.categories {
                    items.push((c.name.clone(), Act::Servers(Do::Category(Some(c.id)))));
                }
                self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
            }
            Do::Category(id) => {
                let Some(p) = self.panel_mut() else { return };
                p.category = id;
                self.browse(false);
            }
            Do::Filter(field) => self.discover_menu(field),
            Do::Sort(_) | Do::Language(_) | Do::Tag(_) => {
                let Some(p) = self.panel_mut() else { return };
                match d {
                    Do::Sort(sort) => p.filter.sort = sort,
                    Do::Language(s) => p.filter.language = s,
                    Do::Tag(s) => p.filter.tag = s,
                    _ => unreachable!(),
                }
                return self.browse(false);
            }
            Do::More => return self.browse(true),
            Do::JoinListed(g) => {
                if self.d.guild(g).is_some() {
                    return self.enter(g, 0);
                }
                self.arriving = Some((g, 0));
                self.post_join(format!("/discovery/guilds/{g}/join"));
            }
        }
        self.all();
    }

    pub fn join_key(&mut self, e: &KeyIn) {
        let line = &mut self.line;
        let Some(p) = (match (&mut self.popup, self.under.as_deref_mut()) {
            (Some(Popup::Places(p)), _) | (_, Some(Popup::Places(p))) => Some(p),
            _ => None,
        }) else {
            return;
        };
        if e.k == K::Enter {
            return match p.tab {
                Tab::Join => self.preview_invite(),
                Tab::Create => self.create_guild(),
                Tab::Discover => self.browse(false),
            };
        }
        if line.edit(p.field(), e) {
            p.error = None;
            self.all();
        }
    }

    fn invite_bases(&self) -> Vec<String> {
        bases(&self.net.http.invite, &self.net.http.web)
    }

    /// The cards a message needs.
    pub fn invite_codes(&self, m: &Message) -> Vec<String> {
        // Most messages have no link at all, and streamer mode hides invites.
        if self.cfg.streamer || !self.cfg.display.previews || m.previews_hidden() || !m.displayed().contains("://") {
            return Vec::new();
        }
        codes(m.displayed(), &self.invite_bases())
    }

    /// Looks an invite up, once.
    fn want_invite(&mut self, code: &str) {
        if self.invites.contains_key(code) || !is_code(code) {
            return;
        }
        self.invites.insert(code.into(), Info::Loading);
        let code = code.to_string();
        self.net.side(move |h| {
            let r = h.get(&format!("/invites/{code}")).map(Box::new);
            Some(Ev::Places(Reply::Invite(code, r)))
        });
    }

    fn preview_invite(&mut self) {
        let bases = self.invite_bases();
        let Some(p) = self.panel_mut() else { return };
        let q = p.q.trim();
        let code = code_in(q, &bases).or_else(|| is_code(q).then(|| q.to_string()));
        p.error = code.is_none().then(|| "Paste an invite link from this Fluxer, or just its code.".into());
        p.code.clone_from(&code);
        if let Some(c) = code {
            // Asking again by hand tries again.
            if matches!(self.invites.get(&c), Some(Info::Bad(_))) {
                self.invites.remove(&c);
            }
            self.want_invite(&c);
        }
        self.all();
    }

    fn post_join(&mut self, path: String) {
        self.net.side(move |h| h.call("POST", &path, None).err().map(|e| Ev::Places(Reply::Refused(e))));
    }

    fn accept_invite(&mut self, code: &str) {
        let Some(Info::Got(i)) = self.invites.get(code) else { return };
        let (guild, chan) = (i.guild.as_ref().map_or(0, |g| g.id), i.channel.id);
        if (guild != 0 && self.d.guild(guild).is_some()) || (guild == 0 && self.d.channels.contains_key(&chan)) {
            return self.enter(guild, chan);
        }
        self.arriving = Some((guild, chan));
        self.post_join(format!("/invites/{code}"));
        self.all();
    }

    /// Goes to a place this account is in.
    fn enter(&mut self, guild: Id, chan: Id) {
        self.arriving = None;
        self.popup = None;
        self.under = None;
        if self.d.channels.contains_key(&chan) {
            self.open(chan);
        } else if guild != 0 {
            self.act(Act::View(crate::app::Place::Guild(guild)));
        }
        self.all();
    }

    /// A server or group appeared: go there if it is the one being joined.
    pub fn arrived(&mut self) {
        let Some((g, c)) = self.arriving else { return };
        let here = if g != 0 { self.d.guild(g).is_some() } else { self.d.channels.contains_key(&c) };
        if here {
            self.enter(g, c);
        }
    }

    fn create_guild(&mut self) {
        let Some(p) = self.panel_mut() else { return };
        let name = p.name.trim();
        if name.is_empty() || name.chars().count() > 100 {
            p.error = Some("Give the server a name of up to 100 letters.".into());
        } else if !p.busy {
            let mut body = json!({"name": name});
            if let Some(data) = &p.picture {
                body["icon"] = json!(data);
            }
            p.busy = true;
            self.net.side(move |h| {
                let r = h
                    .call("POST", "/guilds", Some(body))
                    .and_then(|b| serde_json::from_slice::<Place>(&b).map(|g| g.id).map_err(|e| e.to_string()));
                Some(Ev::Places(Reply::Made(r)))
            });
        }
        self.all();
    }

    fn load_categories(&mut self) {
        let Some(p) = self.panel_mut().filter(|p| !p.loading_categories) else { return };
        p.loading_categories = true;
        self.net.side(|h| Some(Ev::Places(Reply::Categories(h.get("/discovery/categories")))));
        self.all();
    }

    fn browse(&mut self, more: bool) {
        let Some(p) = self.panel_mut() else { return };
        let more = more && p.query == p.find.trim();
        if p.find.trim().encode_utf16().count() > 100 {
            p.error = Some("Shorten the search to 100 characters.".into());
            p.listed.clear();
            p.total = 0;
            p.want = None;
            return self.all();
        }
        let at = if more { p.listed.len() } else { 0 };
        let mut path = format!("/discovery/guilds?limit={PAGE}&offset={at}");
        if !p.find.trim().is_empty() {
            path += &format!("&query={}", enc(p.find.trim()));
        }
        if let Some(id) = p.category {
            path += &format!("&category={id}");
        }
        path += &p.filter.query();
        if !more {
            p.query = p.find.trim().into();
            p.total = 0;
            p.listed.clear();
            p.scroll = 0.0;
        }
        p.error = None;
        p.want = Some(path.clone());
        self.net.side(move |h| {
            let r = h.get(&path);
            Some(Ev::Places(Reply::Listed(path, r)))
        });
        self.all();
    }

    pub fn join_reply(&mut self, r: Reply) {
        match r {
            Reply::Invite(code, r) => {
                let info = r.map_or_else(Info::Bad, Info::Got);
                self.invites.insert(code, info);
            }
            Reply::Refused(e) => {
                self.arriving = None;
                self.say(e);
            }
            Reply::Made(Ok(g)) => {
                self.arriving = Some((g, 0));
                self.arrived();
            }
            Reply::Made(Err(e)) => {
                if let Some(p) = self.panel_mut() {
                    (p.busy, p.error) = (false, Some(e));
                }
            }
            Reply::Categories(result) => {
                let Some(p) = self.panel_mut() else { return };
                p.loading_categories = false;
                p.categories = result.unwrap_or_default();
                p.categories.retain(|c| !c.name.trim().is_empty());
            }
            Reply::Listed(path, r) => {
                let Some(p) = self.panel_mut().filter(|p| p.want.as_ref() == Some(&path)) else { return };
                p.want = None;
                match r {
                    Ok(page) => {
                        p.total = if page.guilds.is_empty() { 0 } else { page.total };
                        p.listed.extend(page.guilds);
                    }
                    Err(e) => p.error = Some(e),
                }
            }
        }
        self.all();
    }

    pub fn cropped_new_server(&mut self, saved: crate::crop::Saved) {
        if let Some(p) = self.panel_mut() {
            p.picture = Some(saved.url);
            p.shown = saved.preview.map(|(img, ..)| Rc::new(img));
        }
        self.all();
    }

    pub(crate) fn server_icon(&self, id: Id, hash: &str) -> Option<String> {
        (!hash.is_empty()).then(|| format!("{}/icons/{id}/{hash}.webp?size=128&animated=false", self.net.http.media))
    }

    /// How tall the card under an invite link is.
    pub fn invite_height(&self) -> i32 {
        self.px(64.0 * self.cfg.size(crate::app::Sz::Text).max(1.0))
    }

    /// The card for one code. Asking about it starts here, when it is first
    /// on screen.
    pub fn invite_card(&mut self, cv: &mut Canvas, r: Rect, code: &str, area: Rect) {
        if r.intersect(&area).empty() {
            return;
        }
        self.want_invite(code);
        let t = self.theme.clone();
        let c = &t.colors;
        cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, c.raised);
        let (title, sub, icon, button) = match self.invites.get(code) {
            Some(Info::Got(i)) => {
                let (guild, chan) = (i.guild.as_ref().map(|g| g.id), i.channel.id);
                let inside = match guild {
                    Some(g) => self.d.guild(g).is_some(),
                    None => self.d.channels.contains_key(&chan),
                };
                let joining = self.arriving == Some((guild.unwrap_or(0), chan));
                let button = if inside {
                    "Open"
                } else if joining {
                    "Joining"
                } else {
                    "Join"
                };
                match &i.guild {
                    Some(g) => (
                        g.name.clone(),
                        counts(i.presence_count, i.member_count),
                        Some((self.server_icon(g.id, &g.icon), g.id)),
                        Some(button),
                    ),
                    None => {
                        let names: Vec<&str> = i.channel.recipients.iter().map(|u| u.display()).collect();
                        let name = if i.channel.name.is_empty() { names.join(", ") } else { i.channel.name.clone() };
                        let sub = format!("Group chat, {} members", i.member_count);
                        (name, sub, Some((None, chan)), Some(button))
                    }
                }
            }
            Some(Info::Bad(e)) => ("This invite doesn't work".into(), e.clone(), None, None),
            _ => ("Looking up this invite".into(), String::new(), None, None),
        };
        let pad = self.px(12.0);
        let side = self.px(40.0);
        let mut x = r.x + pad;
        if let Some((url, id)) = icon {
            let at = Rect::new(x, r.y + (r.h - side) / 2, side, side);
            self.icon(cv, at, url, &title, id, self.px((t.shape.radius * 3 / 2) as f32));
            x = at.right() + pad;
        }
        let bw = self.px(84.0);
        let room = r.right() - x - pad - if button.is_some() { bw + pad } else { 0 };
        let mid = r.y + r.h / 2;
        if sub.is_empty() {
            self.txt(cv, &title, x, mid, room, Face::Name, c.bright);
        } else {
            self.txt(cv, &title, x, mid - r.h / 6, room, Face::Name, c.bright);
            self.txt(cv, &sub, x, mid + r.h / 6, room, Face::Small, c.muted);
        }
        if let Some(label) = button {
            let at = Rect::new(r.right() - pad - bw, mid - self.px(16.0), bw, self.px(32.0));
            self.button(cv, at, label, Act::Servers(Do::Accept(code.into())), label == "Join");
            if let Some(h) = self.hits.last_mut() {
                h.r = h.r.intersect(&area);
            }
        }
    }

    pub fn join_view(&mut self, cv: &mut Canvas, p: &mut Panel) {
        let t = self.theme.clone();
        let c = &t.colors;
        let tab = |s, x| (s, Act::Servers(Do::Tab(x)), p.tab == x);
        let mut tabs = vec![tab("Join", Tab::Join), tab("Create", Tab::Create)];
        if self.net.http.discovery {
            tabs.push(tab("Discover", Tab::Discover));
        }
        let mut area = self.shell(cv, "Add a server", tabs);
        let (fh, gap) = (self.px(36.0), self.px(12.0));
        let bw = self.px(100.0);
        let (hint, label, act) = match p.tab {
            Tab::Join => ("Invite link or code", "Preview", Do::Preview),
            Tab::Create => return self.create_view(cv, area, p),
            Tab::Discover => ("Public servers", "Search", Do::Search),
        };
        area.y += gap;
        area.h -= gap;
        let q = p.field().clone();
        let mut input = Rect::new(area.x, area.y, area.w - bw - gap, fh);
        if p.tab == Tab::Discover {
            let label = if p.loading_categories {
                "Loading categories"
            } else if p.categories.is_empty() {
                "Retry categories"
            } else {
                p.categories.iter().find(|c| Some(c.id) == p.category).map_or("All categories", |c| c.name.as_str())
            };
            let width = self.px(200.0).min(input.w / 2);
            let at = Rect::new(input.right() - width, input.y, width, fh);
            self.button(cv, at, label, Act::Servers(Do::Categories), p.category.is_some());
            input.w -= width + gap;
        }
        self.field(cv, input, &q, hint);
        let go = if p.busy { "Creating" } else { label };
        self.button(cv, Rect::new(area.right() - bw, area.y, bw, fh), go, Act::Servers(act), true);
        area.y += fh + gap;
        area.h -= fh + gap;
        if let Some(e) = &p.error {
            self.txt(cv, e, area.x, area.y + self.px(10.0), area.w, Face::Ui, c.accent);
            area.y += self.px(30.0);
            area.h -= self.px(30.0);
        }
        match p.tab {
            Tab::Join => {
                if let Some(code) = &p.code {
                    let h = self.invite_height();
                    self.invite_card(cv, Rect::new(area.x, area.y, area.w, h), code, area);
                }
            }
            Tab::Create => {}
            Tab::Discover => {
                self.discover_bar(cv, &mut area, p);
                self.listed_view(cv, area, p);
            }
        }
    }

    /// A new server: its picture and its name. The rest is for its settings.
    fn create_view(&mut self, cv: &mut Canvas, area: Rect, p: &mut Panel) {
        let act = |d| Act::Servers(d);
        let show = match &p.shown {
            Some(img) => Show::Mine(img.clone()),
            None => Show::None(if p.name.trim().is_empty() { "?".into() } else { p.name.trim().into() }, 0),
        };
        let has = p.picture.is_some();
        let mut acts = vec![(if has { "Change" } else { "Upload" }.to_string(), act(Do::ChoosePicture))];
        if has {
            acts.push(("Remove".into(), act(Do::DropPicture)));
        }
        let items = vec![
            Item::Text(
                "A place of your own, with channels for whatever you talk about. Everything can be changed later."
                    .into(),
            ),
            Item::Picture {
                label: "Server picture".into(),
                help: "Square, and at least 256 pixels wide. You can leave it out.".into(),
                show,
                size: (80.0, 80.0),
                round: true,
                acts,
            },
            Item::Field {
                label: "Server name".into(),
                help: String::new(),
                q: p.name.clone(),
                hint: "What people know it as",
                lead: String::new(),
                focus: true,
                act: Some(act(Do::Name)),
                most: 100,
                bad: p.error.clone().unwrap_or_default(),
            },
            Item::Gap(10.0),
            Item::button(if p.busy { "Creating" } else { "Create server" }, act(Do::Create), Style::Strong),
        ];
        p.scroll = self.items_view(cv, area, items, p.scroll, None);
    }

    fn listed_view(&mut self, cv: &mut Canvas, area: Rect, p: &mut Panel) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rh = self.px(60.0 * self.cfg.size(crate::app::Sz::Text).max(1.0));
        let pad = self.px(12.0);
        let more = p.listed.len() < p.total;
        let total = p.listed.len() as i32 * rh + if more { self.px(34.0) } else { 0 };
        p.scroll = p.scroll.min((total - area.h).max(0) as f32).max(0.0);
        if p.listed.is_empty() && p.error.is_none() {
            let s = if p.want.is_some() { "Loading" } else { "No servers found." };
            self.txt(cv, s, area.x, area.y + self.px(16.0), area.w, Face::Ui, c.muted);
        }
        let old = cv.push_clip(area);
        let mut y = area.y - p.scroll as i32;
        for g in &p.listed {
            let r = Rect::new(area.x, y, area.w, rh);
            y += rh;
            if r.intersect(&area).empty() {
                continue;
            }
            let side = self.px(40.0);
            let at = Rect::new(r.x, r.y + (rh - side) / 2, side, side);
            let url = self.server_icon(g.id, &g.icon);
            self.icon(cv, at, url, &g.name, g.id, self.px((t.shape.radius * 3 / 2) as f32));
            let bw = self.px(84.0);
            let x = at.right() + pad;
            let room = r.right() - x - bw - 2 * pad;
            let about = g.description.replace('\n', " ");
            let (mid, up) = (r.y + rh / 2, if about.trim().is_empty() { 0 } else { rh / 6 });
            let used = self.txt(cv, &g.name, x, mid - up, room, Face::Name, c.bright);
            let mut sub = counts(g.online_count, g.member_count);
            if !g.primary_language.is_empty() {
                sub += &format!("   {}", g.primary_language);
            }
            if !g.custom_tags.is_empty() {
                sub += &format!("   {}", g.custom_tags.join(", "));
            }
            self.txt(cv, &sub, x + used + pad, mid - up, room - used - pad, Face::Small, c.muted);
            self.txt(cv, &about, x, mid + up, room, Face::Small, c.muted);
            let at = Rect::new(r.right() - bw, r.y + (rh - self.px(32.0)) / 2, bw, self.px(32.0));
            let inside = self.d.guild(g.id).is_some();
            let label = if inside { "Open" } else { "Join" };
            self.button(cv, at, label, Act::Servers(Do::JoinListed(g.id)), !inside);
            if let Some(h) = self.hits.last_mut() {
                h.r = h.r.intersect(&area);
            }
        }
        if more && p.want.is_none() {
            let r = Rect::new(area.x, y + self.px(4.0), self.px(140.0), self.px(28.0));
            self.button(cv, r, "Show more", Act::Servers(Do::More), false);
            if let Some(h) = self.hits.last_mut() {
                h.r = h.r.intersect(&area);
            }
        }
        cv.clip = old;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_links_fluxer_would_show() {
        let b = bases("https://fluxer.gg", "https://web.fluxer.app");
        let found = |s: &str| codes(s, &b);
        assert_eq!(found("come https://fluxer.gg/abc-1, or https://FLUXER.app/invite/Zz9!"), ["abc-1", "Zz9"]);
        assert_eq!(found("https://web.fluxer.app/#/invite/abc https://fluxer.gg/invite/def"), ["abc", "def"]);
        assert_eq!(found("[join](https://fluxer.gg/abc) and https://fluxer.gg/abc"), ["abc"]);
        // Covered, escaped, quoted as code, somewhere else or not an invite.
        assert!(found("||https://fluxer.gg/abc|| <https://fluxer.gg/abc>").is_empty());
        assert!(found("`https://fluxer.gg/abc`\n```\nhttps://fluxer.gg/abc\n```").is_empty());
        assert!(found("https://example.org/fluxer.gg/abc https://fluxer.gg.example.org/abc").is_empty());
        assert!(found("https://fluxer.gg/a https://web.fluxer.app/channels/1").is_empty());
        // Another instance knows only its own names.
        let own = bases("https://chat.example.org/invite", "https://chat.example.org");
        assert_eq!(codes("https://chat.example.org/invite/ab https://fluxer.gg/cd", &own), ["ab"]);
    }
}
