//! What the app does with events, without a window or a server.

use super::*;
use crate::canvas::Canvas;
use crate::net::fake;
use std::io::{Read, Write};
use std::sync::mpsc::Receiver;

const ME: Id = 1;
const MIRA: Id = 2;
const TEA: Id = 10;
const ROCKS: Id = 20;
/// Channels of the first server, and one of the second.
const GENERAL: Id = 100;
const RANDOM: Id = 101;
const FORUM: Id = 102;
const QUARTZ: Id = 200;

struct Desk {
    a: App,
    ev: Receiver<Ev>,
    /// What the gateway was told.
    sent: Receiver<Value>,
    px: Vec<u32>,
}

fn ready() -> Value {
    json!({
        "session_id": "s", "user": {"id": "1", "username": "me"}, "users": [{"id": "2", "username": "mira"}],
        "guilds": [
            {"id": "10", "properties": {"name": "Tea"}, "threads": [], "channels": [
                {"id": "100", "name": "general", "last_message_id": "1000"},
                {"id": "101", "name": "random", "last_message_id": "1000"},
                {"id": "102", "name": "questions", "type": 15}]},
            {"id": "20", "properties": {"name": "Rocks"}, "channels": [
                {"id": "200", "name": "quartz", "last_message_id": "1000"}]}],
        "read_states": [
            {"id": "100", "last_message_id": "1000"}, {"id": "101", "last_message_id": "1000"},
            {"id": "200", "last_message_id": "1000"}],
        "user_settings": {"guild_folders": [{"guild_ids": ["10", "20"]}]},
    })
}

/// An app right after READY. No request gets an answer.
fn desk() -> Desk {
    desk_at("http://127.0.0.1:1".into())
}

fn desk_at(api: String) -> Desk {
    let (net, ev, sent) = fake(api);
    let mut cfg = Config::load();
    (cfg.animate, cfg.notify) = (false, false);
    let mut a = App::new(net, cfg, 1.0);
    a.headless = true;
    a.resize(1100, 740, 1.0);
    let mut d = Desk { a, ev, sent, px: vec![] };
    d.on(Ev::Ready(Box::new(from(ready()))));
    d
}

fn from<T: serde::de::DeserializeOwned>(v: Value) -> T {
    serde_json::from_value(v).unwrap()
}

fn msg(id: Id, chan: Id, author: Id) -> Message {
    let guild = if chan < QUARTZ { TEA } else { ROCKS };
    from(json!({
        "id": id.to_string(), "channel_id": chan.to_string(), "guild_id": guild.to_string(),
        "author": {"id": author.to_string(), "username": format!("u{author}")}, "content": format!("words {id}"),
    }))
}

impl Desk {
    fn on(&mut self, e: Ev) {
        self.a.on_ev(e);
    }
    fn said(&mut self, id: Id, chan: Id, author: Id) {
        self.on(Ev::Create(Box::new(msg(id, chan, author))));
    }
    /// Opens a channel with these messages in it.
    fn open(&mut self, chan: Id, ids: std::ops::Range<Id>) {
        self.a.open(chan);
        self.page(At::Newest, ids);
    }
    fn page(&mut self, at: At, ids: std::ops::Range<Id>) {
        let channel = self.a.chan;
        let request = self.a.log().want.unwrap_or_default();
        self.on(Ev::Messages { request, channel, at, res: Ok(ids.map(|i| msg(i, channel, MIRA)).collect()) });
    }
    fn ids(&mut self) -> Vec<Id> {
        self.a.log().msgs.iter().map(|m| m.id).collect()
    }
    /// The subscriptions sent since the last look.
    fn subs(&self) -> Vec<Value> {
        self.sent.try_iter().filter(|v| v["op"] == 14).map(|mut v| v["d"]["subscriptions"].take()).collect()
    }
    fn paint(&mut self) {
        let (w, h) = self.a.size;
        self.px.resize((w * h) as usize, 0);
        let r = std::mem::take(&mut self.a.dirty);
        let mut cv = Canvas { buf: &mut self.px, w, clip: r };
        self.a.paint(&mut cv);
    }
}

#[test]
fn pasting_an_attachment_in_a_profile_never_adds_it_to_the_channel() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("channel draft");
    d.a.act(Act::Profile(MIRA));
    d.paint();
    d.a.pasted("private note");
    d.on(crate::attach::attached("private.png".into(), vec![1]));
    d.a.act(Act::Close);
    assert!(d.a.files.is_empty());
    assert_eq!(d.a.ed_text, "channel draft");
    d.a.undo_text(false);
    assert!(d.a.ed_text.is_empty());
}

#[test]
fn late_pastes_and_files_do_not_follow_focus() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("draft");
    let channel = d.a.input_tx();
    d.a.act(Act::Profile(MIRA));
    d.paint();
    let profile = d.a.input_tx();
    d.a.act(Act::Close);
    profile(Ev::Clipboard(Clip::Text("private".into())));
    let next = |d: &Desk| d.ev.try_iter().find(|e| matches!(e, Ev::Input(..))).unwrap();
    d.on(next(&d));
    assert_eq!(d.a.ed_text, "draft");
    d.a.begin_edit(999, "editing", vec![]);
    channel(Ev::Clipboard(Clip::Text("late".into())));
    d.on(next(&d));
    assert_eq!(d.a.ed_text, "editing");
    d.a.end_edit();
    d.open(RANDOM, 990..1001);
    channel(crate::attach::attached("private.txt".into(), vec![1]));
    d.on(next(&d));
    assert!(d.a.files.is_empty());
    d.a.undo_text(false);
    assert!(d.a.ed_text.is_empty());
    d.a.open(GENERAL);
    channel(Ev::Clipboard(Clip::Text(" here".into())));
    d.on(next(&d));
    assert_eq!(d.a.ed_text, "draft here");
}

#[test]
fn finishing_a_forum_upload_keeps_files_renamed_in_the_meantime() {
    let mut d = desk();
    d.a.open(FORUM);
    d.a.write_post(true);
    d.a.typed("Trail");
    d.a.add_file("old.txt".into(), crate::upload::Source::Memory(Arc::new(vec![1])));
    d.a.submit_post();
    assert!(d.a.posting.contains_key(&FORUM));
    d.a.rename_file(d.a.files[0].id, "new.txt".into());
    let post = Channel { id: 501, parent_id: FORUM, guild_id: TEA, kind: 11, ..Default::default() };
    d.a.posted(FORUM, Ok(Box::new(post)));
    assert_eq!(d.a.chan, FORUM);
    assert_eq!(d.a.files[0].name, "new.txt");
    assert!(d.a.d.channels.contains_key(&501));
}

#[test]
fn adjacent_markdown_blocks_leave_space_between_their_borders() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = "> [!WARNING] High water\nStop|Distance\n---|---\nMeadow|3 km\n>>> Stay safe".into();
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    let at = |s| d.a.find_text(s).unwrap();
    let pad = d.a.px(6.0);
    assert!(at("Stop").y - pad > at("High water").bottom());
    assert_eq!(at("Meadow").y - at("Stop").bottom(), 2 * pad - d.a.px(1.0));
    assert!(at("Stay safe").y > at("Meadow").bottom() + pad);
}

#[test]
fn selecting_table_cells_keeps_columns_and_stops_at_the_fold() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = format!("A|B|C\n-|-|-\nx||z\n```\n{}hidden\n```", "visible\n".repeat(12));
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    let passage = |s| {
        let r = d.a.find_text(s).unwrap();
        d.a.passage(r.x, r.y + r.h / 2).unwrap()
    };
    let first = passage("A").0;
    let last = passage("visible").1;
    for range in [(first, last), (last, first)] {
        d.a.sel = Some(range);
        assert_eq!(d.a.selected(), format!("A\tB\tC\nx\t\tz\n{}", "visible\n".repeat(12).trim_end()));
    }
}

#[test]
fn copying_a_selection_respects_the_spoilers_in_each_message() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = "Before ||hidden <@2>|| after".into();
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    let r = d.a.find_text("Before").unwrap();
    d.a.sel = d.a.passage(r.x, r.y + r.h / 2);
    assert_eq!(d.a.selected(), "Before ▒▒▒ after");
    d.a.revealed.insert(1001);
    assert_eq!(d.a.selected(), format!("Before hidden @{} after", d.a.d.user_name(MIRA, TEA)));
}

#[test]
fn timestamps_follow_the_chat_clock_when_it_changes() {
    use crate::view::display::Change;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = "Meet <t:1700000003:t> and <t:1700000003:F>".into();
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    for change in [Change::Twelve(true), Change::Seconds] {
        d.a.chat_change(change);
        d.a.all();
        d.paint();
        let clock = d.a.cfg.display.clock(1700000003);
        assert!(d.a.find_text(&format!("Meet {clock} and")).is_some());
        assert!(d.a.find_text(&format!("{}, {clock}", crate::date(1700000003))).is_some());
    }
}

#[test]
fn show_more_anchors_the_first_line_and_lasts_for_this_visit() {
    for code in [false, true] {
        let mut d = desk();
        d.open(GENERAL, 990..1001);
        let mut m = msg(1001, GENERAL, ME);
        let lines = "one line\n".repeat(34);
        m.content = if code {
            format!("```py\n# start here\n{lines}# last line\n```")
        } else {
            format!("start here {}", "a long wrapped paragraph ".repeat(110))
        };
        d.on(Ev::Create(Box::new(m)));
        d.paint();
        let folded = |d: &Desk| d.a.hits.iter().any(|h| matches!(h.act, Act::ShowMore(1001)));
        assert!(folded(&d));
        if code {
            assert!(d.a.hits.iter().any(|h| matches!(&h.act, Act::CopyCode(s) if s.ends_with("# last line"))));
        }
        let top = d.a.find_phrase("start here").unwrap().y;
        d.a.act(Act::ShowMore(1001));
        d.paint();
        assert_eq!(d.a.find_phrase("start here").unwrap().y, top);
        assert!(!folded(&d));
        d.a.lay.clear();
        d.a.act(Act::Bottom);
        d.paint();
        assert!(!folded(&d));
        if code {
            assert!(d.a.find_phrase("last line").is_some());
        }
        d.open(RANDOM, 990..1001);
        d.a.open(GENERAL);
        d.paint();
        assert!(folded(&d));
    }
}

#[test]
fn stamp_hints_and_only_visible_relative_times_wake() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = format!("Countdown <t:{}:R> and <t:1700000003:T>", crate::now() + 30);
    m.edited_timestamp = Some("2026-01-01T00:00:00Z".into());
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    assert!(d.a.minute.unwrap() <= Instant::now() + Duration::from_secs(1));
    for secs in [1700000003, 1767225600] {
        let (r, _) = d.a.signs.iter().find(|s| matches!(s.1, crate::icons::Caption::Time(t) if t == secs)).unwrap();
        d.a.pointer(r.x + r.w / 2, r.y + r.h / 2);
        assert!(d.a.hint.is_some());
    }
    d.open(RANDOM, 990..1001);
    d.paint();
    assert!(d.a.minute.is_none());
}

#[test]
fn the_end_of_a_group_is_reachable_without_a_server_subscription() {
    let mut d = desk();
    let recipients = (2000..2050).map(|id| User { id, ..Default::default() }).collect();
    let c = Channel { id: 700, kind: 3, recipients, ..Default::default() };
    d.on(Ev::Direct(Box::new(c)));
    d.paint();
    let listed = |a: &App, u| a.hits.iter().any(|h| matches!(h.act, Act::Profile(id) if id == u));
    assert!(listed(&d.a, 2000) && !listed(&d.a, 2049));
    d.a.wheel_at(-4000.0, (1000, 100));
    d.paint();
    assert!(listed(&d.a, 2049) && !listed(&d.a, 2000));
    assert!(d.a.people.is_none());
}

#[test]
fn streamer_shortcut_repaints_and_removes_cached_confirmation_labels() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.paint();
    d.a.run_command(crate::keys::Cmd::Streamer);
    assert_eq!(d.a.dirty, Rect::new(0, 0, 1100, 740));
    d.a.run_command(crate::keys::Cmd::Streamer);
    d.a.act(Act::More(vec![("Remove private account?".into(), Act::Close)]));
    d.paint();
    d.a.run_command(crate::keys::Cmd::Streamer);
    assert!(d.a.popup.is_none());
}

#[test]
fn streamer_mode_keeps_friend_aliases_and_activity_private_across_ready() {
    let mut d = desk();
    d.a.act(Act::Flip(me::Flip::Streamer));
    d.on(Ev::Ready(Box::new(from(ready()))));
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": MIRA, "type": 1, "nickname": "private alias"})))));
    d.a.d.here.insert(MIRA, from(json!({"status":"online", "custom_status":{"text":"reading"}})));
    assert_eq!(d.a.d.user_name(MIRA, 0), "mira");
    assert!(d.a.d.friend_status(MIRA).is_none());
    assert!(!d.a.bond_items(MIRA).iter().any(|(label, _)| label == "Friend nickname"));
    assert!(d.a.d.in_circle(crate::friends::Circle::Friends, "alias").is_empty());
    d.a.act(Act::Flip(me::Flip::Streamer));
    assert_eq!(d.a.d.user_name(MIRA, 0), "private alias");
    assert_eq!(d.a.d.friend_status(MIRA).as_deref(), Some("reading"));
}

#[test]
fn group_search_keeps_the_people_already_chosen() {
    use crate::group::Do;
    let mut d = desk();
    for (id, nickname) in [(MIRA, "Mimi"), (3, "Teddy")] {
        d.on(Ev::Bond(
            id,
            Some(from(json!({"id": id, "type": 1, "nickname": nickname,
            "user": {"id": id, "username": nickname}}))),
        ));
    }
    d.a.act(Act::Group(Do::Pick(0)));
    d.a.act(Act::Group(Do::Toggle(MIRA)));
    d.a.typed("ted");
    d.paint();
    let listed = |u| d.a.hits.iter().any(|h| matches!(h.act, Act::Group(Do::Toggle(id)) if id == u));
    assert!(listed(3) && !listed(MIRA));
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Group(Do::Go))));
}

#[test]
fn leaving_streamer_mode_starts_the_skipped_account_request() {
    for page in [me::Page::Apps, me::Page::Connections] {
        let mut d = desk_at(String::new());
        d.a.act(Act::Flip(me::Flip::Streamer));
        d.a.open_settings(page);
        d.a.run_command(crate::keys::Cmd::Streamer);
        // A marker behind all account requests, even when the fake API can't answer.
        d.a.net.job(|_| Some(Ev::Film));
        loop {
            let e = d.ev.recv_timeout(Duration::from_secs(5)).unwrap();
            if matches!(e, Ev::Film) {
                break;
            }
            d.on(e);
        }
        assert!(d.a.grants.is_some() || d.a.connections.is_some());
    }
}

#[test]
fn subscriptions_come_back_after_a_dead_line() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.open(QUARTZ, 990..1001);
    d.a.follow_people(Some((0, 20)));
    d.subs();
    // The gateway heard none of that. It keeps the session all the same.
    d.on(Ev::Offline(Some("connection lost".into())));
    d.on(Ev::Resumed);
    d.a.follow_people(Some((0, 20)));
    let s = d.subs();
    assert_eq!(s[0]["20"], json!({"active": true, "typing": true}));
    assert_eq!(s[0]["10"]["active"], json!(false));
    assert_eq!(s[1]["20"]["member_list_channels"], json!({"200": [[0, 99]]}));
    // Going back to a server that has threads asks for those too.
    d.a.open(GENERAL);
    d.on(Ev::Resumed);
    assert_eq!(d.subs().last().unwrap()["10"], json!({"active": true, "typing": true, "threads": true}));
}

/// A server that has had enough of reactions, for half a minute.
fn limited() -> (String, Receiver<String>) {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://{}", l.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let tx = tx.clone();
            std::thread::spawn(move || {
                let (mut s, mut b) = (s, [0; 4096]);
                let n = s.read(&mut b).unwrap_or(0);
                let line = String::from_utf8_lossy(&b[..n]).lines().next().unwrap_or_default().to_string();
                let answer = if line.contains("/reactions/") {
                    "429 Too Many Requests\r\nRetry-After: 30\r\nContent-Length: 0"
                } else {
                    "200 OK\r\nContent-Length: 2"
                };
                let _ = write!(s, "HTTP/1.1 {answer}\r\nConnection: close\r\n\r\n[]");
                let _ = tx.send(line);
            });
        }
    });
    (at, rx)
}

#[test]
fn a_limited_reaction_holds_up_nothing_else() {
    let (at, asked) = limited();
    let mut d = desk_at(at);
    d.open(GENERAL, 990..1001);
    let next = || asked.recv_timeout(Duration::from_secs(10)).expect("held up");
    assert!(next().starts_with("GET /v1/channels/100/messages"));
    d.a.act(Act::React(1000, Emoji { name: "👍".into(), ..Default::default() }));
    assert!(next().contains("/reactions/"));
    d.a.post(json!({"content": "hi"}), vec![], "hi".into());
    assert!(next().starts_with("POST /v1/channels/100/messages"));
    d.a.open(RANDOM);
    assert!(next().starts_with("GET /v1/channels/101/messages"));
}

#[test]
fn a_server_chooses_what_notifies() {
    let mut d = desk();
    let level = |d: &Desk, c: Id| d.a.d.level(&d.a.d.channels[&c]);
    assert_eq!(level(&d, GENERAL), 0);
    let flat = |v: Value| Ev::GuildProps { id: TEA, props: from(v) };
    d.on(flat(json!({"name": "Tea", "default_message_notifications": 1})));
    assert_eq!(level(&d, GENERAL), 1);
    d.on(flat(json!({"name": "Tea", "default_message_notifications": 0})));
    assert_eq!(level(&d, GENERAL), 0);
    // The person's own choice counts for more.
    d.on(Ev::GuildSettings(Box::new(from(json!({"guild_id": "10", "message_notifications": 2})))));
    assert_eq!(level(&d, GENERAL), 2);
    // In a large server it is always only mentions.
    let rocks = json!({"id": "20", "properties": {"name": "Rocks"}, "member_count": 251,
        "channels": [{"id": "200", "name": "quartz"}]});
    d.on(Ev::GuildUp(Box::new(from(rocks))));
    assert_eq!(level(&d, QUARTZ), 1);
}

/// Moving the pointer must leave the same picture as drawing everything anew.
#[test]
fn hover_leaves_nothing_behind() {
    let mut d = desk();
    d.open(GENERAL, 960..1001);
    d.a.tip = None;
    d.a.all();
    d.paint();
    d.paint();
    let mut seed = 7u64;
    let mut n = |m: i32| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % m as u64) as i32
    };
    for step in 0..90 {
        // Half of the moves are short, like those of a hand.
        let (x, y) = d.a.mouse;
        let to = if step % 2 == 0 { (n(1100), n(740)) } else { (x + n(60) - 30, y + n(60) - 30) };
        d.a.pointer(to.0, to.1);
        d.paint();
        let moved = d.px.clone();
        d.a.all();
        d.paint();
        let bad = moved.iter().zip(&d.px).position(|(a, b)| a != b);
        assert!(bad.is_none(), "step {step}, pointer at {to:?}: old pixels at {:?}", bad.map(|i| (i % 1100, i / 1100)));
    }
}

#[test]
fn the_picture_stays_on_screen_while_its_large_copy_loads() {
    use crate::images::{Decoded, ImgReq};
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let url = "http://127.0.0.1:1/picture";
    d.a.log().msgs.last_mut().unwrap().attachments.push(from(json!({
        "id":"72", "url":url, "proxy_url":url, "width":840, "height":420,
        "filename":"post.png", "content_type":"image/png"
    })));
    d.paint();
    let (at, open) =
        d.a.hits
            .iter()
            .find_map(|h| match &h.act {
                Act::Zoom(_) => Some((h.r, h.act.clone())),
                _ => None,
            })
            .unwrap();
    let req = ImgReq { url: crate::view::sized(url, 420, false), w: 420, h: 210, animate: false };
    let img = crate::canvas::Img { w: 420, h: 210, px: vec![0xff12_3456; 420 * 210] };
    d.on(Ev::Image(req.key(), Some(Decoded::Still(img))));
    assert_eq!(d.a.dirty, at);
    d.paint();
    let same = d.a.hits.iter().any(|h| matches!(h.act, Act::Zoom(_)) && h.r == at);
    assert!(same, "loading a picture changed its place");
    d.a.act(open);
    d.paint();
    assert_eq!(d.px[370 * 1100 + 550], 0x123456);
}

#[test]
fn repainting_chat_does_not_restart_the_unread_markers() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    d.a.motion.test = true;
    d.a.d.reads.insert(QUARTZ, (990, 1));
    d.paint();
    assert!(d.a.motion.at.is_none());
    d.a.dirty = d.a.area_msgs;
    d.paint();
    assert!(d.a.motion.at.is_none());
}

#[test]
fn scrolling_repaints_only_the_conversation() {
    let mut d = desk();
    d.open(GENERAL, 901..1001);
    d.paint();
    d.a.pointer(500, 300);
    d.paint();
    for dy in [65.0, 450.0, -180.0, -900.0] {
        d.a.wheel(dy);
        assert_eq!(d.a.dirty, d.a.area_msgs);
        d.paint();
        let scrolled = d.px.clone();
        d.a.all();
        d.paint();
        assert!(d.px == scrolled, "after scrolling by {dy}");
    }
}

#[test]
fn returning_to_cached_messages_keeps_the_same_line_in_place() {
    let mut d = desk();
    d.open(GENERAL, 901..1001);
    d.a.log().scroll = 320.0;
    d.paint();
    let (at, id, _) = d.a.texts[d.a.texts.len() / 2];
    let line = format!("words {id}");
    assert_eq!(d.a.find_text(&line), Some(at));

    d.open(RANDOM, 1951..2001);
    d.paint();
    d.said(1001, GENERAL, MIRA);
    d.a.motion.test = true;
    d.a.mouse = (500, 300);
    d.a.notch(240.0);
    d.a.travel(-1);
    assert!(!d.a.log().loading);
    d.paint();
    d.a.motion_step(Instant::now() + Duration::from_millis(32));
    d.paint();
    assert_eq!(d.a.find_text(&line), Some(at));

    // A late preview below us changes a message's height.
    d.on(Ev::Update(Box::new(from(json!({
        "id":"1000", "channel_id":"100", "embeds":[{"type":"link", "title":"New preview"}]
    })))));
    d.paint();
    assert_eq!(d.a.find_text(&line), Some(at));
    d.on(Ev::Delete { channel: GENERAL, ids: vec![1000] });
    d.paint();
    assert_eq!(d.a.find_text(&line), Some(at));
    d.a.open(GENERAL);
    d.paint();
    assert_eq!(d.a.log().scroll, 0.0);
}

#[test]
fn tab_close_marks_match_and_the_row_ends_without_a_rule() {
    use crate::tabs::Action;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Tab(Action::Add(RANDOM)));
    let colors = &mut std::rc::Rc::make_mut(&mut d.a.theme).colors;
    colors.selected = colors.raised;
    colors.selected_text = colors.muted;
    for icons in [true, false] {
        d.a.cfg.icons = icons;
        d.a.all();
        d.paint();
        let buttons: Vec<_> = d.a.hits.iter().filter(|h| matches!(h.act, Act::Tab(Action::Close(_)))).collect();
        assert_eq!(buttons.len(), 2);
        let row = |x: i32, y: i32, w: i32| {
            let at = (y * d.a.size.0 + x) as usize;
            &d.px[at..at + w as usize]
        };
        let (a, b) = (buttons[0].r, buttons[1].r);
        for y in a.y..a.bottom() {
            assert_eq!(row(a.x, y, a.w), row(b.x, y, b.w));
        }
        let r = d.a.area_msgs;
        for y in r.y - 2..=r.y {
            assert!(row(a.x, y, a.w).iter().all(|p| p & 0xffffff == d.a.theme.colors.bg & 0xffffff));
        }
    }
}

#[test]
fn tabs_open_by_modifier_and_use_one_navigation_history() {
    use crate::tabs::Action;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.paint();
    let r = d.a.hits.iter().find(|h| matches!(h.act, Act::Open(RANDOM))).unwrap().r;
    d.a.pointer(r.x + 8, r.y + r.h / 2);
    assert!(d.a.tab_mouse(false));
    assert_eq!(d.a.chan, RANDOM);
    assert!(d.a.cfg.tabs.is_some());
    d.a.travel(-1);
    assert_eq!(d.a.chan, GENERAL);
    d.a.travel(1);
    assert_eq!(d.a.chan, RANDOM);
    d.a.act(Act::Tab(Action::Select(GENERAL)));
    d.a.act(Act::Tab(Action::Close(RANDOM)));
    assert!(d.a.cfg.tabs.is_none());
    assert_eq!(d.a.chan, GENERAL);
    d.a.act(Act::Tab(Action::Add(RANDOM)));
    d.a.d.me.id = MIRA;
    d.a.check_tabs();
    assert!(d.a.cfg.tabs.is_none());
    assert_eq!(d.a.cfg.last, 0);
}

#[test]
fn server_navigation_and_recents_skip_hidden_channels_but_explicit_search_finds_them() {
    use crate::switcher::Choice;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.open(QUARTZ, 990..1001);
    d.on(Ev::GuildSettings(Box::new(from(json!({
        "guild_id": "10", "hide_muted_channels": true, "channel_overrides": {"100": {"muted": true}}
    })))));
    assert_eq!(d.a.first_channel(TEA), Some(RANDOM));
    assert!(!d.a.switch_items("").contains(&Choice::Channel(GENERAL)));
    assert_eq!(d.a.switch_items("#general"), [Choice::Channel(GENERAL)]);
    d.a.act(Act::View(Place::Guild(TEA)));
    assert_eq!(d.a.chan, RANDOM);
    d.a.d.reads.insert(GENERAL, (999, 1));
    assert_eq!(d.a.first_channel(TEA), Some(GENERAL));
}

#[test]
fn cancelling_a_gate_keeps_the_current_history_position() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.open(RANDOM, 990..1001);
    d.a.d.channels.get_mut(&GENERAL).unwrap().nsfw_override = Some(true);
    d.a.travel(-1);
    assert!(matches!(d.a.popup, Some(Popup::Gate(GENERAL, ..))));
    d.a.act(Act::Close);
    assert_eq!(d.a.trail[d.a.at].chan, RANDOM);
    d.a.d.channels.get_mut(&GENERAL).unwrap().nsfw_override = None;
    d.a.travel(-1);
    assert_eq!(d.a.chan, GENERAL);
    d.a.travel(1);
    assert_eq!(d.a.chan, RANDOM);
}

#[test]
fn travel_restores_the_message_and_offset_after_new_posts_and_eviction() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    d.a.log().scroll = 353.0;
    d.paint();
    let top = d.a.trail[d.a.at].reading.unwrap();
    d.open(RANDOM, 951..1001);
    d.said(1001, GENERAL, MIRA);
    d.a.travel(-1);
    d.paint();
    assert_eq!(d.a.trail[d.a.at].reading, Some(top));
    assert!(d.a.log().scroll > 353.0);
    d.open(QUARTZ, 951..1001);
    assert!(!d.a.logs.contains_key(&GENERAL));
    d.a.travel(-1);
    assert_eq!(d.a.chan, GENERAL);
    d.page(At::Return(top.0, top.1), 951..1002);
    d.paint();
    assert_eq!(d.a.trail[d.a.at].reading, Some(top));
    d.a.travel(1);
    assert_eq!(d.a.chan, QUARTZ);
    assert_eq!(d.a.log().scroll, 0.0);
}

#[test]
fn someone_reading_further_up_stays_there() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    d.a.log().scroll = 300.0;
    d.a.all();
    d.paint();
    d.said(1001, GENERAL, MIRA);
    d.paint();
    // The middle, without what is said above and below about new messages.
    let seen = |d: &Desk| {
        let r = d.a.area_msgs;
        let rows = r.y + 60..r.bottom() - 60;
        rows.flat_map(|y| d.px[(y * 1100 + r.x) as usize..(y * 1100 + r.right()) as usize].to_vec()).collect::<Vec<_>>()
    };
    let before = seen(&d);
    for i in 1002..3000 {
        d.said(i, GENERAL, MIRA);
        if i % 400 == 0 {
            d.paint();
        }
    }
    d.paint();
    assert!(seen(&d) == before, "the place was lost");
    let ids = d.ids();
    assert!(ids[0] == 951 && ids.len() == MOST && ids.windows(2).all(|w| w[1] == w[0] + 1));
    assert!(d.a.log().newer);
    // What arrives in a channel left scrolled up doesn't pile up either.
    d.open(RANDOM, 951..1001);
    d.a.log().scroll = 300.0;
    d.open(GENERAL, 2950..3000);
    assert!(!d.a.log().newer && *d.ids().last().unwrap() == 2999);
    (1001..1700).for_each(|i| d.said(i, RANDOM, MIRA));
    assert!(d.a.logs[&RANDOM].msgs.len() <= 151);
}

#[test]
fn no_message_is_lost_on_the_way_down() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    d.a.load(At::Around(500));
    d.page(At::Around(500), 475..525);
    d.a.load(At::After(524));
    d.said(1001, GENERAL, MIRA);
    d.page(At::After(524), 990..1001);
    assert!(d.a.log().newer, "the message that just came is missing");
    d.a.load(At::After(1000));
    d.page(At::After(1000), 1001..1002);
    assert!(!d.a.log().newer);
    assert_eq!(d.ids().last(), Some(&1001));
}

#[test]
fn a_deleted_newest_message_is_looked_for_once() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    d.a.load(At::Around(500));
    d.page(At::Around(500), 475..525);
    d.said(1001, GENERAL, MIRA);
    d.a.load(At::After(524));
    d.page(At::After(524), 990..1001);
    d.a.load(At::After(1000));
    d.page(At::After(1000), 0..0);
    assert!(!d.a.log().newer);
}

#[test]
fn message_actions_follow_type_and_deleted_announcement_flags() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.kind = 3;
    assert!(!d.a.may_delete(&m));
    m.kind = 21;
    assert!(!d.a.may_react(&m));
    m.kind = 0;
    assert!(d.a.may_delete(&m) && m.editable());
    m.message_snapshots.push(Snapshot::default());
    assert!(!m.editable());
    m.message_snapshots.clear();
    m.flags = 8;
    assert_eq!(m.displayed(), "words 1001");
    m.flags = 10;
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    assert!(d.a.find_text("Original message deleted").is_some());
    assert!(d.a.find_text("words 1001").is_none());
    d.a.act(Act::MsgMenu(1001));
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!() };
    assert!(!items.iter().any(|(_, act)| matches!(act, Act::Forward(_))));
    assert!(items.iter().any(|(_, act)| matches!(act, Act::CopyText(t) if t == "[Original message deleted]")));
}

#[test]
fn jump_to_date_keeps_the_old_page_if_the_day_was_empty() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Ask::jump_to_date().1);
    let Some(Popup::Ask(a)) = &mut d.a.popup else { panic!() };
    a.q = "2026-02-31".into();
    d.a.answer();
    assert!(d.a.toast.is_some());
    let Some(Popup::Ask(a)) = &mut d.a.popup else { panic!() };
    a.q = "today".into();
    d.a.answer();
    assert!(d.a.toast.is_none() && d.a.popup.is_none());
    let at = At::Day(300, 400);
    d.a.load(at);
    d.page(at, 400..425);
    assert_eq!(d.ids(), (990..1001).collect::<Vec<_>>());
    d.a.load(at);
    d.page(at, 315..365);
    assert_eq!(d.a.lay.jump, Some((315, None)));
    assert!(d.a.log().newer && d.a.log().more);
    assert_eq!(d.ids(), (315..365).collect::<Vec<_>>());
}

#[test]
fn history_has_no_hole() {
    let mut d = desk();
    d.open(GENERAL, 851..1001);
    d.a.load(At::Before(851));
    d.said(1001, GENERAL, MIRA);
    d.said(1002, GENERAL, MIRA);
    d.page(At::Before(851), 801..851);
    assert_eq!(d.ids(), (801..1003).collect::<Vec<_>>());
    d.said(1003, GENERAL, MIRA);
    assert_eq!(d.ids(), (923..1004).collect::<Vec<_>>());
}

#[test]
fn history_that_failed_is_asked_for_again() {
    let mut d = desk();
    let fail = |request| Ev::Messages { request, channel: GENERAL, at: At::Newest, res: Err("connection lost".into()) };
    d.a.open(GENERAL);
    let request = d.a.log().want.unwrap();
    d.on(fail(request));
    assert!(!d.a.log().loading);
    d.on(Ev::Resumed);
    assert!(d.a.log().loading && d.a.log().error.is_none());
    let request = d.a.log().want.unwrap();
    d.on(fail(request));
    d.a.act(Act::Open(GENERAL));
    assert!(d.a.log().loading && d.a.log().error.is_none());
}

#[test]
fn a_server_that_comes_late_finds_its_place() {
    let mut d = desk();
    let whole = ready();
    let mut late = whole.clone();
    late["guilds"][0] = json!({"id": "10", "unavailable": true});
    d.a.cfg.last = GENERAL;
    d.on(Ev::Ready(Box::new(from(late))));
    assert_eq!((d.a.chan, d.a.d.guilds.len()), (0, 1));
    d.on(Ev::GuildUp(Box::new(from(whole["guilds"][0].clone()))));
    assert_eq!(d.a.d.guilds.iter().map(|g| g.id).collect::<Vec<_>>(), [TEA, ROCKS]);
    assert_eq!(d.a.chan, GENERAL);
}

#[test]
fn a_new_session_asks_for_old_posts_again() {
    let (at, asked) = limited();
    let mut d = desk_at(at);
    d.a.open(FORUM);
    let old = |d: &mut Desk| {
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end {
            d.a.all();
            d.paint();
            if asked.recv_timeout(Duration::from_millis(20)).is_ok_and(|s| s.contains("/102/threads/archived/")) {
                return true;
            }
        }
        false
    };
    assert!(old(&mut d));
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert_eq!(d.a.chan, FORUM);
    assert!(old(&mut d));
}

#[test]
fn blocked_people_make_nothing_unread() {
    let mut d = desk();
    let rude = 9;
    d.on(Ev::Bond(rude, Some(from(json!({"id": "9", "type": 2})))));
    d.open(RANDOM, 990..1001);
    let mut m = msg(1001, GENERAL, rude);
    m.mentions.push(User { id: ME, ..Default::default() });
    d.on(Ev::Create(Box::new(m)));
    assert!(!d.a.d.unread(GENERAL) && d.a.d.mentions(GENERAL) == 0);
    d.said(1002, GENERAL, MIRA);
    d.said(1003, GENERAL, rude);
    assert!(d.a.d.unread(GENERAL), "what someone else wrote was marked as read");
}

#[test]
fn a_refused_reaction_goes_away() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let heart = Emoji { name: "♥".into(), ..Default::default() };
    d.a.act(Act::React(1000, heart));
    assert_eq!(d.a.log().msgs.last().unwrap().reactions.len(), 1);
    while let Ok(e) = d.ev.recv_timeout(Duration::from_secs(10)) {
        let end = matches!(e, Ev::NotReacted { .. });
        d.on(e);
        if end {
            break;
        }
    }
    assert!(d.a.log().msgs.last().unwrap().reactions.is_empty());
    assert!(d.a.toast.is_some());
}

#[test]
fn pins_leave_with_their_channel() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Pins);
    d.on(Ev::Ready(Box::new(from(ready()))));
    let there = |d: &Desk| matches!(d.a.popup, Some(Popup::Pins(_)));
    assert!(there(&d), "a new session closed them");
    d.a.open(RANDOM);
    assert!(!there(&d));
    d.a.search = Some(Search::default());
    d.a.open(GENERAL);
    assert!(d.a.search.is_some(), "what was searched for went away");
}

#[test]
fn disabled_dms_offer_neither_new_chats_nor_replies_to_existing_ones() {
    let mut d = desk();
    d.a.d.dms_disabled = true;
    d.a.d.channels.insert(30, from(json!({"id":"30","type":1,"recipients":[{"id":"2"}]})));
    d.a.d.channels.insert(31, from(json!({"id":"31","type":3})));
    for chan in [30, 31] {
        assert!(!d.a.can_reply_from_notice(chan));
    }
    assert!(!d.a.can_write_card(MIRA));
    assert!(!d.a.person_items(MIRA).iter().any(|(_, a)| matches!(a, Act::Message(_))));
    d.a.act(Act::Group(crate::group::Do::Pick(0)));
    assert!(d.a.popup.is_none());
    assert!(d.a.can_reply_from_notice(GENERAL));
}

#[test]
fn forwarding_rechecks_a_destination_when_its_age_gate_changes() {
    use crate::forward::Dest;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Forward(1000));
    d.a.act(Act::ForwardPick(Dest::Channel(RANDOM)));
    d.a.d.channels.get_mut(&RANDOM).unwrap().nsfw_override = Some(true);
    let nonce = d.a.nonce;
    d.a.act(Act::ForwardSend);
    assert_eq!(d.a.nonce, nonce);
    assert!(matches!(d.a.popup, Some(Popup::Forward(_))));
    d.a.act(Act::ForwardPick(Dest::Channel(RANDOM)));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::ForwardPick(Dest::Channel(RANDOM)))));
}

#[test]
fn profile_messages_are_private_and_stop_when_blocked() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.set_editor("in the channel");
    d.a.act(Act::Profile(MIRA));
    d.paint();
    d.a.typed("in private");
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::CardSend)));
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": MIRA, "type": 2})))));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::CardField | Act::CardSend)));
    let before = d.a.nonce;
    d.a.card_send();
    assert_eq!(d.a.nonce, before);
    d.a.act(Act::Close);
    assert_eq!(d.a.chan, GENERAL);
    assert_eq!(d.a.ed_string(), "in the channel");
    assert!(!d.a.can_write_card(ME));
}

#[test]
fn streamer_mode_hides_and_pauses_a_profile_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Profile(MIRA));
    d.paint();
    d.a.typed("private draft");
    d.paint();
    let before = d.px.clone();
    let nonce = d.a.nonce;
    d.a.act(Act::Flip(me::Flip::Streamer));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::CardField | Act::CardSend)));
    d.a.typed("invisible");
    d.a.pasted("paste");
    d.press_key(K::Enter, false);
    assert_eq!(d.a.nonce, nonce);
    d.a.act(Act::Flip(me::Flip::Streamer));
    d.paint();
    assert!(d.px == before);
}

#[test]
fn streamer_mode_still_offers_to_open_a_chat() {
    let mut d = desk();
    d.a.cfg.streamer = true;
    assert!(d.a.person_items(MIRA).iter().any(|(_, a)| matches!(a, Act::Message(_))));
    d.a.act(Act::Profile(MIRA));
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Message(MIRA))));
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::CardField)));
}

#[test]
fn streamer_shortcut_hides_open_notes_and_nicknames_without_losing_edits() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": MIRA, "type": 1, "nickname": "alias"})))));
    let nickname = d.a.bond_items(MIRA).into_iter().find(|(s, _)| s == "Friend nickname").unwrap().1;
    for action in [Act::EditNote(MIRA), nickname] {
        d.a.act(action);
        d.a.typed("private");
        d.paint();
        let before = d.px.clone();
        d.a.run_command(crate::keys::Cmd::Streamer);
        d.paint();
        assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::SaveNote | Act::Answer)));
        d.a.typed("ignored");
        d.a.pasted("ignored");
        d.press_key(K::Enter, false);
        d.a.run_command(crate::keys::Cmd::Streamer);
        d.paint();
        assert!(d.px == before);
        d.a.act(Act::Close);
    }
}

#[test]
fn the_clock_of_a_profile_goes_on() {
    let mut d = desk();
    d.a.act(Act::FullProfile(MIRA));
    let profile = json!({"user": {"id": "2", "username": "mira"}, "timezone_offset": 60});
    d.on(Ev::Profile { user: MIRA, guild: TEA, res: Ok(Box::new(from(profile))) });
    d.paint();
    assert!(d.a.minute.unwrap() <= Instant::now() + Duration::from_secs(60));
    d.a.chat_change(crate::view::display::Change::Seconds);
    d.a.all();
    d.paint();
    assert!(d.a.minute.unwrap() <= Instant::now() + Duration::from_secs(1));
    d.a.minute = Some(Instant::now());
    d.a.dirty = Rect::default();
    d.a.tick();
    assert!(!d.a.dirty.empty());
    d.a.act(Act::Close);
    d.paint();
    assert!(d.a.minute.is_none(), "nobody sees it");
}

#[test]
fn a_new_day_lays_messages_out_again() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.all();
    d.paint();
    // Wakes for it, even if nothing else happens.
    let wake = d.a.midnight.unwrap();
    assert!(wake <= Instant::now() + Duration::from_secs(86400));
    d.a.dirty = Rect::new(0, 0, 10, 10);
    d.paint();
    assert!(d.a.dirty.empty());
    d.a.lay.turn(1);
    d.a.dirty = Rect::new(0, 0, 10, 10);
    // Asleep over midnight, the computer would wake too late for the next one.
    d.a.midnight = Some(wake + Duration::from_secs(90_000));
    d.paint();
    assert_eq!(d.a.dirty, Rect::new(0, 0, 1100, 740));
    assert!(d.a.midnight.unwrap() <= Instant::now() + Duration::from_secs(86400));
    d.a.midnight = Some(Instant::now());
    d.a.dirty = Rect::default();
    d.a.tick();
    assert!(!d.a.dirty.empty());
}

#[test]
fn someone_known_changes_nothing() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let who = |nick: &str| Ev::Members {
        guild: TEA,
        members: vec![from(json!({"user": {"id": "2", "username": "mira"}, "nick": nick}))],
        nonce: 0,
    };
    d.on(who("Mira"));
    d.a.dirty = Rect::default();
    d.on(who("Mira"));
    assert!(d.a.dirty.empty());
    d.on(who("Mirabel"));
    assert!(!d.a.dirty.empty());
}

#[test]
fn unread_direct_chat_counts_match_the_rail_and_desktop_even_without_a_read_state() {
    let mut d = desk();
    let dm = from(json!({"id": "30", "type": 1, "last_message_id": "80", "recipients": [{"id":"2"}]}));
    d.a.d.channels.insert(30, dm);
    for (count, muted, badges, expected) in [(0, false, 0, 1), (3, false, 0, 3), (3, true, 0, 0), (3, false, 2, 0)] {
        if count > 0 {
            d.a.d.reads.insert(30, (70, count));
        }
        d.a.d.gset.insert(0, from(json!({"channel_overrides": {"30": {"muted": muted, "unread_badges": badges}}})));
        assert_eq!(d.a.d.attention(&d.a.d.channels[&30]), expected);
        assert_eq!(d.a.title().1, expected);
        d.a.all();
        d.paint();
        assert_eq!(
            d.a.hits.iter().any(|h| matches!(h.act, Act::Open(30)) && d.a.area_rail.contains(h.r.x, h.r.y)),
            expected > 0
        );
    }
}

#[test]
fn the_title_counts_what_can_be_seen() {
    let mut d = desk();
    let me = |id, chan| {
        let mut m = msg(id, chan, MIRA);
        m.mentions.push(User { id: ME, ..Default::default() });
        Ev::Create(Box::new(m))
    };
    d.on(me(1001, GENERAL));
    d.on(me(1001, QUARTZ));
    assert_eq!(d.a.title(), ("(2) nyxr".into(), 2));
    d.a.flip(crate::me::Flip::AppBadge);
    assert_eq!(d.a.title(), ("(2) nyxr".into(), 0));
    d.a.flip(crate::me::Flip::AppBadge);
    d.on(Ev::GuildSettings(Box::new(from(json!({"guild_id": "20", "muted": true})))));
    assert_eq!(d.a.title(), ("(1) nyxr".into(), 1));
    d.a.cfg.streamer = true;
    assert_eq!(d.a.title(), ("nyxr".into(), 0));
    d.a.cfg.streamer = false;
    d.on(Ev::ChannelDel(GENERAL));
    assert_eq!(d.a.title(), ("nyxr".into(), 0));
}

#[test]
fn a_large_server_is_caught_up_with_when_it_wakes() {
    let mut d = desk();
    d.open(QUARTZ, 951..1001);
    let awake = |last: Id| {
        let mut g = ready()["guilds"][1].clone();
        g["channels"][0]["last_message_id"] = json!(last.to_string());
        Ev::GuildUp(Box::new(from(g)))
    };
    // 1001 came before the server began to speak, 1002 after that.
    d.on(awake(1001));
    d.said(1002, QUARTZ, MIRA);
    d.page(At::After(1000), 1001..1002);
    assert_eq!(d.ids(), (951..1003).collect::<Vec<_>>());
    assert!(d.a.log().scroll == 0.0 && d.a.log().grew.is_empty() && !d.a.log().newer);
    // The same while the history is still on its way.
    d.a.open(GENERAL);
    d.a.open(QUARTZ);
    d.on(awake(1003));
    d.page(At::Newest, 951..1003);
    d.page(At::After(1002), 1003..1004);
    assert_eq!(d.ids().last(), Some(&1003));
    // One that was deleted is asked for once.
    d.on(awake(1010));
    d.page(At::After(1003), 0..0);
    assert!(!d.a.log().loading && !d.a.log().newer);
}

#[test]
fn a_thread_that_comes_late_pulls_nobody_back() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let thread = || Box::new(from::<Channel>(json!({"id": "150", "type": 11, "guild_id": "10", "parent_id": "100"})));
    d.a.fetch_thread(150, 0, false);
    d.a.open(RANDOM);
    d.on(Ev::Fetched(thread(), 0, GENERAL));
    assert_eq!(d.a.chan, RANDOM);
    d.on(Ev::Fetched(thread(), 0, RANDOM));
    assert_eq!(d.a.chan, 150);
}

#[test]
fn people_go_only_to_other_voice_channels() {
    let mut d = desk();
    let chan = |id: Id, kind| Channel { id, guild_id: TEA, kind, ..Default::default() };
    for (id, kind) in [(301, 2), (302, 2), (303, 13)] {
        d.a.d.channels.insert(id, chan(id, kind));
    }
    d.a.d.channels.insert(304, Channel { guild_id: TEA + 1, ..chan(304, 2) });
    let to = |d: &Desk| [301, 302, 303, 304, GENERAL].map(|c| d.a.may_carry(d.a.d.me.id, 301, c));
    assert_eq!(to(&d), [false, true, true, false, false]);
}

#[test]
fn found_messages_follow_edits_and_deletions() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let show = |d: &mut Desk, pins| {
        let hits = vec![msg(990, GENERAL, MIRA), msg(991, GENERAL, MIRA)];
        let s = Search { hits, total: 2, done: Some(format!("pins {GENERAL}")), ..Default::default() };
        (d.a.search, d.a.popup) = if pins { (None, Some(Popup::Pins(s))) } else { (Some(s), None) };
    };
    show(&mut d, false);
    let edit = |v: Value| Ev::Update(Box::new(from(v)));
    d.on(edit(json!({"id": "990", "channel_id": "100", "content": "new words", "pinned": false})));
    assert_eq!(d.a.search.as_ref().unwrap().hits[0].content, "new words");
    d.on(Ev::Delete { channel: GENERAL, ids: vec![990] });
    let s = d.a.search.as_ref().unwrap();
    assert!(s.hits.len() == 1 && s.total == 1);
    show(&mut d, true);
    d.on(edit(json!({"id": "990", "channel_id": "100", "pinned": false})));
    assert!(matches!(&d.a.popup, Some(Popup::Pins(s)) if s.hits.len() == 1));
}

#[test]
fn an_edit_brings_along_who_it_names() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let ines = json!({"id": "7", "username": "ines"});
    let v = json!({"id": "1000", "channel_id": "100", "content": "<@7>", "mentions": [ines]});
    d.on(Ev::Update(Box::new(from(v))));
    assert_eq!(d.a.d.user_name(7, TEA), "ines");
}

#[test]
fn an_answer_to_a_deleted_message_becomes_a_message() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Reply(1000));
    d.a.insert("yes");
    d.on(Ev::Delete { channel: GENERAL, ids: vec![999] });
    assert!(d.a.reply.is_some());
    d.on(Ev::Delete { channel: GENERAL, ids: vec![1000] });
    assert!(d.a.reply.is_none() && d.a.ed_string() == "yes" && d.a.toast.is_some());
}

#[test]
fn deleting_the_message_being_edited_restores_the_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1000);
    d.said(1000, GENERAL, ME);
    d.a.set_editor("unsent draft");
    d.a.begin_edit(1000, "old words", vec![]);
    assert_eq!(d.a.editing, Some(1000));
    d.on(Ev::Delete { channel: GENERAL, ids: vec![1000] });
    assert!(d.a.editing.is_none());
    assert_eq!(d.a.ed_string(), "unsent draft");
    assert!(d.a.toast.is_some());
}

#[test]
fn an_old_read_mark_changes_nothing() {
    let mut d = desk();
    let mut m = msg(1001, GENERAL, MIRA);
    m.mentions.push(User { id: ME, ..Default::default() });
    d.on(Ev::Create(Box::new(m)));
    let ack = |id: Id, manual: bool| {
        Ev::Ack(from(json!({"channel_id": "100", "message_id": id.to_string(), "mention_count": 0, "manual": manual})))
    };
    d.on(ack(995, false));
    assert_eq!(d.a.d.mentions(GENERAL), 1);
    d.on(ack(1001, false));
    assert!(!d.a.d.unread(GENERAL));
    // Someone may choose to go back.
    d.on(ack(995, true));
    assert!(d.a.d.unread(GENERAL));
}

#[test]
fn a_new_name_shows_on_older_messages() {
    let mut d = desk();
    d.on(Ev::ChannelUp(Box::new(from(json!({"id": "300", "type": 1, "recipients": [{"id": "2", "username": "u2"}]})))));
    d.open(300, 990..1001);
    d.a.all();
    d.paint();
    let mut m = msg(1001, 300, MIRA);
    (m.guild_id, m.author.global_name) = (0, "Another name".into());
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    let part = d.px.clone();
    d.a.lay.clear();
    d.a.all();
    d.paint();
    assert!(part == d.px, "an old name is still there");
}

#[test]
fn volume_label_clears_the_track_in_a_short_menu() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    let mut items = vec![("Volume".into(), Act::Volume(MIRA))];
    items.extend((0..14).map(|i| (format!("Item {i}"), Act::Reply(i))));
    d.a.popup = Some(Popup::Menu { x: 10, y: 10, items });
    d.paint();
    let row = d.a.hits.iter().find(|h| matches!(h.act, Act::Volume(_))).unwrap().r;
    assert!(d.a.track(&row).y >= row.y + d.a.px(30.0));
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Reply(13))));
}

#[test]
fn profile_tabs_fit_above_the_buttons_at_high_scale() {
    let mut d = desk();
    d.a.resize(800, 600, 1.5);
    let profile = from(json!({"mutual_guilds": [{"id": TEA}], "mutual_friends": [{"id": ME}]}));
    d.a.popup = Some(Popup::Profile(Sheet {
        user: MIRA,
        at: (0, 0),
        full: true,
        tab: 0,
        scroll: 0.0,
        data: Some(Ok(Box::new(profile))),
        quick: None,
    }));
    d.paint();
    for tab in [1, 2] {
        let hit = d.a.hits.iter().find(|h| matches!(h.act, Act::ProfileTab(n) if n == tab)).unwrap();
        assert_eq!(hit.r.h, d.a.px(30.0));
    }
}

#[test]
fn settings_actions_match_the_top_buttons() {
    let mut d = desk();
    for scale in [1.0, 1.5] {
        d.a.resize(800, 600, scale);
        d.a.act(Act::Settings(me::Page::Keys));
        d.paint();
        let change = d.a.hits.iter().find(|h| matches!(h.act, Act::Rebind(_))).unwrap();
        assert_eq!(change.r.h, d.a.px(30.0));
    }
}

#[test]
fn menu_keeps_deletion_below_copy_and_report() {
    let mut d = desk();
    let items = vec![
        crate::admin::gap(),
        ("Reply".into(), Act::Reply(1)),
        crate::admin::gap(),
        ("Delete".into(), Act::AskDelete(1)),
        crate::admin::gap(),
        ("Copy".into(), Act::CopyText("1".into())),
        crate::report::Target::User(MIRA, TEA).item(),
        crate::admin::gap(),
    ];
    d.a.popup = Some(Popup::Menu { x: 10, y: 10, items });
    d.a.all();
    d.paint();
    let actions: Vec<_> = d.a.hits.iter().map(|h| &h.act).collect();
    assert!(matches!(
        actions.as_slice(),
        [.., Act::Reply(_), Act::Block, Act::CopyText(_), Act::Block, Act::Report(_), Act::AskDelete(_)]
    ));
}

#[test]
fn a_long_menu_fits_a_small_window() {
    let mut d = desk();
    d.a.resize(380, 300, 1.0);
    let items = (0..16).map(|i| (format!("Item {i}"), Act::Reply(i))).collect();
    d.a.popup = Some(Popup::Menu { x: 10, y: 200, items });
    d.a.all();
    d.paint();
    let rows: Vec<Rect> = d.a.hits.iter().filter(|h| matches!(h.act, Act::Reply(_))).map(|h| h.r).collect();
    assert_eq!(rows.len(), 16);
    assert!(rows.iter().all(|r| r.y >= 0 && r.bottom() <= 300), "{rows:?}");
}

#[test]
fn posts_that_failed_to_load_are_asked_for_again() {
    let (at, asked) = limited();
    let mut d = desk_at(at);
    let post = json!({"id": "160", "type": 11, "guild_id": "10", "parent_id": "102", "name": "a post", "member": {}});
    d.on(Ev::ChannelUp(Box::new(from(post))));
    d.a.open(FORUM);
    let asks = |d: &mut Desk| {
        let mut n = 0;
        for _ in 0..25 {
            d.a.all();
            d.paint();
            while let Ok(e) = d.ev.recv_timeout(Duration::from_millis(20)) {
                d.on(e);
            }
            n += asked.try_iter().filter(|s| s.contains("/post-data")).count();
        }
        n
    };
    assert_eq!(asks(&mut d), 1, "once is enough while nothing changes");
    d.on(Ev::Resumed);
    assert_eq!(asks(&mut d), 1);
}

/// Leaving a server forgets its messages, so on the way back they are fetched.
#[test]
fn fetched_messages_fade_in_like_kept_ones() {
    let mut d = desk();
    (d.a.motion.test, d.a.focused) = (true, true);
    d.open(GENERAL, 990..1001);
    d.open(QUARTZ, 990..1001);
    d.a.open(GENERAL);
    d.a.all();
    d.paint();
    // The fade of the empty page is long over when they come.
    std::thread::sleep(Duration::from_millis(250));
    d.a.motion_step(Instant::now());
    d.a.motion_step(Instant::now());
    assert!(d.a.motion.at.is_none());
    d.page(At::Newest, 990..1001);
    d.a.all();
    d.paint();
    assert!(d.a.motion.at.is_some());
}

#[test]
fn direct_messages_open_the_last_one() {
    let mut d = desk();
    for (id, last) in [("300", "5"), ("301", "9")] {
        let c: Channel = from(json!({"id": id, "type": 1, "last_message_id": last, "recipient_ids": ["2"]}));
        d.a.d.channels.insert(c.id, c);
    }
    d.a.cfg.been.clear();
    d.a.open(GENERAL);
    d.a.act(Act::View(Place::Dms));
    assert_eq!(d.a.chan, 301);
    d.a.open(300);
    d.a.act(Act::View(Place::Guild(TEA)));
    assert_eq!(d.a.chan, GENERAL);
    d.a.act(Act::View(Place::Dms));
    assert_eq!((d.a.chan, d.a.place), (300, Place::Dms));
}

/// Messages of the history don't say which server they are from.
#[test]
fn a_role_of_mine_calls_me() {
    let mut d = desk();
    let g = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    g.members.insert(ME, Mem { roles: vec![7], ..Default::default() });
    let mut m = msg(990, GENERAL, MIRA);
    m.guild_id = 0;
    assert!(!d.a.d.calls_me(&m));
    m.mention_roles = vec![8];
    assert!(!d.a.d.calls_me(&m));
    m.mention_roles = vec![8, 7];
    assert!(d.a.d.calls_me(&m));
}

#[test]
fn typing_in_a_tall_draft_repaints_the_visible_lines_and_count() {
    let mut d = desk();
    d.open(GENERAL, 970..1001);
    d.a.d.max_message = 50;
    d.a.set_editor(&"abc\n".repeat(9));
    d.paint();
    for input in ["line", " more", " than fifty characters", "\nmore lines\nhere"] {
        d.a.typed(input);
        assert!(d.a.dirty.y >= d.a.area_msgs.bottom());
        d.paint();
        let partial = d.px.clone();
        d.a.all();
        d.paint();
        assert!(partial == d.px, "after typing {input:?}");
    }
    assert!(d.a.ed_count.is_some_and(|n| n > 50));
}

#[test]
fn typing_repaints_just_the_editor_until_the_text_wraps() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.paint();
    // The first letter takes the place of the microphone button.
    d.a.typed("o");
    assert_eq!(d.a.dirty, Rect::new(0, 0, 1100, 740));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Record(_))));
    let editor = d.a.area_ed;
    assert!(!editor.empty());
    d.a.typed("hello");
    assert_eq!(d.a.dirty, editor);
    d.paint();
    let partial = d.px.clone();
    d.a.all();
    d.paint();
    assert!(partial == d.px);

    d.a.typed(&" more".repeat(100));
    assert_eq!(d.a.dirty, Rect::new(0, 0, 1100, 740));
    d.paint();
    assert!(d.a.area_ed.h > editor.h);
    d.a.typed(" :smil");
    assert!(d.a.comp.is_some());
    assert_eq!(d.a.dirty, Rect::new(0, 0, 1100, 740));
    d.paint();
    d.a.key(KeyIn { k: K::Tab, text: String::new(), ctrl: false, shift: false, alt: false });
    assert!(d.a.comp.is_none());
    assert_eq!(d.a.dirty, Rect::new(0, 0, 1100, 740));
}

impl Desk {
    fn press_key(&mut self, k: K, shift: bool) {
        self.a.key(KeyIn { k, shift, ctrl: false, alt: false, text: String::new() });
        self.paint();
    }
}

#[test]
fn keyboard_marks_and_returns_to_the_first_unread_message() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.paint();
    d.press_key(K::Tab, true);
    d.press_key(K::Up, false);
    d.a.key(KeyIn { k: K::Enter, shift: false, ctrl: false, alt: true, text: String::new() });
    assert_eq!(d.a.d.read_to(GENERAL), 998);
    d.press_key(K::PgUp, true);
    assert_eq!(d.a.flash.unwrap().0, 999);

    // The boundary itself can be off the loaded page, or deleted.
    for start in [970, 971] {
        d.a.log().mark = 970;
        d.a.log().more = true;
        d.press_key(K::PgUp, true);
        assert!(d.a.log().loading);
        d.page(At::Unread(970), start..1001);
        assert_eq!(d.a.lay.jump, Some((971, None)));
        assert_eq!(d.a.flash.unwrap().0, 971);
        d.a.log().msgs.retain(|m| m.id >= 990);
    }
}

#[test]
fn keyboard_follows_a_message_and_returns_from_its_menu() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.paint();
    d.press_key(K::Tab, true);
    d.press_key(K::Up, false);
    let at = |d: &Desk| {
        d.a.keyboard_hit().and_then(|h| match h.alt {
            Some(Act::MsgMenu(id)) => Some(id),
            _ => None,
        })
    };
    assert_eq!(at(&d), Some(999));
    d.said(1001, GENERAL, MIRA);
    d.paint();
    assert_eq!(at(&d), Some(999));
    d.press_key(K::Enter, false);
    assert!(matches!(d.a.keyboard_hit().map(|h| &h.act), Some(Act::Reply(999))));
    d.press_key(K::Esc, false);
    assert_eq!(at(&d), Some(999));
    d.a.typed("still writing");
    d.paint();
    assert_eq!(d.a.ed_string(), "still writing");
    assert!(d.a.keyboard_hit().is_none());
    d.press_key(K::Tab, false);
    d.a.pointer(12, 12);
    assert!(d.a.keyboard.is_none());
}

#[test]
fn enter_defaults_to_staying_and_escape_closes_one_layer() {
    let mut d = desk();
    d.a.act(Act::Settings(me::Page::Account));
    d.a.keyboard_start();
    d.paint();
    d.a.act(Act::AskLogout);
    d.paint();
    assert!(matches!(d.a.keyboard_hit().map(|h| &h.act), Some(Act::Close)));
    d.press_key(K::Enter, false);
    assert!(matches!(d.a.keyboard_hit().map(|h| &h.act), Some(Act::Settings(me::Page::Account))));
    d.a.act(Act::AskLogout);
    d.paint();
    d.press_key(K::Up, false);
    assert!(matches!(d.a.keyboard_hit().map(|h| &h.act), Some(Act::Logout)));
    d.press_key(K::Esc, false);
    assert!(matches!(d.a.popup, Some(Popup::Settings { .. })));
    d.press_key(K::Esc, false);
    assert!(d.a.popup.is_none());
}

#[test]
fn escape_leaves_the_search_field_after_its_suggestions() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Reply(997));
    d.a.act(Act::Search);
    d.paint();
    assert!(!d.a.search.as_ref().unwrap().offers.is_empty());
    d.press_key(K::Esc, false);
    assert!(d.a.search.as_ref().unwrap().offers.is_empty());
    d.press_key(K::Esc, false);
    assert!(d.a.search.is_none());
    assert!(d.a.reply.is_some());
}

#[test]
fn reply_mentions_follow_the_recipient_and_stay_with_the_draft() {
    use crate::reply::Reply;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    assert!(a.reply_to(990).mentions());
    a.shift = true;
    assert!(!a.reply_to(990).mentions());
    let u: User = from(json!({"id": MIRA, "mention_reply_flags": "5", "mention_flags": 1}));
    a.d.users.insert(MIRA, u);
    assert!(a.reply_to(990).mentions());
    let m: Member = from(json!({"mention_reply_flags": null, "mention_flags": "2"}));
    a.d.guilds[0].members.insert(MIRA, m.into());
    a.act(Act::Reply(990));
    a.act(Act::ReplyMention(false));
    assert!(matches!(a.popup, Some(Popup::Menu { .. })));
    assert!(!a.reply.unwrap().mentions());
    a.act(Act::ReplyMention(true));
    a.begin_edit(991, "edit", vec![]);
    a.stash(GENERAL);
    a.unstash(GENERAL);
    a.end_edit();
    assert!(a.reply.unwrap().mentions());
    a.act(Act::ReplyMention(false));
    assert!(a.popup.is_none() && !a.reply.unwrap().mentions());
    a.log().msgs[0].author.id = ME;
    assert!(matches!(a.reply_to(990), Reply::Plain(990)));
    a.log().msgs[1].webhook_id = 12;
    assert!(matches!(a.reply_to(991), Reply::Plain(991)));
    assert!(matches!(from::<Reply>(json!(990)), Reply::Plain(990)));
}

#[path = "server_tests.rs"]
mod servers;

#[path = "network_tests.rs"]
mod network;

#[path = "display_tests.rs"]
mod display;

#[path = "looks_tests.rs"]
mod looks;

#[test]
fn preview_menu_keeps_other_flags_and_follows_partial_updates() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1000, GENERAL, ME);
    m.flags = 4096;
    let action = |a: &App, m: &Message| a.message_items(m).into_iter().find(|(s, _)| s.ends_with("link previews"));
    assert!(action(&d.a, &m).is_none());
    m.embeds.push(Embed::default());
    let Some((label, Act::Do(r))) = action(&d.a, &m) else { panic!() };
    assert_eq!(label, "Hide link previews");
    assert_eq!(r.body, json!({"flags":4100}));
    assert_eq!(r.path, "/channels/100/messages/1000");
    m.author.id = MIRA;
    m.channel_id = 888;
    assert!(action(&d.a, &m).is_none());
    d.on(Ev::Update(Box::new(from(json!({"channel_id":GENERAL,"id":1000,"flags":"4100"})))));
    let mut m = d.a.log().msgs.last().unwrap().clone();
    assert!(m.previews_hidden());
    m.author.id = ME;
    let Some((label, Act::Do(r))) = action(&d.a, &m) else { panic!() };
    assert_eq!(label, "Show link previews");
    assert_eq!(r.body, json!({"flags":4096}));
}

#[test]
fn restricted_destinations_never_open_through_a_jump_or_voice() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.d.channels.get_mut(&RANDOM).unwrap().nsfw_override = Some(true);
    d.a.act(Act::Goto(RANDOM, 12));
    assert_eq!(d.a.chan, GENERAL);
    assert!(!d.a.logs.contains_key(&RANDOM));
    assert!(matches!(d.a.popup, Some(Popup::Gate(RANDOM, crate::age::Gate::Closed, _))));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::AcceptEntry)));
    d.a.act(Act::Close);
    d.a.d.channels.get_mut(&RANDOM).unwrap().kind = 2;
    d.a.act(Act::Voice(RANDOM));
    assert!(d.a.voice.call.is_none());
    assert_eq!(d.a.chan, GENERAL);
    d.a.act(Act::Close);
    d.a.d.me.nsfw_allowed = Some(true);
    d.a.act(Act::Open(RANDOM));
    assert!(matches!(d.a.popup, Some(Popup::Gate(RANDOM, crate::age::Gate::Channel(RANDOM), _))));
    d.a.act(Act::Close);
    assert_eq!(d.a.chan, GENERAL);
}

#[test]
fn recording_needs_permission_to_attach_and_stops_when_it_is_lost() {
    use crate::admin::{ATTACH, SEND};
    use crate::audio::Record;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let guild = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    guild.members.insert(ME, Default::default());
    guild.roles.insert(TEA, from(json!({"id":"10","permissions": (1u64 << SEND).to_string()})));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Record(Record::Start))));
    d.a.act(Act::Record(Record::Start));
    assert!(d.a.recorder.is_none());
    let allow = |d: &mut Desk| {
        let guild = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
        guild.roles.get_mut(&TEA).unwrap().permissions ^= 1 << ATTACH;
    };
    allow(&mut d);
    d.a.act(Act::Record(Record::Start));
    assert!(d.a.recorder.is_some());
    // A new session after a lost connection keeps what is being recorded.
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert!(d.a.recorder.is_some());
    d.a.act(Act::Open(RANDOM));
    assert!(d.a.recorder.is_none());
    d.a.open(GENERAL);
    let guild = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    guild.members.insert(ME, Default::default());
    guild.roles.insert(TEA, from(json!({"id":"10","permissions": ((1u64 << SEND) | (1 << ATTACH)).to_string()})));
    d.a.act(Act::Record(Record::Start));
    assert!(d.a.recorder.is_some());
    allow(&mut d);
    d.a.tick();
    assert!(d.a.recorder.is_none());
}

#[test]
fn formatting_keeps_the_selection_and_paste_uses_its_label() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    let key = |a: &mut App, text: &str, shift| {
        a.key(KeyIn { k: K::Char, text: text.into(), ctrl: true, shift, alt: false });
    };
    for (name, shift, mark) in [
        ("b", false, "**"),
        ("i", false, "*"),
        ("u", false, "__"),
        ("s", true, "~~"),
        ("e", true, "`"),
        ("p", true, "||"),
    ] {
        a.set_editor("café");
        key(a, "a", false);
        key(a, name, shift);
        assert_eq!(a.ed_text, format!("{mark}café{mark}"));
        assert_eq!(a.ed.copy_selection().as_deref(), Some("café"));
        key(a, name, shift);
        assert_eq!(a.ed_text, "café");
        a.set_editor("");
        key(a, name, shift);
        a.typed("x");
        assert_eq!(a.ed_text, format!("{mark}x{mark}"));
    }
    a.set_editor("a\nb");
    key(a, "a", false);
    key(a, "e", true);
    assert_eq!(a.ed_text, "```\na\nb\n```");
    key(a, "e", true);
    assert_eq!(a.ed_text, "a\nb");
    // Selecting a fenced code block including its fences unwraps it rather than double-wrapping.
    a.set_editor("```\na\nb\n```");
    key(a, "a", false);
    key(a, "e", true);
    assert_eq!(a.ed_text, "a\nb");
    a.set_editor("\n```a```\n");
    key(a, "a", false);
    key(a, "e", true);
    assert_eq!(a.ed_text, "```\n\n```a```\n\n```");
    a.set_editor("**word**");
    key(a, "a", false);
    key(a, "b", false);
    assert_eq!(a.ed_text, "word");
    key(a, "b", false);
    key(a, "i", false);
    assert_eq!(a.ed_text, "***word***");
    key(a, "i", false);
    key(a, "b", false);
    a.pasted(" https://example.org/a_(b) ");
    assert_eq!(a.ed_text, "[word](<https://example.org/a_(b)>)");
    for label in ["x\ny", "a[b]", "https://example.org", " "] {
        a.set_editor(label);
        key(a, "a", false);
        a.pasted("https://example.net");
        assert_eq!(a.ed_text, "https://example.net");
    }
}

#[test]
fn quick_reactions_use_available_favourites_without_moving_reply() {
    let mut d = desk();
    d.open(GENERAL, 970..1001);
    d.a.d.prefs.emoji = vec!["custom:10:999".into(), "unicode:wave".into()];
    d.a.d.prefs.frequent = vec!["unicode:wave".into(), "unicode:heart".into()];
    d.paint();
    let area = d.a.area_msgs;
    d.a.pointer(area.x + 120, area.y + area.h / 2);
    d.paint();
    let reply = |a: &App| a.hits.iter().find(|h| matches!(h.act, Act::Reply(_))).unwrap().r;
    let before = reply(&d.a);
    let quick: Vec<_> =
        d.a.hits
            .iter()
            .filter_map(|h| match &h.act {
                Act::Quick(id, e) => Some((*id, e.clone())),
                _ => None,
            })
            .collect();
    assert_eq!(quick.len(), 3);
    for ((_, e), name) in quick.iter().zip(["wave", "heart", "thumbsup"]) {
        assert_eq!(Some(e.name.as_str()), text::emoji_named(name));
    }
    d.a.act(Act::Flip(me::Flip::QuickReactions));
    d.paint();
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Quick(..))));
    assert_eq!(reply(&d.a), before);
    let (id, e) = quick[0].clone();
    d.a.act(Act::Quick(id, e));
    assert!(d.a.log().msgs.iter().find(|m| m.id == id).unwrap().reactions[0].me);
}

#[test]
fn quick_and_typed_reactions_use_the_picker_tone_unless_given_one() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.d.prefs.tone = 5;
    d.a.d.prefs.emoji = vec!["unicode:wave".into()];
    let quick = d.a.quick_reactions(1);
    let wave = emojis::get_by_shortcode("wave").unwrap();
    let dark = wave.with_skin_tone(emojis::SkinTone::Dark).unwrap().as_str();
    assert_eq!(quick[0].name, dark);
    assert!(d.a.shorthand("+:wave:"));
    assert!(d.a.shorthand("+:wave::skin-tone-3:"));
    let reactions = &d.a.log().msgs.last().unwrap().reactions;
    assert_eq!(reactions[0].emoji.name, dark);
    assert_eq!(reactions[1].emoji.name, wave.with_skin_tone(emojis::SkinTone::Medium).unwrap().as_str());
}

#[test]
fn reaction_shorthand_adds_once_and_prefers_a_reply() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    for _ in 0..2 {
        a.set_editor("  +:wave::skin-tone-3:  ");
        a.send();
        assert!(a.ed_text.is_empty());
        assert!(a.pending.is_empty());
        let reactions = &a.log().msgs.last().unwrap().reactions;
        assert_eq!(reactions.len(), 1);
        assert!(reactions[0].me);
        assert_eq!(reactions[0].count, 1);
        assert_eq!(emojis::get(&reactions[0].emoji.name).unwrap().skin_tone(), Some(emojis::SkinTone::Medium));
    }
    a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().emojis.push(Emoji {
        id: 888,
        name: "Wave".into(),
        ..Default::default()
    });
    a.act(Act::Reply(990));
    a.set_editor("+:wave~1:");
    a.send();
    assert!(a.reply.is_none());
    assert_eq!(a.log().msgs[0].reactions[0].emoji.id, 888);
    a.typed("+:heart");
    a.accept(0);
    assert!(a.ed_text.is_empty());
    assert_eq!(a.log().msgs.last().unwrap().reactions.len(), 2);
    for s in ["+:wave", "+:wave: more", "x+:wave:", "+:wave::skin-tone-6:", "+:madeup:"] {
        assert!(!a.shorthand(s));
    }
    a.editing = Some(990);
    assert!(!a.shorthand("+:wave:"));
    a.editing = None;
    a.add_file("note".into(), crate::upload::Source::Memory(Arc::new(vec![1])));
    assert!(!a.shorthand("+:wave:"));
    a.files.clear();
    a.log().msgs.clear();
    assert!(!a.shorthand("+:wave:"));
}

#[test]
fn sticker_suggestions_only_send_the_chosen_sticker() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    a.d.global_emoji = false;
    for g in &mut a.d.guilds {
        g.stickers = from(json!([{"id": g.id, "name": "Dancer", "tags": ["Wave"], "description": null}]));
    }
    a.typed("/sticker wa");
    let list = a.comp.as_ref().unwrap();
    assert!(list.stickers);
    assert_eq!(list.items.len(), 1);
    a.accept(0);
    assert_eq!(a.pending[0].body["sticker_ids"], json!([TEA.to_string()]));
    assert!(a.pending[0].body.get("content").is_none());
    assert!(a.ed_text.is_empty());
    a.typed("/stick");
    a.accept(0);
    assert_eq!(a.ed_text, "/sticker ");
    assert!(a.comp.as_ref().is_some_and(|c| c.stickers));
    a.set_editor("");
    a.typed("text /sticker");
    assert!(a.comp.is_none());
    a.editing = Some(990);
    a.set_editor("");
    a.typed("/sticker");
    assert!(a.comp.is_none());
}

#[test]
fn a_forbidden_member_list_does_not_claim_to_load() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let see = |d: &mut Desk, bits: u64| {
        let guild = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
        guild.members.insert(ME, Default::default());
        guild.roles.insert(TEA, from(json!({"id": "10", "permissions": bits.to_string()})));
        let chan = d.a.d.channels[&GENERAL].clone();
        d.a.people_hidden(&chan)
    };
    assert!(see(&mut d, 1 << 10));
    assert!(!see(&mut d, 1 << 10 | 1 << 54));
    assert!(!see(&mut d, 1 << 3));
    assert!(!d.a.people_hidden(&Channel::default()));
}

#[test]
fn sticker_and_emoji_pickers_hide_external_expressions_without_permission() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.d.global_emoji = false;
    for g in &mut d.a.d.guilds {
        g.stickers = from(json!([{"id": g.id, "name": format!("s{}", g.id)}]));
        g.emojis = from(json!([{"id": g.id * 10, "name": format!("e{}", g.id)}]));
    }
    d.a.d.prefs.emoji = vec![format!("custom:{ROCKS}:{}", ROCKS * 10)];

    d.a.act(Act::Picker(Tab::Stickers, None));
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::Sticker(TEA))));
    assert!(!d.a.hits.iter().any(|h| matches!(h.act, Act::Sticker(ROCKS))));
    d.a.act(Act::Sticker(ROCKS));
    assert!(d.a.pending.is_empty());

    d.a.act(Act::Picker(Tab::Emoji, None));
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(&h.act, Act::Emoji(e) if e.id == TEA * 10)));
    assert!(!d.a.hits.iter().any(|h| matches!(&h.act, Act::Emoji(e) if e.id == ROCKS * 10)));
}

#[test]
fn deleting_the_open_channel_closes_its_topic_and_pins() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.set_editor("draft");
    d.a.act(Act::Topic);
    assert!(matches!(d.a.popup, Some(Popup::Topic { .. })));
    d.on(Ev::ChannelDel(GENERAL));
    assert_eq!(d.a.chan, 0);
    assert!(d.a.popup.is_none() && d.a.ed_string().is_empty());

    d.open(QUARTZ, 990..1001);
    d.a.act(Act::Pins);
    assert!(matches!(d.a.popup, Some(Popup::Pins(_))));
    d.on(Ev::GuildDel(ROCKS));
    assert_eq!(d.a.chan, 0);
    assert!(d.a.popup.is_none());
}

#[test]
fn composing_at_the_cursor_keeps_unfinished_text_out_of_drafts() {
    use winit::event::Ime;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.focus(true);
    d.a.typed("tea ");
    for theme in ["wired", "dusk", "page"] {
        d.a.set_theme(theme);
        d.a.all();
        d.paint();
        let cursor = d.a.ime.caret.unwrap();
        let before = d.px.clone();
        d.a.compose_input(Ime::Preedit("café".into(), Some((3, 5))));
        d.paint();
        assert_eq!(d.a.ed_text, "tea ");
        assert_eq!(d.a.ime.caret, Some(cursor));
        assert!(d.px != before);
        d.a.compose_input(Ime::Disabled);
        d.paint();
        assert_eq!(d.a.ed_text, "tea ");
    }
    d.a.compose_input(Ime::Preedit("´".into(), None));
    d.a.compose_input(Ime::Commit("é".into()));
    assert_eq!(d.a.ed_text, "tea é");
}

#[test]
fn a_password_never_shows_while_it_is_composed() {
    use winit::event::Ime;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.focus(true);
    d.a.typed("tea");
    d.paint();
    d.a.ask_password();
    d.a.all();
    d.paint();
    let before = d.px.clone();
    d.a.compose_input(Ime::Preedit("geheim".into(), None));
    d.a.all();
    d.paint();
    assert!(d.px == before);
    d.a.compose_input(Ime::Commit("geheim".into()));
    assert_eq!(d.a.typed_secret(), "geheim");
    assert_eq!(d.a.ed_text, "tea");
}

#[test]
fn password_paste_belongs_only_to_the_requesting_field() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("keep this");
    let ctrl = |a: &mut App, text: &str| {
        a.key(KeyIn { k: K::Char, text: text.into(), ctrl: true, shift: false, alt: false });
    };
    let paste = |at| Ev::VerifyPaste(at, Some(zeroize::Zeroizing::new(" test-é ".into())));
    d.a.ask_password();
    ctrl(&mut d.a, "v");
    d.on(paste(d.a.pending_paste().unwrap()));
    for key in ["a", "c", "x", "z"] {
        ctrl(&mut d.a, key);
    }
    assert!(d.a.typed_secret() == " test-é ");
    ctrl(&mut d.a, "v");
    let late = d.a.pending_paste().unwrap();
    d.press_key(K::Esc, false);
    d.on(paste(late));
    assert_eq!(d.a.ed_text, "keep this");
    d.a.ask_password();
    d.on(paste(late));
    assert!(d.a.typed_secret().is_empty());
}

#[test]
fn hiding_the_window_or_losing_the_gateway_drops_the_password_form() {
    let mut d = desk();
    d.a.ask_password();
    d.a.typed("private");
    d.a.close_verification();
    assert!(d.a.popup.is_none());
    d.a.ask_password();
    d.a.typed("private");
    d.on(Ev::Incompatible);
    assert!(d.a.popup.is_none());
}

#[test]
fn notice_opens_the_exact_message_for_its_account() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let n = crate::notify::Notice { account: ME, chan: RANDOM, message: 989, read: false, can_reply: true };
    d.on(Ev::Notice(crate::notify::Notice { account: MIRA, ..n }));
    assert_eq!(d.a.chan, GENERAL);
    d.on(Ev::Notice(n));
    assert_eq!(d.a.chan, RANDOM);
    assert_eq!(d.a.flash.map(|f| f.0), Some(989));
    d.page(At::Around(989), 980..1001);
    assert_eq!(d.a.lay.jump, Some((989, None)));
}

#[test]
fn notice_marks_read_without_opening_or_clearing_newer_messages() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.said(1001, RANDOM, MIRA);
    d.said(1002, RANDOM, MIRA);
    let n = crate::notify::Notice { account: ME, chan: RANDOM, message: 1001, read: true, can_reply: false };
    d.on(Ev::Notice(n));
    assert_eq!(d.a.d.read_to(RANDOM), 1000);
    d.on(Ev::Notice(crate::notify::Notice { message: 1002, ..n }));
    assert_eq!(d.a.d.read_to(RANDOM), 1002);
    assert_eq!(d.a.chan, GENERAL);
}

#[test]
fn desktop_links_move_at_once_but_ask_for_the_rest_and_leave_forms_alone() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.on(Ev::Launch(String::new()));
    assert_eq!(d.a.chan, GENERAL);
    assert!(d.a.popup.is_none());
    let link = format!("fluxer://channels/{TEA}/{RANDOM}/984");
    d.a.ask_password();
    d.on(Ev::Launch(link.clone()));
    assert!(matches!(d.a.popup, Some(Popup::Verify(_))));
    assert_eq!(d.a.chan, GENERAL);
    d.press_key(K::Esc, false);
    d.on(Ev::Launch(link));
    assert!(d.a.popup.is_none());
    assert_eq!(d.a.chan, RANDOM);
    assert_eq!(d.a.flash.map(|f| f.0), Some(984));

    let person = format!("fluxer://users/{MIRA}");
    d.on(Ev::Launch(person.clone()));
    d.paint();
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!() };
    assert!(matches!(&items[0].1, Act::Url(u) if u == &person));
    d.press_key(K::Enter, false);
    assert!(d.a.popup.is_none());
}

#[test]
fn the_notification_menu_explains_what_will_be_inherited() {
    let mut d = desk();
    d.a.d.channels.get_mut(&GENERAL).unwrap().parent_id = 55;
    d.a.d.channels.insert(55, Channel { id: 55, guild_id: TEA, kind: 4, ..Default::default() });
    d.on(Ev::GuildSettings(Box::new(from(json!({
        "guild_id": "10", "message_notifications": 0,
        "channel_overrides": {"55": {"message_notifications": 1}, "100": {"message_notifications": 2}}
    })))));
    d.a.level_menu(GENERAL);
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!() };
    assert!(items.iter().any(|(s, _)| s == "Nothing (current)"));
    assert!(items.iter().any(|(s, _)| s == "Category · Only mentions"));
    d.a.act(Act::GuildMenu(TEA));
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!() };
    assert!(items.iter().any(|(_, a)| matches!(a, Act::Notify(TEA, 0, crate::notify::Change::Level(3)))));
}

#[test]
fn shortcuts_in_search_do_not_cut_or_undo_the_channel_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("keep this");
    d.a.act(Act::Search);
    d.a.typed("query");
    for key in ["z", "a", "x"] {
        d.a.key(KeyIn { k: K::Char, text: key.into(), ctrl: true, shift: false, alt: false });
        assert_eq!(d.a.ed_string(), "keep this");
    }
    d.a.pasted(" here");
    assert_eq!(d.a.search.as_ref().unwrap().q, "query here");
    d.a.act(Act::CloseSearch);
    d.a.undo_text(false);
    assert_eq!(d.a.ed_string(), "");
}

#[test]
fn writing_undo_groups_typing_and_restores_selection_and_mentions() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    let ctrl = |a: &mut App, text: &str, shift| {
        a.key(KeyIn { k: K::Char, text: text.into(), ctrl: true, shift, alt: false });
    };
    for ch in ["c", "a", "f", "é"] {
        a.typed(ch);
    }
    ctrl(a, "z", false);
    assert_eq!(a.ed_text, "");
    ctrl(a, "z", true);
    assert_eq!(a.ed_text, "café");
    ctrl(a, "a", false);
    ctrl(a, "b", false);
    a.pasted("https://example.org");
    ctrl(a, "z", false);
    assert_eq!(a.ed_text, "**café**");
    assert_eq!(a.ed.copy_selection().as_deref(), Some("café"));
    ctrl(a, "z", false);
    assert_eq!(a.ed_text, "café");
    a.typed("@hel");
    ctrl(a, "y", false);
    assert_eq!(a.ed_text, "@hel");
    a.comp = Some(Complete {
        start: 0,
        items: vec![("@Helen".into(), "@Helen ".into(), Some(Emoji { id: MIRA, ..Default::default() }))],
        sel: 0,
        stickers: false,
    });
    a.accept(0);
    ctrl(a, "z", false);
    assert_eq!(a.ed_text, "@hel");
    assert!(a.picked.is_empty());
    ctrl(a, "y", false);
    assert_eq!(a.encode(&a.ed_text), "<@2>");
    a.sent_text();
    ctrl(a, "z", false);
    assert!(a.ed_text.is_empty());
}

#[test]
fn writing_selects_to_either_end_of_a_multiline_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    a.set_editor("first\nsecond");
    for (k, shift) in [(K::Home, true), (K::Home, false), (K::End, true)] {
        a.key(KeyIn { k, text: String::new(), ctrl: true, shift, alt: false });
        assert_eq!(a.ed.copy_selection().as_deref(), shift.then_some("first\nsecond"));
    }
}

#[test]
fn writing_continues_lists_and_quotes_except_in_code() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    for (before, after) in [
        ("  - a", "  - a\n  - "),
        ("  - ", ""),
        ("> 9. café", "> 9. café\n> 10. "),
        ("> 10. ", "> "),
        ("> ", ""),
        ("> hello", "> hello\n> "),
        ("* one\n* ", "* one\n"),
        ("not - a", "not - a\n"),
        ("+ ", "+ \n"),
        ("+ one", "+ one\n"),
        ("```\n- a", "```\n- a\n"),
    ] {
        d.a.set_editor(before);
        d.press_key(K::Enter, true);
        assert_eq!(d.a.ed_text, after);
        d.a.undo_text(false);
        assert_eq!(d.a.ed_text, before);
    }
    d.a.set_editor("1. ab");
    d.press_key(K::Left, false);
    d.press_key(K::Enter, true);
    assert_eq!(d.a.ed_text, "1. a\n2. b");
}

#[test]
fn writing_counts_wire_text_and_keeps_a_failed_conversion() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    a.d.max_message = 5;
    a.set_editor("abc");
    assert_eq!(a.ed_count, None);
    a.set_editor("a\u{1f600}b");
    assert_eq!(a.ed_count, Some(4));
    a.set_editor("/msg @friend private");
    a.attach_text();
    assert!(a.files.is_empty());
    assert_eq!(a.ed_text, "/msg @friend private");
    a.set_editor("@silent abcdef");
    assert_eq!(a.ed_count, Some(6));
    a.send();
    assert!(a.pending.is_empty());
    assert_eq!(a.ed_text, "@silent abcdef");
    a.d.max_file = 3;
    a.attach_text();
    assert_eq!(a.ed_text, "@silent abcdef");
    a.d.max_file = 100;
    a.attach_text();
    assert_eq!(a.ed_text, "@silent ");
    assert_eq!(a.files[0].name, "message.txt");
    assert_eq!(a.files[0].data.len(), 6);
    a.send();
    assert_eq!(a.pending[0].body["flags"], 4096);
    assert_eq!(a.pending[0].body["content"], "");
}

#[test]
fn writing_ranks_mentions_and_keeps_a_keyboard_choice_when_names_arrive() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let joined = |id: Id, name: &str| Ev::Members {
        guild: TEA,
        members: vec![from(json!({"user": {"id": id, "username": name}}))],
        nonce: 0,
    };
    d.on(joined(3, "mary_ann"));
    d.on(joined(4, "anny"));
    d.on(joined(5, "joanna"));
    d.on(joined(6, "ann"));
    d.a.typed("@ann");
    let list = d.a.comp.as_ref().unwrap();
    let names: Vec<_> = list.items.iter().map(|i| i.0.as_str()).collect();
    assert_eq!(names, ["@ann", "@anny", "@mary_ann", "@joanna"]);
    d.press_key(K::Down, false);
    d.press_key(K::Down, false);
    d.on(joined(7, "anna"));
    let list = d.a.comp.as_ref().unwrap();
    assert_eq!(list.items[list.sel].0, "@mary_ann");
    d.press_key(K::PgDn, false);
    let list = d.a.comp.as_ref().unwrap();
    assert_eq!(list.items[list.sel].0, "@joanna");
    d.press_key(K::PgUp, false);
    d.press_key(K::Tab, true);
    d.press_key(K::Tab, false);
    assert_eq!(d.a.ed_text, "@joanna ");
    d.a.typed("@ann");
    d.press_key(K::Esc, false);
    d.on(joined(8, "annette"));
    assert!(d.a.comp.is_none());
}

#[test]
fn writing_ranks_exact_channels_and_stickers_before_partial_matches() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.d.channels.get_mut(&RANDOM).unwrap().name = "gen".into();
    d.a.typed("#gen");
    assert_eq!(d.a.comp.as_ref().unwrap().items[0].0, "#gen");
    d.a.clear_editor();
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().stickers = from(json!([
        {"id": 31, "name": "wave_back"}, {"id": 32, "name": "wave"}
    ]));
    d.a.d.prefs.stickers = vec![31];
    d.a.typed("/sticker wave");
    assert_eq!(d.a.comp.as_ref().unwrap().items[0].2.as_ref().unwrap().id, 32);
}

#[test]
fn writing_recent_emoji_follow_the_account_and_exclude_code() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let wave = emojis::get_by_shortcode("wave").unwrap().as_str();
    let clap = emojis::get_by_shortcode("clap").unwrap().as_str();
    let mut sent = msg(1002, GENERAL, ME);
    sent.content = format!("{wave}{clap}{wave} <:test:309>\n```\n<:code:900>\n```");
    d.on(Ev::Create(Box::new(sent)));
    assert_eq!(d.a.d.recent_emoji, ["309".into(), format!("unicode:{wave}"), format!("unicode:{clap}")]);
    let mut other = ready();
    other["user"]["id"] = "33".into();
    d.on(Ev::Ready(Box::new(from(other))));
    assert!(d.a.d.recent_emoji.is_empty());
}

#[test]
fn writing_finds_the_open_draft_and_parked_files_by_channel() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.add_file("draft.txt".into(), crate::upload::Source::Memory(Arc::new(vec![1])));
    d.open(RANDOM, 990..1001);
    d.a.typed("unfinished");
    assert_eq!(d.a.drafts_like("").len(), 2);
    assert_eq!(d.a.drafts_like("#gen"), [GENERAL]);
    assert_eq!(d.a.drafts_like("random Tea"), [RANDOM]);
    d.a.clear_editor();
    assert_eq!(d.a.drafts_like(""), [GENERAL]);
    d.a.open(GENERAL);
    d.a.act(Act::Unattach(0));
    assert!(d.a.drafts_like("").is_empty());
}

#[test]
fn a_delayed_message_cue_cannot_outlive_a_change_to_quiet_or_another_account() {
    let mut d = desk();
    d.a.cfg.notify = true;
    let n = crate::notify::Notice { account: ME, chan: RANDOM, message: 1001, read: false, can_reply: true };
    d.a.d.set.status = "dnd".into();
    d.on(Ev::MessageCue(n));
    d.a.d.set.status = "online".into();
    d.on(Ev::MessageCue(crate::notify::Notice { account: MIRA, ..n }));
    d.a.d.channels.get_mut(&RANDOM).unwrap().nsfw_override = Some(true);
    d.on(Ev::MessageCue(n));
    d.a.d.channels.get_mut(&RANDOM).unwrap().nsfw_override = None;
    assert!(d.a.sounds.made.is_empty());
    d.on(Ev::MessageCue(n));
    assert_eq!(d.a.sounds.made, [crate::voice::Cue::Message]);
}

#[test]
fn inline_reply_uses_the_notified_message_and_leaves_the_composer_alone() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("Draft in general");
    let n = crate::notify::Notice { account: ME, chan: RANDOM, message: 984, read: false, can_reply: true };
    d.on(Ev::ReplyNotice(crate::notify::Notice { account: MIRA, ..n }, "wrong account".into()));
    d.on(Ev::ReplyNotice(crate::notify::Notice { chan: 999, ..n }, "gone".into()));
    d.on(Ev::ReplyNotice(n, "   ".into()));
    let limit = d.a.d.max_message;
    d.a.d.max_message = 1;
    d.on(Ev::ReplyNotice(n, "\u{1D11E}".into()));
    d.a.d.max_message = limit;
    assert!(d.a.pending.is_empty());
    d.on(Ev::ReplyNotice(n, "/ban is just text".into()));
    assert_eq!(d.a.pending.len(), 1);
    let p = &d.a.pending[0];
    assert_eq!(p.channel, RANDOM);
    assert_eq!(p.body["content"], "/ban is just text");
    assert_eq!(p.body["message_reference"]["message_id"], "984");
    assert_eq!(p.body["allowed_mentions"]["replied_user"], false);
    assert_eq!(d.a.chan, GENERAL);
    assert_eq!(d.a.ed_string(), "Draft in general");
}
