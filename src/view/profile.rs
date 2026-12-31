//! Someone's profile: a card beside where it was asked for, or a page with all of it.
//! What belongs together stands on a ground of its own. A wide page has two columns:
//! what they say and do, and beside it the facts.
use super::*;

/// A column that fills from the top.
struct Col {
    x: i32,
    w: i32,
    y: i32,
}

/// What every part of a profile needs to know.
struct Base {
    user: Id,
    guild: Id,
    /// The page, and not the card.
    full: bool,
    /// Only to look at, while it is being edited.
    preview: bool,
    /// What the profile lies on, and the ground of its parts.
    bg: Color,
    ground: Color,
    rad: i32,
}

/// The parts below the name.
#[derive(Clone, Copy)]
enum Bit {
    Doing,
    Activity,
    About,
    Dates,
    Common,
    Roles,
    Elsewhere,
    Note,
}

/// How many servers or friends in common have their picture on the card.
const FACES: usize = 4;

fn put(out: &mut Vec<Part>, r: Rect, k: Pk, act: Option<Act>) {
    out.push(Part { r, k, act });
}

/// Where a card of this size goes: to the right of `at`, or else to its left, and level
/// with it. `limits` are the inner edges of the lists beside the chat.
fn card_spot(at: Rect, (w, h): (i32, i32), (sw, sh): (i32, i32), m: i32, limits: (i32, i32)) -> (i32, i32) {
    let (right, left) = (at.right() + m, at.x - m - w);
    let x = if right + w <= limits.1.max(at.right()) - m || at.right() > limits.1 && right + w <= sw - m {
        right
    } else if left >= limits.0.min(at.x) {
        left
    } else if right + w <= sw - m {
        right
    } else {
        right.min(sw - w - m)
    };
    (x.max(0), at.y.min(sh - h - m).max(m))
}

impl App {
    /// Lays out someone's profile, `w` wide, and says how tall it is.
    /// `name` stands in for the name they go by, while it is being edited.
    fn profile_parts(&mut self, s: &Sheet, w: i32, name: Option<(String, Id)>) -> (Vec<Part>, i32) {
        let t = self.theme.clone();
        let c = &t.colors;
        let user = s.user;
        let preview = name.is_some();
        let guild = name.as_ref().map_or_else(|| self.guild_of(self.chan), |n| n.1);
        let known = self.d.users.get(&user).cloned().unwrap_or(User { id: user, ..Default::default() });
        let full = s.data.as_ref().and_then(|d| d.as_ref().ok());
        let empty = ProfileData::default();
        let own = full.and_then(|p| p.guild_member_profile.as_ref()).unwrap_or(&empty);
        let base = full.map_or(&empty, |p| &p.user_profile);
        let accent = own.accent_color.or(base.accent_color).map_or(c.accent, |a| 0xff00_0000 | a);
        let bg = if t.shape.rule == Rule::Double { c.bg } else { c.raised };
        let rad = self.px(t.shape.radius as f32);
        // A breath of the colour they chose.
        let ground = crate::tint::mix(crate::tint::mix(bg, c.text, 0.05), accent, 0.05) | 0xff00_0000;
        let look = Base { user, guild, full: s.full, preview, bg, ground, rad };

        let p = self.px(if s.full { 24.0 } else { 16.0 });
        let (ix, iw) = (p, w - 2 * p);
        let mut out: Vec<Part> = Vec::new();
        let edge = self.px(3.0);
        // Leave the name, tabs and first lines in view on a short screen.
        let bh = if s.full {
            let write = if self.can_write_card(user) { self.card_field_height() } else { 0 };
            let room = (self.size.1 - self.px(300.0) - write).clamp(self.px(48.0), self.px(190.0));
            (w * 2 / 5).min(room)
        } else {
            self.px(96.0)
        };
        let strip = Rect::new(edge, edge, w - 2 * edge, bh);
        // On the card, the picture leads to the page; there, it opens large.
        let open = |url: String, w, h| {
            let big = url.replace("size=600", "size=2048").replace("size=128", "size=1024");
            let anim = moving(&big);
            let big = if anim { big.replace("animated=false", "animated=true") } else { big };
            let z = Zoom { proxy: big.clone(), open: big, w, h, anim, ..Default::default() };
            if s.full {
                Act::Zoom(Box::new(z))
            } else {
                Act::FullProfile(user)
            }
        };
        put(&mut out, strip, Pk::Box(accent, accent, rad), None);
        let host = self.net.http.media.clone();
        let banner = if !own.banner.is_empty() {
            Some(format!("{host}/guilds/{guild}/users/{user}/banners/{}.webp?size=600&animated=false", own.banner))
        } else {
            (!base.banner.is_empty())
                .then(|| format!("{host}/banners/{user}/{}.webp?size=600&animated=false", base.banner))
        };
        if let Some(url) = banner {
            let animate = moving(&url);
            let shown = if animate { url.replace("animated=false", "animated=true") } else { url.clone() };
            let req = ImgReq { url: shown, w: strip.w as u32, h: strip.h as u32, animate };
            put(&mut out, strip, Pk::Pic(req, rad), (!preview).then(|| open(url, 1500, 600)));
        }
        let av = if s.full { bh.clamp(self.px(76.0), self.px(120.0)) } else { self.px(76.0) };
        let ar = Rect::new(ix, bh - av / 2, av, av);
        let ring = self.px(4.0);
        let arad = (av + 2 * ring) * self.round() / 100;
        put(&mut out, ar.inset(-ring), Pk::Box(bg, bg, arad), None);
        let act = match self.avatar_url(&known, guild, 128) {
            _ if preview => None,
            Some(url) => Some(open(url, 1024, 1024)),
            None => (!s.full).then_some(Act::FullProfile(user)),
        };
        put(&mut out, ar, Pk::Avatar(Box::new(known.clone())), act);
        if !preview {
            put(&mut out, ar, Pk::Here(self.standing(s), bg), None);
        }

        // The name: under the picture, or beside it on a page with room for that.
        let badges: Vec<(String, Color)> = full.map_or(vec![], |p| {
            let labels = p.profile_badges.iter().map(|b| b.label.clone());
            labels.filter(|l| !l.is_empty()).map(|l| (l, c.accent)).collect()
        });
        let after = ar.right() + self.px(16.0);
        let beside = s.full && ix + iw - after >= self.px(240.0);
        let mut col = match beside {
            true => Col { x: after, w: ix + iw - after, y: strip.bottom() + self.px(6.0) },
            false => Col { x: ix, w: iw, y: ar.bottom() + self.px(10.0) },
        };
        let tint = self.d.guild(guild).and_then(|g| g.color_of(user)).map(|r| t.readable(r)).unwrap_or(c.bright);
        let name = name.map(|n| n.0).unwrap_or_else(|| self.d.user_name(user, guild));
        let (face, nh) = if s.full { (Face::Big, self.px(36.0)) } else { (Face::Name, self.px(22.0)) };
        let nw = self.tw(&name, face).min(if known.bot { col.w - self.px(60.0) } else { col.w });
        put(&mut out, Rect::new(col.x, col.y, nw + 1, nh), Pk::Label(name, face, tint), None);
        let mut end = col.x + nw;
        if known.bot {
            end = self.tag(&mut out, "BOT", end + self.px(8.0), col.y + nh / 2).right();
        }
        // Badges stand at the right where they fit on one line, and else below.
        let wide = badges.iter().map(|b| self.chip_width(&b.0, false) + self.px(5.0)).sum::<i32>() - self.px(5.0);
        let (from, by) = match beside {
            true => (end + self.px(16.0), col.y + (nh - self.px(22.0)) / 2),
            false => (ar.right() + ring + self.px(12.0), strip.bottom() + self.px(8.0)),
        };
        let aside = !badges.is_empty() && from + wide <= ix + iw;
        if aside {
            self.framed_words(&mut out, &mut Col { x: ix + iw - wide, w: wide, y: by }, &badges, false, &look);
        }
        col.y += nh;

        let handle = self.handle_of(&known);
        let copy = (!preview && !handle.is_empty()).then(|| Act::CopyText(handle.clone()));
        let mut words = vec![(handle, c.muted, copy)];
        let pronouns = if own.pronouns.is_empty() { &base.pronouns } else { &own.pronouns };
        if !pronouns.is_empty() {
            words.push((self.veil(pronouns).into_owned(), c.text, None));
        }
        if !preview {
            let here = self.standing(s);
            if let Standing::Asked(Some(at)) = here {
                self.minute = Some(self.minute.map_or(at, |t| t.min(at)));
            }
            words.push((here.words().into(), c.text, None));
        }
        self.flow(&mut out, &mut col, words);
        if !badges.is_empty() && !aside {
            col.y += self.px(4.0);
            self.framed_words(&mut out, &mut col, &badges, false, &look);
        }
        let mut col = Col { x: ix, w: iw, y: (col.y + self.px(10.0)).max(ar.bottom() + self.px(14.0)) };

        let none = Profile::default();
        let pr = match &s.data {
            // What is known without asking is shown at once.
            None => &none,
            Some(Err(e)) => {
                self.small_lines(&mut out, &mut col, format!("Couldn't load this profile: {e}"), c.muted);
                return (out, col.y);
            }
            Some(Ok(pr)) => pr,
        };
        if s.full {
            let (servers, friends) = self.in_common(user, pr);
            if !(servers.is_empty() && friends.is_empty()) {
                self.profile_tabs(&mut out, &mut col, s.tab, servers.len(), friends.len(), &look);
            }
            if s.tab > 0 {
                self.common_page(&mut out, &mut col, s.tab, servers, friends, &look);
                return (out, col.y);
            }
        }
        use Bit::*;
        let gap = self.px(12.0);
        let side = self.px(248.0);
        if s.full && iw - side - gap >= self.px(300.0) {
            let mut left = Col { w: iw - side - gap, ..col };
            let mut right = Col { x: ix + iw - side, w: side, y: left.y };
            for bit in [Doing, Activity, About, Note] {
                self.profile_bit(&mut out, &mut left, bit, pr, &look);
            }
            for bit in [Dates, Roles, Elsewhere] {
                self.profile_bit(&mut out, &mut right, bit, pr, &look);
            }
            return (out, left.y.max(right.y));
        }
        for bit in [Doing, Activity, About, Dates, Common, Roles, Elsewhere, Note] {
            self.profile_bit(&mut out, &mut col, bit, pr, &look);
        }
        (out, col.y)
    }

    /// Servers and friends in common, which make no sense for oneself.
    fn in_common<'a>(&self, user: Id, pr: &'a Profile) -> (Vec<&'a MutualGuild>, Vec<&'a User>) {
        if user == self.d.me.id {
            return Default::default();
        }
        let servers = pr.mutual_guilds.iter().filter(|g| self.d.guild(g.id).is_some()).collect();
        (servers, pr.mutual_friends.iter().collect())
    }

    /// One part, on its own ground. Nothing is left where there is nothing to say.
    fn profile_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, bit: Bit, pr: &Profile, l: &Base) {
        let (from, top) = (out.len(), col.y);
        let (px, py) = (self.px(12.0), self.px(10.0));
        let mut inner = Col { x: col.x + px, w: col.w - 2 * px, y: top + py };
        let start = inner.y;
        match bit {
            Bit::Doing => self.doing_bit(out, &mut inner, l),
            Bit::Activity => self.activity_bit(out, &mut inner, pr, l),
            Bit::About => self.about_bit(out, &mut inner, pr, l),
            Bit::Dates => self.dates_bit(out, &mut inner, pr, l),
            Bit::Common => self.common_bit(out, &mut inner, pr, l),
            Bit::Roles => self.roles_bit(out, &mut inner, l),
            Bit::Elsewhere => self.elsewhere_bit(out, &mut inner, pr),
            Bit::Note => self.note_bit(out, &mut inner, l),
        }
        if inner.y == start {
            return;
        }
        let r = Rect::new(col.x, top, col.w, inner.y + py - top);
        out.insert(from, Part { r, k: Pk::Box(l.ground, l.ground, l.rad), act: None });
        col.y = r.bottom() + self.px(8.0);
    }

    /// What they say they are doing.
    fn doing_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, l: &Base) {
        let Some(status) = self.d.friend_status(l.user).filter(|_| !l.preview) else { return };
        let text = self.veil(&status).into_owned();
        let c = self.theme.colors.text;
        let tb = self.rich(&[Run { text, st: 0, span: None }], self.theme.fonts.size, c, col.w, l.guild, false);
        let (w, h) = (tb.w, tb.h);
        put(out, Rect::new(col.x, col.y, w, h), Pk::Text(tb, c), None);
        col.y += h;
    }

    /// The call they are in, with what they share.
    fn activity_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, pr: &Profile, l: &Base) {
        if l.preview || pr.profile_limited || self.cfg.streamer || l.user == self.d.me.id {
            return;
        }
        let Some(v) = self.d.activity(l.user, l.guild).cloned() else { return };
        let ch = &self.d.channels[&v.channel_id];
        let picture = match self.d.guild(v.guild_id) {
            Some(g) => {
                let url = (!g.icon.is_empty())
                    .then(|| format!("{}/icons/{}/{}.webp?size=128&animated=false", self.net.http.media, g.id, g.icon));
                Pk::Icon(url, g.name.clone(), g.id)
            }
            None if ch.kind == 1 => Pk::Avatar(Box::new(ch.recipients[0].clone())),
            None => Pk::Icon(self.group_picture(ch), self.d.chan_name(ch.id), ch.id),
        };
        let (label, place) = self.d.activity_words(&v);
        let home = self.d.guild(v.guild_id).map_or("Direct messages", |g| g.name.as_str());
        let sub = place.map_or(home.to_string(), |p| format!("{p}, {home}"));
        let act = Act::Activity(l.user, v.channel_id);
        // In the same call it can be watched right away.
        let conn = v.connection_id.clone();
        let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == v.channel_id) && !self.watches(&conn);
        let shown = v.self_stream && self.shot_there(&conn);
        let watch = if v.self_stream && ours { Act::Watch(conn.clone()) } else { act.clone() };

        let (size, pad) = (self.px(32.0), self.px(8.0));
        let mut row = Rect::new(col.x, col.y, col.w, size + pad);
        let beside = shown && col.w >= self.px(400.0);
        if beside {
            let w = self.px(208.0);
            put(out, Rect::new(col.x, col.y, w, w * 9 / 16), Pk::Shot(conn, l.ground), Some(watch.clone()));
            row = Rect { x: col.x + w + pad, w: col.w - w - pad, ..row };
            col.y += w * 9 / 16;
        } else if shown {
            let h = col.w * 9 / 16;
            put(out, Rect::new(col.x, col.y, col.w, h), Pk::Shot(conn, l.ground), Some(watch.clone()));
            row.y += h + pad;
        }
        let c = self.theme.colors.clone();
        put(out, row, Pk::Hover(l.rad), Some(act));
        put(out, Rect::new(row.x + pad / 2, row.y + pad / 2, size, size), picture, None);
        let x = row.x + size + pad * 3 / 2;
        let line = Rect::new(x, row.y, row.right() - x, row.h / 2);
        put(out, line, Pk::Label(label.into(), Face::Name, c.accent), None);
        put(out, Rect { y: line.bottom(), ..line }, Pk::Label(sub, Face::Small, c.muted), None);
        if beside {
            let words = if matches!(watch, Act::Watch(_)) { "Watch stream" } else { "Go to the call" };
            let h = self.px(32.0);
            let w = (self.tw(words, Face::Ui) + self.px(24.0)).min(row.w - pad);
            let r = Rect::new(row.x + pad / 2, col.y - h, w, h);
            put(out, r, Pk::Button(words.into(), true), Some(watch));
        } else {
            col.y = row.bottom();
        }
    }

    fn about_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, pr: &Profile, l: &Base) {
        let own = pr.guild_member_profile.as_ref().map_or("", |p| &p.bio);
        let bio = if own.is_empty() { &pr.user_profile.bio } else { own };
        if !bio.is_empty() {
            self.head(out, col, "About me");
            col.y = self.markup(out, bio, col.x, col.y, col.w, l.guild, None);
        }
        if pr.profile_limited {
            let words = "They only show the rest of their profile to people they know.";
            self.small_lines(out, col, words.into(), self.theme.colors.muted);
        }
    }

    fn dates_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, pr: &Profile, l: &Base) {
        if let Some(o) = pr.timezone_offset {
            let there = self.cfg.display.utc_clock(crate::now() + o as i64 * 60);
            self.pair(out, col, "Local time", there);
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
            let interval = if self.cfg.display.seconds { 1_000 } else { 60_000 };
            let left = interval - now.as_millis() as u64 % interval;
            let wake = Instant::now() + Duration::from_millis(left);
            self.minute = Some(self.minute.map_or(wake, |t| t.min(wake)));
        }
        self.pair(out, col, "On Fluxer since", crate::date(unix_secs(l.user)));
        if let Some(j) = pr.guild_member.as_ref().and_then(|m| iso_secs(&m.joined_at)) {
            self.pair(out, col, "In this server since", crate::date(j));
        }
    }

    /// Servers and friends in common on the card: some of their pictures and how many.
    fn common_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, pr: &Profile, l: &Base) {
        if l.full {
            return;
        }
        let (servers, friends) = self.in_common(l.user, pr);
        let c = self.theme.colors.clone();
        let count = |n: usize, one: &str| format!("{n} {one}{} in common", if n == 1 { "" } else { "s" });
        let of_servers: Vec<Pk> = servers.iter().take(FACES).filter_map(|g| self.guild_face(g.id)).collect();
        let of_friends: Vec<Pk> = friends.iter().take(FACES).map(|u| Pk::Avatar(Box::new((*u).clone()))).collect();
        let (h, size, step, ring) = (self.px(30.0), self.px(22.0), self.px(16.0), self.px(2.0));
        // The words of both rows begin at the same place.
        let most = of_servers.len().max(of_friends.len()) as i32;
        for (tab, n, one, faces) in [(1, servers.len(), "server", of_servers), (2, friends.len(), "friend", of_friends)]
        {
            if n == 0 {
                continue;
            }
            let row = Rect::new(col.x - self.px(4.0), col.y, col.w + self.px(8.0), h);
            put(out, row, Pk::Hover(l.rad), Some(Act::ProfileTab(tab)));
            let round = if tab == 2 { (size + 2 * ring) * self.round() / 100 } else { l.rad.min(size / 2) };
            for (i, face) in faces.into_iter().enumerate() {
                let r = Rect::new(col.x + i as i32 * step, col.y + (h - size) / 2, size, size);
                if i > 0 {
                    put(out, r.inset(-ring), Pk::Box(l.ground, l.ground, round), None);
                }
                put(out, r, face, None);
            }
            let x = col.x + size + (most - 1) * step + self.px(10.0);
            put(out, Rect::new(x, col.y, col.x + col.w - x, h), Pk::Label(count(n, one), Face::Ui, c.text), None);
            col.y += h;
        }
    }

    /// Roles, highest first, each with its own colour.
    fn roles_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, l: &Base) {
        let mut roles: Vec<(i32, String, u32)> = Vec::new();
        if let Some(g) = self.d.guild(l.guild) {
            let ids = g.members.get(&l.user).map(|m| m.roles.clone()).unwrap_or_default();
            let all = ids.iter().filter_map(|r| g.roles.get(r));
            roles.extend(all.map(|r| (-r.position, r.name.clone(), r.color)));
        }
        if roles.is_empty() {
            return;
        }
        roles.sort();
        let t = self.theme.clone();
        let none = t.colors.muted;
        let roles: Vec<_> =
            roles.into_iter().map(|(_, s, c)| (s, if c == 0 { none } else { 0xff00_0000 | c })).collect();
        self.head(out, col, "Roles");
        col.y += self.px(2.0);
        self.framed_words(out, col, &roles, true, l);
    }

    fn elsewhere_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, pr: &Profile) {
        if pr.connected_accounts.is_empty() || self.cfg.streamer {
            return;
        }
        let c = self.theme.colors.clone();
        self.head(out, col, "Elsewhere");
        for a in &pr.connected_accounts {
            let link = !a.url.is_empty();
            let tw = self.tw(&a.name, Face::Ui).min(col.w) + 1;
            let k = Pk::Label(a.name.clone(), Face::Ui, if link { c.link } else { c.text });
            let act = link.then(|| self.leads(crate::links::plain(&a.name, &a.url), &a.url));
            put(out, Rect::new(col.x, col.y, tw, self.px(24.0)), k, act);
            col.y += self.px(24.0);
        }
    }

    fn note_bit(&mut self, out: &mut Vec<Part>, col: &mut Col, l: &Base) {
        if l.preview || self.cfg.streamer {
            return;
        }
        let c = self.theme.colors.clone();
        let act = Some(Act::EditNote(l.user));
        match self.d.notes.get(&l.user).cloned() {
            Some(note) => {
                self.head(out, col, "Private note");
                let runs = [Run { text: note, st: 0, span: None }];
                let tb = self.rich(&runs, self.theme.fonts.size, c.text, col.w, l.guild, false);
                let (tw, th) = (tb.w, tb.h);
                put(out, Rect::new(col.x, col.y, tw, th), Pk::Text(tb, c.text), act);
                col.y += th;
            }
            None => {
                let (s, line) = ("Add a private note", self.px(20.0));
                let r = Rect::new(col.x, col.y, self.tw(s, Face::Small) + 1, line);
                put(out, r, Pk::Label(s.into(), Face::Small, c.link), act);
                col.y += line;
            }
        }
    }

    // ---- the page of what is in common ----

    fn profile_tabs(&mut self, out: &mut Vec<Part>, col: &mut Col, tab: u8, servers: usize, friends: usize, l: &Base) {
        let c = self.theme.colors.clone();
        let h = self.px(30.0);
        let mut x = col.x;
        for (n, label, many) in [
            (0, "About".to_string(), 1),
            (1, format!("Servers in common {servers}"), servers),
            (2, format!("Friends in common {friends}"), friends),
        ] {
            if many == 0 {
                continue;
            }
            let tw = self.tw(&label, Face::Ui) + self.px(20.0);
            if x + tw > col.x + col.w && x > col.x {
                x = col.x;
                col.y += h;
            }
            let r = Rect::new(x, col.y, tw, h);
            let (fill, ink, act) = match n == tab {
                true => (c.selected, c.selected_text, None),
                _ => (l.bg, c.muted, Some(Act::ProfileTab(n))),
            };
            put(out, r, Pk::Box(fill, fill, l.rad), act);
            put(out, r, Pk::Centre(label, Face::Ui, ink), None);
            x += tw + self.px(4.0);
        }
        col.y += h + self.px(10.0);
    }

    fn guild_face(&self, g: Id) -> Option<Pk> {
        let g = self.d.guild(g)?;
        let host = &self.net.http.media;
        let url =
            (!g.icon.is_empty()).then(|| format!("{host}/icons/{}/{}.webp?size=128&animated=false", g.id, g.icon));
        Some(Pk::Icon(url, g.name.clone(), g.id))
    }

    /// A list of the servers or friends in common, in two columns where there is room.
    fn common_page(
        &mut self,
        out: &mut Vec<Part>,
        col: &mut Col,
        tab: u8,
        servers: Vec<&MutualGuild>,
        friends: Vec<&User>,
        l: &Base,
    ) {
        let c = self.theme.colors.clone();
        let mut rows: Vec<(Pk, String, String, Act)> = Vec::new();
        if tab == 1 {
            for m in servers {
                let (Some(g), Some(face)) = (self.d.guild(m.id), self.guild_face(m.id)) else { continue };
                let sub = if m.nick.is_empty() { String::new() } else { format!("as {}", m.nick) };
                let act = self.first_channel(g.id).map_or(Act::Block, Act::Open);
                rows.push((face, g.name.clone(), sub, act));
            }
        } else {
            rows.extend(friends.into_iter().map(|u| {
                let name = self.d.direct_name(u).to_string();
                (Pk::Avatar(Box::new(u.clone())), name, self.handle_of(u), Act::FullProfile(u.id))
            }));
        }
        let gap = self.px(8.0);
        let across = if col.w >= self.px(520.0) { 2 } else { 1 };
        let w = (col.w - (across - 1) * gap) / across;
        let (h, size, pad) = (self.px(52.0), self.px(36.0), self.px(8.0));
        let n = rows.len() as i32;
        for (i, (face, name, sub, act)) in rows.into_iter().enumerate() {
            let i = i as i32;
            let r = Rect::new(col.x + i % across * (w + gap), col.y + i / across * (h + gap), w, h);
            put(out, r, Pk::Box(l.ground, l.ground, l.rad), Some(act));
            put(out, Rect::new(r.x + pad, r.y + pad, size, size), face, None);
            let x = r.x + size + 2 * pad;
            let mut line = Rect::new(x, r.y + pad, r.right() - pad - x, size);
            if !sub.is_empty() {
                line.h = size / 2;
                put(out, Rect { y: line.bottom(), ..line }, Pk::Label(sub, Face::Small, c.muted), None);
            }
            put(out, line, Pk::Label(name, Face::Name, c.text), None);
        }
        col.y += (n + across - 1) / across * (h + gap);
    }

    // ---- small pieces ----

    fn head(&mut self, out: &mut Vec<Part>, col: &mut Col, s: &str) {
        let h = self.px(20.0);
        put(out, Rect::new(col.x, col.y, col.w, h), Pk::Label(s.into(), Face::Small, self.theme.colors.muted), None);
        col.y += h;
    }

    /// Small text on as many lines as it needs.
    fn small_lines(&mut self, out: &mut Vec<Part>, col: &mut Col, text: String, ink: Color) {
        let size = self.theme.fonts.size * 0.82;
        let tb = self.rich(&[Run { text, st: 0, span: None }], size, ink, col.w, 0, false);
        let (w, h) = (tb.w, tb.h);
        put(out, Rect::new(col.x, col.y, w, h), Pk::Text(tb, ink), None);
        col.y += h;
    }

    /// Something and what it is, at both ends of a line or on two.
    fn pair(&mut self, out: &mut Vec<Part>, col: &mut Col, what: &str, is: String) {
        let c = self.theme.colors.clone();
        let h = self.px(22.0);
        let (a, b) = (self.tw(what, Face::Small), self.tw(&is, Face::Small) + 1);
        put(out, Rect::new(col.x, col.y, col.w, h), Pk::Label(what.into(), Face::Small, c.muted), None);
        let x = if a + b + self.px(8.0) <= col.w {
            col.x + col.w - b
        } else {
            col.y += self.px(18.0);
            col.x
        };
        put(out, Rect::new(x, col.y, b.min(col.w), h), Pk::Label(is, Face::Small, c.text), None);
        col.y += h;
    }

    /// Short facts behind each other with a dot between them, on as many lines as they need.
    fn flow(&mut self, out: &mut Vec<Part>, col: &mut Col, words: Vec<(String, Color, Option<Act>)>) {
        let faint = self.theme.colors.muted;
        let rad = self.px(self.theme.shape.radius as f32);
        let (h, dot) = (self.px(20.0), self.px(15.0));
        let mut x = col.x;
        for (s, ink, act) in words {
            let w = self.tw(&s, Face::Small).min(col.w) + 1;
            if x > col.x && x + dot + w > col.x + col.w {
                x = col.x;
                col.y += h;
            } else if x > col.x {
                put(out, Rect::new(x, col.y, dot, h), Pk::Centre("\u{b7}".into(), Face::Small, faint), None);
                x += dot;
            }
            let r = Rect::new(x, col.y, w, h);
            if act.is_some() {
                let around = Rect::new(r.x - self.px(4.0), r.y, r.w + self.px(8.0), r.h);
                put(out, around, Pk::Hover(rad), act);
            }
            put(out, r, Pk::Label(s, Face::Small, ink), None);
            x += w;
        }
        col.y += h;
    }

    fn chip_width(&mut self, s: &str, dot: bool) -> i32 {
        self.tw(s, Face::Small) + self.px(if dot { 30.0 } else { 16.0 })
    }

    /// Words in small frames, with their colour as a dot or as that of the words.
    fn framed_words(&mut self, out: &mut Vec<Part>, col: &mut Col, all: &[(String, Color)], dot: bool, l: &Base) {
        let c = self.theme.colors.clone();
        let (h, gap, d) = (self.px(22.0), self.px(5.0), self.px(8.0));
        let mut x = col.x;
        for (s, ink) in all {
            let w = self.chip_width(s, dot).min(col.w);
            if x + w > col.x + col.w && x > col.x {
                x = col.x;
                col.y += h + gap;
            }
            let r = Rect::new(x, col.y, w, h);
            put(out, r, Pk::Box(c.border, l.bg, l.rad.min(h / 2)), None);
            if dot {
                let round = if self.round() < 20 { 0 } else { d / 2 };
                let at = Rect::new(r.x + d, r.y + (h - d) / 2, d, d);
                put(out, at, Pk::Box(*ink, *ink, round), None);
                let tx = at.right() + self.px(6.0);
                let label = Rect::new(tx, r.y, r.right() - self.px(6.0) - tx, h);
                put(out, label, Pk::Label(s.clone(), Face::Small, c.text), None);
            } else {
                put(out, r.inset(self.px(2.0)), Pk::Centre(s.clone(), Face::Small, *ink), None);
            }
            x += w + gap;
        }
        col.y += h;
    }

    /// What the card of someone stands beside: the name or the picture that was clicked. In
    /// a list it is the whole width of that, so that the others in it can still be seen.
    pub(crate) fn card_place(&self, user: Id) -> Rect {
        let (x, y) = self.mouse;
        let hit = self.hit(x, y).filter(|h| matches!(h.act, Act::Profile(u) | Act::Viewer(u) if u == user));
        let r = hit.map_or(Rect::new(x, y, 0, 0), |h| h.r);
        let list = [self.area_side, self.area_right].into_iter().find(|a| a.contains(x, y));
        match list {
            Some(a) => Rect { x: a.x, w: a.w, ..r },
            None => r,
        }
    }

    pub(super) fn profile_view(&mut self, cv: &mut Canvas, s: &mut Sheet) -> f32 {
        let user = s.user;
        let m = self.px(8.0);
        let (sw, sh) = self.size;
        let w = self.px(if s.full { 760.0 } else { 330.0 }).min(sw - if s.full { 4 * m } else { 0 });
        let phone = self.paged();
        let w = if phone { sw } else { w };
        let (out, y) = self.profile_parts(s, w, None);
        let y = y + self.px(8.0);
        let buttons = self.px(if s.full { 56.0 } else { 52.0 });
        let quick = self.can_write_card(user);
        let write = self.card_field_height() + m;
        let foot = buttons + if quick { write } else { 0 };
        let (at, full) = (s.at, s.full);
        // The lists at both sides stay in sight where there is room.
        let limits = (self.area_side.right().max(self.area_rail.right()), Some(self.area_right).filter(|r| !r.empty()));
        let limits = (limits.0, limits.1.map_or(sw, |r| r.x));
        // A page has a steady height, so switching tabs doesn't move it.
        let steady = self.px(720.0).min(sh - 4 * m);
        let place = |y: i32| {
            if phone {
                let h = if full { sh } else { (y + foot).min(sh * 9 / 10) };
                return Rect::new(0, sh - h, sw, h);
            }
            if full {
                return Rect::new((sw - w) / 2, (sh - steady) / 2, w, steady);
            }
            let h = (y + foot).min(sh - 2 * m);
            let (x, y) = card_spot(at, (w, h), (sw, sh), m, limits);
            Rect::new(x, y, w, h)
        };
        // While the rest of a profile comes in, how it looked before and how far that is.
        let before = self.card_filled().map(|part| {
            let data = s.data.take();
            let (out, y) = self.profile_parts(s, w, None);
            s.data = data;
            (out, y + self.px(8.0), part)
        });
        let r = match &before {
            Some((_, was, part)) => {
                self.motion.card = place(*was).union(&place(y));
                place(was + ((y - was) as f32 * part) as i32)
            }
            None => place(y),
        };
        match (phone, full) {
            (true, true) => _ = self.full_panel(cv),
            (true, false) => _ = self.sheet_panel(cv, r.h),
            _ => self.panel(cv, r),
        }
        let edge = self.px(3.0);
        let body = Rect::new(r.x, r.y + edge, r.w, r.h - foot - edge);
        let scroll = s.scroll.min((y - (r.h - foot)).max(0) as f32);
        let guild = self.guild_of(self.chan);
        let old = cv.push_clip(body);
        self.lively = true;
        let from = before.map(|(was, _, part)| {
            let n = self.hits.len();
            self.parts_view(cv, &was, (r.x, r.y - scroll as i32), body, 0, guild);
            self.hits.truncate(n);
            let was = cv.copy(cv.clip);
            let inner = Rect::new(body.x + edge, body.y, body.w - 2 * edge, body.h);
            cv.fill(
                inner,
                if self.theme.shape.rule == Rule::Double { self.theme.colors.bg } else { self.theme.colors.raised },
            );
            (was, part)
        });
        self.parts_view(cv, &out, (r.x, r.y - scroll as i32), body, 0, guild);
        self.lively = false;
        if let Some((was, part)) = from {
            cv.blend_from(cv.clip, &was, part);
        }
        cv.clip = old;
        let mut acts: Vec<(&str, Act)> = Vec::new();
        if user == self.d.me.id {
            acts.push(("Edit profile", Act::Settings(crate::me::Page::Profile)));
        } else if self.can_message(user) {
            if quick {
                let pad = self.px(if s.full { 24.0 } else { 16.0 });
                let field = Rect::new(r.x + pad, r.bottom() - foot + m, r.w - 2 * pad, write - m);
                self.card_field(cv, s, field);
            }
            acts.push(("Open chat", Act::Message(user)));
        }
        if !s.full {
            acts.push(("Full profile", Act::FullProfile(user)));
        }
        if s.full {
            // Asking, or answering, is worth a button. The rest is in the menu.
            let first = self.bond_items(user).into_iter().next();
            acts.extend(first.and_then(|(label, act)| match label.as_str() {
                "Add friend" => Some(("Add friend", act)),
                "Accept friend request" => Some(("Accept request", act)),
                "Unblock" => Some(("Unblock", act)),
                _ => None,
            }));
        }
        let noted = self.hits.iter().any(|h| matches!(h.act, Act::EditNote(_)) && h.r.h >= self.px(16.0));
        if s.full && user != self.d.me.id && !self.cfg.streamer && !noted {
            acts.push(("Private note", Act::EditNote(user)));
        }
        acts.push(("More", Act::PersonMenu(user, self.guild_of(self.chan))));
        if y > r.h - foot {
            // More is below than fits.
            let inner = Rect::new(body.x + edge, body.bottom(), body.w - 2 * edge, self.px(1.0));
            cv.fill(inner, self.theme.colors.border);
        }
        let gap = self.px(4.0);
        let k = self.px(if phone { 40.0 } else { 32.0 });
        let mut b = Rect::new(r.x + self.px(if s.full { 24.0 } else { 16.0 }), r.bottom() - buttons + m, 0, k);
        let end = r.right() - 2 * m - if s.full { k + gap } else { 0 };
        let labels: i32 = acts.iter().map(|(label, _)| self.tw(label, Face::Ui)).sum();
        let mut pad = ((end - b.x + gap - labels) / acts.len() as i32 - gap).min(self.px(20.0));
        if pad < self.px(6.0) {
            // The person's menu also has their profile, ID and friend actions.
            b.x = r.x + m;
            acts.truncate(1);
            acts.push(("More", Act::PersonMenu(user, self.guild_of(self.chan))));
            let labels = self.tw(acts[0].0, Face::Ui) + self.tw("More", Face::Ui);
            pad = self.px(20.0).min(((end - b.x - gap - labels) / 2).max(0));
        }
        for (i, (label, act)) in acts.into_iter().enumerate() {
            b.w = (self.tw(label, Face::Ui) + pad).min(end - b.x);
            self.button(cv, b, label, act, i == 0);
            b.x += b.w + gap;
        }
        if s.full {
            let x = Rect::new(r.right() - k - 2 * m, b.y, k, k);
            self.cross(cv, x, Act::Close);
        }
        scroll
    }

    /// The card inside `r`, only to look at.
    pub fn preview_card(&mut self, cv: &mut Canvas, r: Rect, s: &Sheet, name: Option<(String, Id)>) {
        let guild = name.as_ref().map_or(0, |n| n.1);
        let (out, y) = self.profile_parts(s, r.w, name);
        let r = Rect::new(r.x, r.y, r.w, (y + self.px(12.0)).min(r.h));
        self.panel(cv, r);
        let old = cv.push_clip(r.inset(self.px(3.0)));
        let n = self.hits.len();
        self.lively = true;
        self.parts_view(cv, &out, (r.x, r.y), r, 0, guild);
        self.lively = false;
        self.hits.truncate(n);
        cv.clip = old;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_card_covers_neither_what_was_clicked_nor_the_lists() {
        let (size, window, m) = ((330, 500), (1240, 900), 8);
        let limits = (292, 1010);
        let spot = |at: Rect| card_spot(at, size, window, m, limits);
        // Someone in a voice channel on the left, someone in the list on the right.
        assert_eq!(spot(Rect::new(60, 230, 232, 28)), (300, 230));
        assert_eq!(spot(Rect::new(1010, 300, 230, 40)), (1010 - 8 - 330, 300));
        // A name in the chat, and one further right that has no room on that side.
        assert_eq!(spot(Rect::new(350, 100, 80, 20)), (438, 100));
        assert_eq!(spot(Rect::new(800, 100, 60, 20)), (800 - 8 - 330, 100));
        // Near the foot it moves up.
        assert_eq!(spot(Rect::new(350, 850, 80, 20)).1, 900 - 500 - 8);
        // Where nothing fits it is at least all in the window.
        assert_eq!(card_spot(Rect::new(100, 20, 200, 20), size, (400, 600), m, (0, 400)), (62, 20));
    }
}
