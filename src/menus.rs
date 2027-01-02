//! What a right click offers, in the order that Fluxer has it. What only nyxr
//! has stands together, above the entries that take something away.

use crate::admin::{ask, gap, req, sure, Ask, MESSAGES};
use crate::app::{Act, App, Popup, Tab};
use crate::express::{self, Piece};
use crate::images::PreviewSource;
use crate::keep::Keep;
use crate::model::{Channel, Emoji, Favorite, Gif, Id, Message};
use crate::net::enc;
use crate::view::menu::{arranged, danger};
use serde_json::{json, Value};

type Item = (String, Act);

/// It went out to the channels that follow this one.
const PUBLISHED: u32 = 1;
/// It came from a channel that this one follows.
const COPY: u32 = 2;

/// Where Fluxer sends a text to be translated.
fn translator(text: &str) -> String {
    // Longer addresses are refused.
    let text: String = text.chars().take(1500).collect();
    format!("https://translate.google.com/?sl=auto&tl=auto&text={}&op=translate", enc(&text))
}

/// Takes the entries out that can't be undone or that report someone.
fn split(items: Vec<Item>) -> (Vec<Item>, Vec<Item>) {
    items.into_iter().partition(|i| !danger(&i.1) && !matches!(i.1, Act::Report(_)))
}

fn copy(what: &str, s: impl ToString) -> Item {
    (format!("Copy {what}"), Act::CopyText(s.to_string()))
}

/// Whether holding Shift answers the question before this with yes. That goes for what
/// concerns one message or something as small. Channels, roles, servers and people always
/// need an answer.
fn slight(a: &Act) -> bool {
    match a {
        Act::Delete(_)
        | Act::UnFav(_)
        | Act::NoPicture(_, true)
        | Act::ReplyMention(true)
        | Act::Inbox(crate::inbox::Do::ReadAll) => true,
        Act::Do(r) => r.method == "DELETE" && (r.path.contains("/messages/") || r.path.starts_with("/invites/")),
        _ => false,
    }
}

impl App {
    fn picker_menu(&mut self, items: Vec<Item>) {
        if matches!(self.popup, Some(Popup::Picker { tab: Tab::Gifs | Tab::Favs, .. })) {
            self.under = self.popup.take().map(Box::new);
        }
        self.show_menu(items);
    }

    pub(crate) fn gif_menu(&mut self, g: Box<Gif>) {
        let http = &self.net.http;
        let download = PreviewSource::formats(http, &g.media, u32::MAX)
            .into_iter()
            .next()
            .map(PreviewSource::into_url)
            .or_else(|| http.preview_source(&g.proxy_src, &g.src));
        let mut items = vec![("Send".into(), Act::Gif(g.clone())), ("Copy link".into(), Act::CopyText(g.url.clone()))];
        items.extend(download.map(download_item));
        items.push(gap());
        let keep = Keep::gif(&g.provider, &g.id, &g.url);
        items.push(match self.stars.find(&keep) {
            Some(id @ 1..) => ("Remove from favourites".into(), Act::AskUnFav(id)),
            _ => ("Add to favourites".into(), Act::FavGif(g)),
        });
        self.picker_menu(items);
    }

    pub(crate) fn favorite_menu(&mut self, f: Box<Favorite>) {
        let http = &self.net.http;
        let download = http
            .preview_source("", &f.url)
            .or_else(|| {
                PreviewSource::formats(http, &f.media, u32::MAX).into_iter().next().map(PreviewSource::into_url)
            })
            .or_else(|| http.preview_source(&f.proxy_url, ""));
        let edit = || req("PATCH", format!("/users/@me/favorites/{}", f.id), json!({}), "");
        let mut items = vec![
            ("Send".into(), Act::Fav(f.clone())),
            ("Rename".into(), ask("Rename favourite".into(), &f.name, "Name", "favorite_name", edit())),
            (
                "Edit tags".into(),
                ask("Edit tags".into(), &f.tags.join(", "), "Tags separated by commas", "favorite_tags", edit()),
            ),
            gap(),
            ("Copy link".into(), Act::CopyText(f.send_url().into())),
        ];
        items.extend(download.map(download_item));
        items.extend([gap(), ("Remove from favourites".into(), Act::AskUnFav(f.id))]);
        self.picker_menu(items);
    }

    /// The entries of the open menu, for the tests. What does nothing now is in brackets.
    pub(crate) fn menu_words(&self) -> String {
        let Some(Popup::Menu { items, .. }) = &self.popup else { return "none".into() };
        let word = |(s, a): &(String, Act)| if matches!(a, Act::Text(_, false)) { format!("({s})") } else { s.clone() };
        items.iter().map(word).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ")
    }

    /// After a click: with Shift held a small question is answered at once.
    pub(crate) fn skip_question(&mut self) {
        let Some(Popup::Menu { items, .. }) = &self.popup else { return };
        if let ([(_, yes), (_, Act::Close)], true) = (items.as_slice(), self.shift) {
            if slight(yes) {
                let yes = yes.clone();
                self.act(yes);
            }
        }
    }

    fn show_menu(&mut self, items: Vec<Item>) {
        self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items: arranged(items) });
    }

    pub(crate) fn erase_in(&self, id: Id) -> Option<Item> {
        let c = self.d.channels.get(&id)?;
        if c.kind == 4 || !c.has_text() && !c.is_forum() || self.system_dm(id) {
            return None;
        }
        Some(("Delete my messages".into(), Act::Erase(id, false)))
    }

    fn publish_item(&self, m: &Message) -> Option<Item> {
        let on = |g: Id| !self.d.guild(g).is_some_and(|g| g.announcements_off);
        let news = self.d.channels.get(&m.channel_id).is_some_and(|c| c.kind == 5 && on(c.guild_id));
        let plain = m.kind == 0 && m.poll.is_none() && m.message_snapshots.is_empty();
        let may = m.author.id == self.d.me.id || self.d.can_in(m.channel_id, MESSAGES);
        let r = req("POST", format!("/channels/{}/messages/{}/crosspost", m.channel_id, m.id), json!({}), "Published.");
        (news && plain && m.flags & (PUBLISHED | COPY) == 0 && may && self.d.silenced(m.channel_id).is_none())
            .then(|| ("Publish".into(), Act::Do(Box::new(r))))
    }

    /// Opens a page that translates a message, as Fluxer does.
    fn translate_item(&self, m: &Message) -> Option<Item> {
        let hidden = m.webhook_id == 0 && self.d.blocked(m.author.id) && !self.revealed.contains(&m.id);
        if !self.cfg.display.translate || crate::system::is(m.kind) || hidden {
            return None;
        }
        // What is hidden stays so: only what can be read here is sent.
        let words = self.text_items(m).into_iter().find_map(|(s, a)| match a {
            Act::CopyText(t) if s == "Copy text" => Some(t),
            _ => None,
        })?;
        Some(("Open in Google Translate".into(), Act::Url(translator(&words))))
    }

    /// Whether the reactions of others can be taken away.
    pub(crate) fn clears_reactions(&self, m: &Message) -> bool {
        // Nothing changes in a closed thread.
        let open = self.d.channels.get(&m.channel_id).is_some_and(|c| c.guild_id != 0 && !c.archived());
        open && self.d.can_in(m.channel_id, MESSAGES)
    }

    fn clear_items(&self, m: &Message) -> Vec<Item> {
        if m.reactions.is_empty() || !self.clears_reactions(m) {
            return vec![];
        }
        let each = m.reactions.iter().map(|r| (express::label(&r.emoji), self.clear_reaction(m, &r.emoji)));
        let path = format!("/channels/{}/messages/{}/reactions", m.channel_id, m.id);
        let all = sure("Remove every reaction from this message".into(), req("DELETE", path, Value::Null, ""));
        vec![("Remove reactions".into(), Act::More(each.collect())), ("Remove all reactions".into(), all)]
    }

    pub(crate) fn clear_reaction(&self, m: &Message, e: &Emoji) -> Act {
        let path = format!("/channels/{}/messages/{}/reactions/{}", m.channel_id, m.id, crate::tips::code(e));
        Act::Do(Box::new(req("DELETE", path, Value::Null, "")))
    }

    /// The menu of a message, or of an emoji or a sticker in it.
    pub(crate) fn msg_menu(&mut self, id: Id, piece: Option<&Piece>) {
        let chan = self.chan;
        let me = self.d.me.id;
        let Some(m) = self.log().msgs.iter().find(|m| m.id == id).cloned() else { return };
        let system = self.system_dm(chan);
        let open = !system && self.d.silenced(chan).is_none();
        let mut v: Vec<Item> = Vec::new();
        if self.may_react(&m) {
            v.push(("Quick reactions".into(), Act::Quicks(id)));
            v.push(("Add reaction".into(), Act::Picker(Tab::Emoji, Some(id))));
        }
        if let Some(r) = m.reactions.first() {
            v.push(("View reactions".into(), Act::Express(express::Do::Who(id, r.emoji.clone()))));
        }
        v.push(gap());
        v.extend(piece.map(|p| self.piece_items(p)).unwrap_or_default());
        v.push(gap());
        let shown: Vec<Id> = piece.iter().filter(|p| p.sticker).map(|p| p.e.id).collect();
        v.extend(self.media_items(&m, &shown));
        v.push(gap());
        if self.sel.is_some() {
            v.push(("Copy selection".into(), Act::CopyText(self.selected())));
        }
        v.extend(self.translate_item(&m));
        v.push(gap());
        if m.author.id == me && open && m.editable() {
            v.push(("Edit message".into(), Act::Edit(id)));
        }
        v.extend(self.poll_items(&m));
        if open && !matches!(m.kind, 18 | 21 | 99) {
            v.push(("Reply".into(), Act::Reply(id)));
        }
        if matches!(m.kind, 0 | 19) && !system && m.poll.is_none() && !m.source_deleted() {
            v.push(("Forward".into(), Act::Forward(id)));
        }
        v.extend(self.start_items(&m));
        v.extend(self.publish_item(&m));
        v.push(gap());
        let (plain, markdown): (Vec<_>, Vec<_>) =
            self.text_items(&m).into_iter().partition(|(s, _)| s != "Copy Markdown");
        #[cfg(target_os = "android")]
        if let Some((_, Act::CopyText(text))) = plain.iter().find(|(s, _)| s == "Copy text") {
            v.push(("Select text".into(), Act::SelectText(text.clone())));
        }
        v.extend(plain);
        let (pins, previews): (Vec<_>, Vec<_>) =
            self.message_items(&m).into_iter().partition(|(s, _)| s.ends_with("in message"));
        v.extend(pins);
        v.push(self.bookmark_entry(&m));
        self.kept_ask();
        v.push(("Mark as unread".into(), Act::MarkUnread(id)));
        v.push(copy("message link", self.link_to(&m)));
        v.extend(previews);
        v.push(gap());
        // Only nyxr has these.
        let (tools, deeds) = split(self.judge_message_items(&m));
        if m.webhook_id == 0 {
            v.push(("User actions".into(), Act::PersonMenu(m.author.id, self.guild_of(chan))));
            v.push(copy("user ID", m.author.id));
        }
        v.extend(markdown);
        v.push(Ask::jump_to_date());
        v.extend(tools);
        v.extend(deeds);
        v.push(gap());
        v.extend(self.clear_items(&m));
        if self.may_delete(&m) {
            v.push(("Delete message".into(), Act::AskDelete(id)));
        }
        if m.author.id != me && matches!(m.kind, 0 | 19) && !m.source_deleted() && !system {
            let person = if m.webhook_id == 0 { m.author.id } else { 0 };
            let (_, report) = crate::report::Target::Message(chan, id, person).item();
            v.push(("Report message".into(), report));
        }
        v.push(gap());
        v.push(copy("message ID", id));
        self.show_menu(v);
    }

    /// What was sent with a message: to keep, to copy and to save.
    fn media_items(&self, m: &Message, shown: &[Id]) -> Vec<Item> {
        let (chan, id) = (m.channel_id, m.id);
        let mut v: Vec<Item> = Vec::new();
        let known = |s: &&Emoji| self.d.guilds.iter().any(|g| g.stickers.iter().any(|o| o.image.id == s.id));
        for s in m.stickers.iter().filter(known).filter(|s| !shown.contains(&s.id)) {
            let on = self.d.prefs.stickers.contains(&s.id);
            let what = if on { "Remove this sticker from favourites" } else { "Favourite this sticker" };
            v.push((what.into(), Act::FavSticker(s.id)));
        }
        let mut fav = |what: &str, k: crate::keep::Keep| {
            let s = match self.stars.find(&k) {
                Some(_) => format!("Remove {what} from favourites"),
                None => format!("Favourite {what}"),
            };
            v.push((s, Act::Keep(Box::new(k))));
        };
        for a in &m.attachments {
            if ["image/", "video/", "audio/"].iter().any(|k| a.media.content_type.starts_with(k)) {
                fav(&a.filename, crate::keep::Keep::file(chan, id, a.id, &a.media.url));
            }
        }
        for (n, e) in m.embeds.iter().enumerate().filter(|_| !m.previews_hidden() && !m.source_deleted()) {
            if e.image.is_some() || e.video.is_some() || e.thumbnail.is_some() {
                let what = if e.kind == "gifv" { "this GIF" } else { "this preview" };
                fav(what, crate::keep::Keep::embed(chan, id, n, e));
            }
        }
        v.extend(self.file_items(m));
        v
    }

    /// The menu of a channel, a category, a thread or a conversation.
    pub(crate) fn chan_menu(&mut self, id: Id) {
        let c = self.d.channels.get(&id).cloned().unwrap_or_default();
        let mut v = self.call_items(&c, id);
        v.push(gap());
        let readable = c.has_text() || c.is_forum();
        if c.kind == 4 {
            v.push(("Mark category as read".into(), Act::MarkCategory(id)));
        } else if readable {
            v.push(("Mark as read".into(), Act::MarkRead(id)));
        }
        if self.chan != 0 && id != self.chan && self.d.sees(id) && readable {
            v.push(("Open in new tab".into(), Act::Tab(crate::tabs::Action::Add(id))));
        }
        let dm = matches!(c.kind, 1 | 3);
        if c.has_text() && !c.is_thread() {
            if dm {
                v.push(gap());
            }
            let fav = self.d.prefs.channels.iter().any(|c| c.channel == id);
            let l = if fav { "Remove from favourites" } else { "Add to favourites" };
            v.push((l.into(), Act::FavChan(id)));
        }
        v.push(gap());
        if c.kind == 4 {
            v.extend(self.collapse_items(&c));
        }
        let other = c.recipients.first().filter(|_| c.kind == 1).map(|u| u.id);
        let (mut friend, mut last) = (vec![], vec![]);
        if let Some(u) = other {
            v.push(("View profile".into(), Act::FullProfile(u)));
            let (idle, able) = (self.d.in_voice(id).is_empty(), self.can_ring(id, u));
            if self.net.http.voice && self.voice.call.as_ref().is_none_or(|c| c.chan != id) && (able || !idle) {
                v.push(if idle { ("Call".into(), Act::Call(id)) } else { ("Join the call".into(), Act::Join(id)) });
            }
            v.push(("Edit note".into(), Act::EditNote(u)));
            let (nick, rest): (Vec<_>, Vec<_>) =
                self.bond_items(u).into_iter().partition(|(s, _)| s == "Friend nickname");
            v.extend(nick);
            friend = rest;
        }
        v.extend(self.invite_items(id));
        v.extend(self.d.follow_item(id));
        if !c.url.is_empty() {
            v.push(("Open link".into(), self.leads(false, &c.url)));
            v.push(copy("link", &c.url));
        }
        if readable && !c.is_thread() && !dm {
            v.push(copy("channel link", self.channel_link(id)));
        }
        v.push(gap());
        v.extend(self.quiet_items(id));
        let (thread, gone) = split(self.thread_items(id));
        v.extend(thread);
        last.extend(gone);
        v.push(gap());
        let (stage, gone) = split(self.stage_menu(id));
        v.extend(stage);
        last.extend(gone);
        let (group, gone) = split(self.group_items(id));
        v.extend(group);
        let mut ends = gone;
        let (direct, gone) = split(self.d.direct_items(id));
        v.extend(direct);
        ends.extend(gone);
        let (edit, gone) = split(self.channel_items(id));
        v.extend(edit);
        v.extend(self.hook_items(id));
        last.extend(gone);
        v.push(gap());
        v.extend(friend);
        v.push(gap());
        if id == self.chan && c.has_text() {
            v.push(Ask::jump_to_date());
        }
        v.push(gap());
        last.extend(self.erase_in(id));
        last.extend(ends);
        let mut ids = Vec::new();
        if c.is_thread() {
            ids.push(copy("thread link", self.channel_link(id)));
        }
        ids.extend(other.map(|u| copy("user ID", u)));
        if dm {
            ids.push(copy("channel link", self.channel_link(id)));
        }
        ids.push(copy(if c.is_thread() { "thread ID" } else { "channel ID" }, id));
        // Fluxer has the number of a channel above what deletes it, and all others below.
        let above = !dm && !c.is_thread() && c.kind != 4;
        let (first, second) = if above { (ids, last) } else { (last, ids) };
        v.extend(first);
        v.push(gap());
        v.extend(second);
        self.show_menu(v);
    }

    fn collapse_items(&self, c: &Channel) -> Vec<Item> {
        let shut = &self.cfg.collapsed;
        let all: Vec<Id> =
            self.d.channels.values().filter(|x| x.kind == 4 && x.guild_id == c.guild_id).map(|x| x.id).collect();
        let every = all.iter().all(|id| shut.contains(id));
        vec![
            (if shut.contains(&c.id) { "Expand category" } else { "Collapse category" }.into(), Act::Collapse(c.id)),
            (
                if every { "Expand all categories" } else { "Collapse all categories" }.into(),
                Act::CollapseAll(c.guild_id, !every),
            ),
        ]
    }

    /// Joining and leaving, and what can be shown to the others.
    fn call_items(&self, c: &Channel, id: Id) -> Vec<Item> {
        let mut v: Vec<Item> = Vec::new();
        if let Some(c) = self.voice.call.as_ref().filter(|c| c.chan == id) {
            if self.has_cameras() {
                v.push(("Watch cameras".into(), Act::Cameras));
            }
            if self.may_choose(self.watch.as_ref()) {
                v.push(("Choose streams".into(), Act::ChooseStreams));
            }
            if c.live {
                v.push(("Voice overview".into(), Act::CallGrid));
            }
            if (!self.touch.on || c.live) && self.may_share() {
                v.push(c.camera_item());
            }
            if c.screen_sound {
                v.push(("Stop sharing sound".into(), Act::StopScreenSound));
            }
            if (!self.touch.on || c.live) && self.may_share() {
                if c.sharing() {
                    v.push(("Stream quality".into(), Act::ShareScreen));
                }
                v.push(c.share_item());
            }
        }
        if self.net.http.voice && c.is_voice() {
            let ours = self.voice.call.as_ref().is_some_and(|c| c.chan == id);
            v.push(if ours { ("Leave".into(), Act::Leave) } else { ("Join".into(), Act::Join(id)) });
            v.push(("Open the chat".into(), Act::Open(id)));
        }
        v
    }

    /// What a server notifies of, which of it is on, and the rest of its alerts.
    fn notice_items(&self, g: Id) -> Vec<Item> {
        let now = self.d.gset.get(&g).map_or(3, |s| s.message_notifications);
        let level = |(n, name): (i32, &str)| {
            let text = if n == now { format!("{name} (current)") } else { name.into() };
            (text, Act::Notify(g, 0, crate::notify::Change::Level(n)))
        };
        let mut v: Vec<Item> =
            [(0, "All messages"), (1, "Only mentions"), (2, "Nothing"), (3, "Server default")].map(level).into();
        v.extend([gap(), ("Mentions and mobile alerts".into(), Act::ServerAlerts(g))]);
        v
    }

    pub(crate) fn guild_menu(&mut self, g: Id) {
        let mut v = vec![("Mark all as read".into(), Act::MarkGuild(g))];
        v.extend(self.invite_channel(g).into_iter().flat_map(|c| self.invite_items(c)));
        let (own, mut last) = split(self.guild_items(g));
        v.extend(own);
        v.push(gap());
        v.push(("Notifications".into(), Act::More(self.notice_items(g))));
        v.extend(self.mute_items(g, 0, "server"));
        v.push(self.d.hide_muted_item(g));
        v.push(gap());
        v.push(("Unread badges".into(), Act::BadgeMenu(g, 0)));
        v.extend(self.move_items(crate::folders::What::Server(g)));
        v.push(gap());
        v.push(("Delete my messages".into(), Act::Erase(g, true)));
        // Reporting comes before leaving.
        last.sort_by_key(|i| !matches!(i.1, Act::Report(_)));
        v.extend(last.into_iter().filter(|i| !i.0.is_empty()));
        v.push(gap());
        v.push(copy("server ID", g));
        self.show_menu(v);
    }
}

fn download_item(url: String) -> Item {
    let name = crate::save::name_in(&url);
    ("Download".into(), Act::Save(url, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_to_translate_is_encoded_and_not_too_long() {
        assert_eq!(
            translator("Grüß dich & co?"),
            "https://translate.google.com/?sl=auto&tl=auto&text=Gr%C3%BC%C3%9F%20dich%20%26%20co%3F&op=translate"
        );
        assert!(translator(&"a".repeat(9000)).len() < 1600);
    }
}
