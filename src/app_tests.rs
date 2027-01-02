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
    /// So that there is somewhere to go back and forward to.
    fn open_trail(&mut self) {
        let visit = |chan| Visit { chan, reading: None };
        (self.a.trail, self.a.at) = (vec![visit(RANDOM), visit(GENERAL), visit(QUARTZ)], 1);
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
fn a_favourite_menu_and_its_questions_return_to_the_same_picker() {
    let mut d = desk();
    let f = Box::new(from::<Favorite>(json!({"id": "17", "name": "A clip", "url": "https://example.net/a.mp4"})));
    let same_picker = |p: &Option<Popup>| {
        assert!(matches!(p, Some(Popup::Picker { tab: Tab::Favs, q, scroll, .. }) if q == "clip" && *scroll == 42.0));
    };
    d.a.popup = Some(Popup::Picker { tab: Tab::Favs, q: "clip".into(), react: None, scroll: 42.0 });
    d.a.favs.push((*f).clone());

    d.a.hits = vec![Hit { r: Rect::new(0, 0, 200, 200), act: Act::Fav(f.clone()), alt: Some(Act::FavMenu(f.id)) }];
    d.a.mouse = (80, 90);
    d.a.click(true);
    assert!(matches!(d.a.popup, Some(Popup::Menu { x: 80, y: 90, .. })));
    d.a.hits.clear();
    d.a.click(false);
    same_picker(&d.a.popup);

    d.a.touch.on = true;
    d.a.hits = vec![Hit { r: Rect::new(0, 0, 200, 200), act: Act::Fav(f.clone()), alt: Some(Act::FavMenu(f.id)) }];
    d.a.finger(winit::event::TouchPhase::Started, 1, (80, 90));
    d.a.finger_tick(Instant::now() + Duration::from_secs(1));
    d.a.finger(winit::event::TouchPhase::Ended, 1, (80, 90));
    assert!(matches!(d.a.popup, Some(Popup::Menu { .. })));
    d.a.act(Act::AskUnFav(f.id));
    d.a.act(Act::Close);
    same_picker(&d.a.popup);
    assert_eq!(d.a.favs.len(), 1);

    d.a.act(Act::FavMenu(f.id));
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!() };
    let rename = items.iter().find(|(label, _)| label == "Rename").unwrap().1.clone();
    d.a.act(rename);
    assert!(d.a.touch.typing);
    let sent = |d: &mut Desk| {
        let Some(Popup::Ask(a)) = &mut d.a.popup else { panic!() };
        assert_eq!((a.req.method, a.req.path.as_str()), ("PATCH", "/users/@me/favorites/17"));
        let asked = std::sync::Arc::new(());
        a.pending_favorite = Some(asked.clone());
        a.q = "A renamed clip".into();
        asked
    };
    let asked = sent(&mut d);
    d.on(Ev::FavEdited { asked, typed: "A renamed clip".into(), res: Err("Try again".into()) });
    assert!(matches!(&d.a.popup, Some(Popup::Ask(a)) if a.q == "A renamed clip" && a.pending_favorite.is_none()));
    let asked = sent(&mut d);
    let updated = Favorite { name: "A renamed clip".into(), ..(*f).clone() };
    d.on(Ev::FavEdited { asked, typed: updated.name.clone(), res: Ok(Box::new(updated)) });
    same_picker(&d.a.popup);
    assert!(!d.a.touch.typing);
    assert_eq!(d.a.favs[0].name, "A renamed clip");

    d.a.act(Act::FavMenu(f.id));
    d.a.act(Act::Fav(f));
    assert!(d.a.popup.is_none() && d.a.under.is_none() && d.a.favs.is_empty());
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
    let pad = d.a.px(8.0);
    assert!(at("Stop").y - pad > at("High water").bottom());
    assert_eq!(at("Meadow").y - at("Stop").bottom(), 2 * pad - d.a.px(1.0));
    assert!(at("Stay safe").y > at("Meadow").bottom() + pad);
}

#[test]
fn blank_lines_stay_except_around_headings() {
    let gaps = |s: &str| crate::text::parse(s).iter().map(|b| b.gap).collect::<Vec<_>>();
    assert_eq!(gaps("one\n\n# Head\n\ntwo"), [0, 0, 0]);
    assert_eq!(gaps("one\n\n- item\n\n\ntwo\n> quote"), [0, 1, 2, 0]);
    assert_eq!(gaps("> a\n\n> b\n\n"), [0, 1]);
    assert_eq!(gaps("\n\n```\ncode\n```\n\nafter"), [0, 1]);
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
fn older_messages_say_their_day() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.paint();
    let now = crate::now();
    let (old, clock) = (now - 40 * 86400, |d: &Desk, t| d.a.cfg.display.clock(t));
    assert!(!d.a.fluxer());
    assert_eq!(d.a.stamped(old), format!("{} at {}", crate::date(old), clock(&d, old)));
    assert_eq!(d.a.stamped(now), clock(&d, now));
}

#[test]
fn show_more_anchors_the_first_line_and_lasts_for_this_visit() {
    for code in [false, true] {
        let mut d = desk();
        d.open(GENERAL, 970..1001);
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
    use crate::icons::Caption;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = format!("Countdown <t:{}:R> and <t:1700000003:T>", crate::now() + 30);
    m.edited_timestamp = Some("2026-01-01T00:00:00Z".into());
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    assert!(d.a.minute.unwrap() <= Instant::now() + Duration::from_secs(1));
    for secs in [1700000003, 1767225600] {
        let (r, _) =
            d.a.signs.iter().find(|s| matches!(s.1, Caption::Time(t) | Caption::Edited(t) if t == secs)).unwrap();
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
fn the_report_button_is_only_there_when_asked_for() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    assert!(!d.a.cfg.trouble);
    let there = |d: &Desk| d.a.hits.iter().any(|h| matches!(h.act, Act::Trouble(_)));
    d.a.all();
    d.paint();
    assert!(!there(&d));
    d.a.flip(me::Flip::Trouble);
    d.paint();
    assert!(there(&d));
    let words = d.a.state_words();
    assert!(words.contains("channel: 100\n") && words.contains("call: none"), "{words}");
    // Neither names nor what people wrote.
    assert!(!words.contains("general") && !words.contains("Tea") && !words.contains("words 99"), "{words}");
    d.a.flip(me::Flip::Trouble);
    d.paint();
    assert!(!there(&d));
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
    let img = crate::canvas::Img { w: 420, h: 210, px: vec![0xff12_3456; 420 * 210], opaque: true };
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
    d.a.logs.remove(&GENERAL);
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
        // The bar beside them does move: there is more below.
        let end = r.right() - 8;
        rows.flat_map(|y| d.px[(y * 1100 + r.x) as usize..(y * 1100 + end) as usize].to_vec()).collect::<Vec<_>>()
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
    assert!(!d.a.person_items(MIRA, 0).iter().any(|(_, a)| matches!(a, Act::Message(_))));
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
    assert!(d.a.person_items(MIRA, 0).iter().any(|(_, a)| matches!(a, Act::Message(_))));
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
    d.a.lay.turn(1, 0);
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
fn a_reaction_counts_wherever_the_message_is_on_show() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    // One is from the open channel, the other isn't.
    let hits = vec![msg(990, GENERAL, MIRA), msg(700, RANDOM, MIRA)];
    d.a.search = Some(Search { hits, total: 2, ..Default::default() });
    d.a.popup = Some(Popup::Pins(Search { hits: vec![msg(990, GENERAL, MIRA)], total: 1, ..Default::default() }));
    // The pins are still there below a picture.
    d.a.act(Act::Zoom(Default::default()));
    assert!(matches!(d.a.under.as_deref(), Some(Popup::Pins(_))));
    let thumb = || Emoji { name: "👍".into(), ..Default::default() };
    let count = |m: &Message| m.reactions.iter().map(|r| r.count).sum::<u32>();
    let all = |d: &Desk| {
        let Some(Popup::Pins(p)) = d.a.under.as_deref() else { panic!("the pins went away") };
        let s = d.a.search.as_ref().unwrap();
        let log = d.a.logs[&GENERAL].msgs.iter().find(|m| m.id == 990).unwrap();
        [count(log), count(&s.hits[0]), count(&p.hits[0]), count(&s.hits[1])]
    };
    d.a.act(Act::React(990, thumb()));
    assert_eq!(all(&d), [1, 1, 1, 0]);
    d.a.act(Act::React(700, thumb()));
    assert_eq!(all(&d), [1, 1, 1, 1]);
    assert_eq!(d.a.shown(700).map(|m| m.channel_id), Some(RANDOM));
    // Again takes it back.
    d.a.act(Act::React(700, thumb()));
    assert_eq!(all(&d), [1, 1, 1, 0]);
    d.on(Ev::ReactionsCleared { channel: GENERAL, message: 990, emoji: None });
    assert_eq!(all(&d), [0; 4]);
}

#[test]
fn what_was_found_stands_below_its_channel_and_works() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let with = |mut m: Message, text: &str| {
        m.content = text.into();
        m
    };
    let long = vec!["line"; 60].join("\n");
    let hits = vec![
        with(msg(995, GENERAL, MIRA), "see <#101> and https://example.org/a"),
        msg(994, GENERAL, MIRA),
        with(msg(700, RANDOM, MIRA), &long),
        msg(993, GENERAL, MIRA),
    ];
    d.a.search = Some(Search { hits, total: 4, done: Some("x".into()), ..Default::default() });
    d.a.resize(1100, 1400, 1.0);
    d.paint();
    let right = d.a.area_right;
    let there = |d: &Desk, f: fn(&Act) -> bool| -> Vec<Rect> {
        let mut v: Vec<Rect> =
            d.a.hits.iter().filter(|h| right.contains(h.r.x, h.r.y) && f(&h.act)).map(|h| h.r).collect();
        v.sort_by_key(|r| r.y);
        v
    };
    // Three channels: the second message goes on in the first one.
    let names = there(&d, |a| matches!(a, Act::Open(GENERAL | RANDOM)));
    let cards = there(&d, |a| matches!(a, Act::Goto(..)));
    assert_eq!(cards.len(), 4);
    let inside = |r: &Rect| cards.iter().any(|c| c.contains(r.x, r.y));
    assert_eq!(names.iter().filter(|r| !inside(r)).count(), 3);
    // What is in a message does its own thing, and lies on top of the way to it.
    assert_eq!(names.iter().filter(|r| inside(r)).count(), 1);
    let link = there(&d, |a| matches!(a, Act::Url(u) if u == "https://example.org/a"))[0];
    assert!(matches!(d.a.hit(link.x + 2, link.y + 2).unwrap().act, Act::Url(_)));
    assert!(d.a.hits.iter().filter(|h| inside(&h.r)).all(|h| !matches!(h.alt, Some(Act::MsgMenu(_)))));
    // A long one is cut off until it is asked for.
    let more = there(&d, |a| matches!(a, Act::Found(_)));
    assert_eq!(more.len(), 1);
    assert!(cards[2].h < 500);
    d.a.act(Act::Found(crate::view::found::Do::Whole(700)));
    d.paint();
    assert!(there(&d, |a| matches!(a, Act::Found(_))).is_empty());
    assert!(there(&d, |a| matches!(a, Act::Goto(..)))[2].h > 700);
}

#[test]
fn a_right_click_on_a_link_copies_that_link() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, MIRA);
    m.content = "see https://example.org/a and [that](https://example.net/b)".into();
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    let menu = |d: &mut Desk, at: Rect| {
        d.a.mouse = (at.x + 2, at.y + at.h / 2);
        d.a.click(true);
        let Some(Popup::Menu { items, .. }) = d.a.popup.take() else { panic!() };
        items
    };
    for url in ["https://example.org/a", "https://example.net/b"] {
        let on = |h: &&Hit| crate::links::address(&h.act).as_deref() == Some(url);
        let at = d.a.hits.iter().find(on).unwrap().r;
        let items = menu(&mut d, at);
        let i = items.iter().position(|(s, _)| s == "Copy link").unwrap();
        assert!(matches!(&items[i].1, Act::CopyText(t) if t == url));
        assert_eq!(crate::links::address(&items[i + 1].1).as_deref(), Some(url));
        assert_eq!(items.iter().filter(|(s, _)| s == "Copy message link").count(), 1);
    }
    // Next to a link it is only about the message.
    let row = d.a.hits.iter().find(|h| matches!(h.alt, Some(Act::MsgMenu(1000)))).unwrap().r;
    assert!(menu(&mut d, row).iter().all(|(s, _)| s != "Copy link" && s != "Open link"));
}

#[test]
fn what_blocked_people_wrote_is_found_but_hidden() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": "2", "type": 2})))));
    d.a.search =
        Some(Search { hits: vec![msg(995, RANDOM, MIRA)], total: 1, done: Some("x".into()), ..Default::default() });
    d.paint();
    let right = d.a.area_right;
    let hides = |d: &Desk| d.a.hits.iter().any(|h| right.contains(h.r.x, h.r.y) && matches!(h.act, Act::Spoiler(995)));
    assert!(hides(&d));
    d.a.act(Act::Spoiler(995));
    d.paint();
    assert!(!hides(&d));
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
        at: Rect::default(),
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
fn a_card_leads_to_what_is_in_common() {
    let mut d = desk();
    d.a.resize(1200, 900, 1.0);
    d.a.act(Act::Profile(MIRA));
    let profile = json!({"user": {"id": "2"}, "mutual_guilds": [{"id": TEA}], "mutual_friends": [{"id": "7", "username": "kim"}]});
    d.on(Ev::Profile { user: MIRA, guild: TEA, res: Ok(Box::new(from(profile))) });
    d.a.all();
    d.paint();
    for tab in [1, 2] {
        assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::ProfileTab(n) if n == tab)));
    }
    d.a.act(Act::ProfileTab(2));
    d.paint();
    let Some(Popup::Profile(s)) = &d.a.popup else { panic!("the profile is gone") };
    assert!(s.full && s.tab == 2 && s.data.is_some());
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::FullProfile(7))));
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

/// What wasn't open for long is forgotten, so on the way back it is fetched.
#[test]
fn fetched_messages_fade_in_like_kept_ones() {
    let mut d = desk();
    (d.a.motion.test, d.a.focused) = (true, true);
    d.open(GENERAL, 990..1001);
    d.open(QUARTZ, 990..1001);
    d.a.logs.remove(&GENERAL);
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
fn saved_emoji_without_a_picture_are_skipped() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let new = "\u{1faeb}";
    assert!(!text::has_picture(emojis::get(new).unwrap()));
    d.a.d.prefs.emoji = vec![format!("unicode:{new}"), "unicode:wave".into()];
    assert_eq!(d.a.quick_reactions(1)[0].name, "👋");
    d.a.act(Act::Picker(Tab::Emoji, None));
    d.paint();
    let shown = |s: &str| d.a.hits.iter().any(|h| matches!(&h.act, Act::Emoji(e) if e.name == s));
    assert!(shown("👋"));
    assert!(!shown(new));
}

#[test]
fn a_reaction_given_here_counts_for_the_quick_ones() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let tada = emojis::get_by_shortcode("tada").unwrap().as_str();
    let e = || Emoji { name: tada.into(), ..Default::default() };
    assert_ne!(d.a.quick_reactions(1)[0].name, tada);
    d.a.act(Act::React(990, e()));
    assert_eq!(d.a.quick_reactions(1)[0].name, tada);
    assert_eq!(d.a.cfg.reacted.len(), 1);
    // Taking it back is no use of it.
    d.a.act(Act::React(990, e()));
    assert_eq!(d.a.cfg.reacted.len(), 1);
    let saved = Config::from_table(d.a.cfg.table());
    assert_eq!(saved.reacted, d.a.cfg.reacted);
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
fn people_in_a_thread_are_grouped_by_role() {
    let mut d = desk();
    let role = |id: Id, name: &str, position: i32, hoist: bool| Ev::RoleUp {
        guild: TEA,
        role: from(json!({"id": id.to_string(), "name": name, "position": position, "hoist": hoist})),
    };
    d.on(role(40, "Helper", 1, true));
    d.on(role(41, "Host", 3, true));
    d.on(role(42, "Colour", 9, false));
    let thread = json!({"id": "150", "type": 11, "guild_id": "10", "parent_id": "100"});
    d.a.d.channels.insert(150, from(thread));
    d.open(150, 990..1001);
    d.a.follow_people(Some((0, 20)));
    let who = |id: Id, name: &str, status: &str, roles: &[&str]| {
        json!({"user_id": id.to_string(), "presence": {"status": status},
            "member": {"user": {"id": id.to_string(), "username": name}, "roles": roles}})
    };
    let members = json!([
        who(31, "zoe", "online", &["40"]),
        who(32, "abe", "idle", &["42", "40"]),
        who(33, "both", "dnd", &["40", "41"]),
        who(34, "plain", "online", &["42"]),
        who(35, "gone", "offline", &["41"]),
    ]);
    d.on(Ev::ThreadPeople(Box::new(from(json!({"thread_id": "150", "members": members})))));
    let list = |d: &Desk| {
        let p = d.a.people.as_ref().unwrap();
        assert_eq!(p.rows.len(), p.total);
        let row = |i| match &p.rows[&i] {
            MemberRow::Group(name, n, _) => format!("{name} {n}"),
            MemberRow::Person(u, ..) => u.to_string(),
        };
        (0..p.total).map(row).collect::<Vec<_>>().join(", ")
    };
    // By the highest role that is shown apart, and by name in there. Who isn't here comes last.
    assert_eq!(list(&d), "Host 1, 33, Helper 2, 32, 31, Online 1, 34, Offline 1, 35");
    // Roles that change while the thread is open.
    d.on(role(42, "Colour", 9, true));
    assert_eq!(list(&d), "Colour 2, 32, 34, Host 1, 33, Helper 1, 31, Offline 1, 35");
    d.on(role(41, "Host", 10, true));
    assert_eq!(list(&d), "Host 1, 33, Colour 2, 32, 34, Helper 1, 31, Offline 1, 35");
    d.on(Ev::RoleDel { guild: TEA, role: 42 });
    assert_eq!(list(&d), "Host 1, 33, Helper 2, 32, 31, Online 1, 34, Offline 1, 35");
    // Someone is given a role.
    let member = from(json!({"user": {"id": "34", "username": "plain"}, "roles": ["41"]}));
    d.on(Ev::Members { guild: TEA, members: vec![member], nonce: 0 });
    assert_eq!(list(&d), "Host 2, 33, 34, Helper 2, 32, 31, Offline 1, 35");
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
fn a_deleted_message_leads_to_who_wrote_it() {
    use crate::modview::{Do, News};
    let mut d = desk();
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().owner = ME;
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Mod(Do::Toggle));
    d.paint();
    d.said(1001, RANDOM, 7);
    // The log only has the ID of the message, which isn't anyone's.
    let gone = |d: &mut Desk, chan: Id, id: Id, entry: Id| {
        d.on(Ev::Delete { channel: chan, ids: vec![id] });
        d.on(Ev::Watched(News::Logged(
            TEA,
            Box::new(from(json!({
                "id": entry.to_string(), "action_type": 72, "user_id": "8", "target_id": id.to_string(),
                "options": {"channel_id": chan.to_string()},
            }))),
        )));
        d.paint();
        let shown = |h: &Hit| match h.act {
            Act::Mod(Do::What(u, e)) if e == entry => Some(u),
            _ => None,
        };
        d.a.hits.iter().find_map(shown)
    };
    assert_eq!(gone(&mut d, GENERAL, 995, 5001), Some(MIRA));
    assert_eq!(gone(&mut d, RANDOM, 1001, 5002), Some(7));
    // Whose it was isn't known. Who deleted it is.
    assert_eq!(gone(&mut d, RANDOM, 600, 5003), Some(8));
}

#[test]
fn the_mod_view_costs_nothing_until_it_is_open() {
    use crate::modview::{Do, News};
    let mut d = desk();
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().owner = ME;
    d.a.cfg.people = true;
    d.open(GENERAL, 990..1001);
    d.paint();
    d.paint();
    d.on(Ev::Watched(News::Went(TEA, MIRA)));
    assert!(d.a.dirty.empty() && d.a.modview.is_none());
    d.a.act(Act::Mod(Do::Toggle));
    d.paint();
    d.on(Ev::Watched(News::Went(ROCKS, MIRA)));
    assert_eq!(d.a.mod_words(), "");
    d.on(Ev::Watched(News::Went(TEA, MIRA)));
    assert_eq!(d.a.mod_words(), "u2 left");
    // Only its own column is drawn again.
    assert_eq!(d.a.dirty, d.a.area_right);
    // Letters are for someone only once they were chosen there. Moving the pointer
    // doesn't change that, but going back to the text does.
    let text = |d: &mut Desk, s: &str| d.a.typed(s);
    text(&mut d, "b");
    assert!(d.a.popup.is_none());
    d.a.act(Act::Mod(Do::Show(MIRA, 0)));
    d.paint();
    d.a.pointer(5, 5);
    text(&mut d, "b");
    assert!(matches!(d.a.popup, Some(Popup::Case(_))));
    d.a.act(Act::Close);
    d.a.act(Act::Editor(0, 0));
    text(&mut d, "b");
    assert!(d.a.popup.is_none());
    assert_eq!(d.a.ed_string().len(), 2);
    // The members take its place again.
    d.a.act(Act::People);
    assert!(d.a.modview.is_none() && !d.a.cfg.mod_view && d.a.cfg.people);
    // Where nothing can be moderated it doesn't open.
    d.open(QUARTZ, 990..1001);
    d.a.act(Act::Mod(Do::Toggle));
    assert!(d.a.modview.is_none() && !d.a.cfg.mod_view);
}

#[test]
fn how_a_channel_was_is_kept_only_while_it_is_closed() {
    use crate::judge::Do;
    let mut d = desk();
    let up = |d: &mut Desk, allow: u64, deny: u64| {
        let to = json!([{"id": "10", "type": 0, "allow": allow.to_string(), "deny": deny.to_string()}]);
        let c = json!({"id": "100", "name": "general", "guild_id": "10", "permission_overwrites": to});
        d.on(Ev::ChannelUp(Box::new(from(c))));
    };
    let send = 1 << crate::admin::SEND;
    let both = send | 1 << crate::admin::IN_THREADS;
    up(&mut d, send, 0);
    d.a.judge(Do::Shut(GENERAL));
    assert_eq!(d.a.cfg.closed.get(&GENERAL), Some(&(send, 0)));
    up(&mut d, 0, both);
    assert_eq!(d.a.cfg.closed.get(&GENERAL), Some(&(send, 0)));
    // Open again, whoever did that. The next one to close it may find it otherwise.
    up(&mut d, 0, 0);
    assert!(d.a.cfg.closed.is_empty());
    d.a.judge(Do::Shut(GENERAL));
    up(&mut d, 0, both);
    d.on(Ev::ChannelDel(GENERAL));
    assert!(d.a.cfg.closed.is_empty());
}

#[test]
fn long_text_scrolls_in_the_message_box() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.set_editor("short");
    d.paint();
    assert!(!d.a.box_scrolls());
    d.a.set_editor(&(1..=30).map(|n| format!("line {n}")).collect::<Vec<_>>().join("\n"));
    d.paint();
    let (shown, lh) = (d.a.area_box, d.a.area_ed.h / 30);
    assert_eq!(shown.h, 9 * lh);
    // The end is in view, where the cursor is. The conversation stays where it was.
    assert_eq!(d.a.area_ed.bottom(), shown.bottom());
    let at = (shown.x + shown.w / 2, shown.y + 5);
    d.a.pointer(at.0, at.1);
    d.a.wheel(5.0 * lh as f32);
    d.paint();
    assert_eq!((d.a.area_ed.bottom(), d.a.log().scroll), (shown.bottom() + 5 * lh, 0.0));
    d.paint();
    assert_eq!(d.a.area_ed.bottom(), shown.bottom() + 5 * lh, "painting alone doesn't scroll back");
    // Neither end can be passed.
    d.a.wheel(1e6);
    d.paint();
    assert_eq!(d.a.area_ed.y, shown.y);
    d.a.wheel(-1e6);
    d.paint();
    assert_eq!(d.a.area_ed.bottom(), shown.bottom());
    // A click goes to the line that is seen there, and typing brings the cursor back.
    d.a.wheel(1e6);
    d.paint();
    d.a.pointer(d.a.area_ed.x, shown.y + 2 * lh + 3);
    d.a.click(false);
    assert_eq!(cosmic_text::Edit::cursor(&d.a.ed).line, 2);
    d.a.wheel(-1e6);
    d.paint();
    d.a.typed("x");
    d.paint();
    assert_eq!(d.a.area_ed.y, shown.y - 2 * lh);
    assert!(d.a.ed_string().contains("\nxline 3\n"));
}

#[test]
fn what_is_too_long_is_counted_and_stays_in_the_box() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.d.max_message = 2000;
    for (n, left) in [(1499, None), (1500, Some(500)), (2000, Some(0)), (2293, Some(-293))] {
        d.a.set_editor(&"a".repeat(n));
        d.paint();
        assert_eq!(d.a.room_left(), left, "{n}");
    }
    d.press_key(K::Enter, false);
    assert_eq!((d.a.ed_text.len(), d.a.pending.len()), (2293, 0));
    assert_eq!(d.a.toast.as_ref().unwrap().0, "Shorten the message to 2000 characters.");
    // An emoji is two, and what goes out counts, not what is seen: a mention is longer.
    d.a.set_editor(&"\u{1f600}".repeat(1000));
    assert_eq!(d.a.room_left(), Some(0));
    d.a.set_editor(&format!("@u{MIRA}{}", "a".repeat(1600)));
    let seen = d.a.room_left().unwrap();
    d.a.picked = vec![crate::compose::Chip::new(0, format!("@u{MIRA}"), Means::User(MIRA))];
    d.a.set_editor(&format!("@u{MIRA}{}", "a".repeat(1600)));
    assert_eq!(d.a.room_left().unwrap(), seen - 1);
    d.a.picked.clear();
    d.a.set_editor(&"a".repeat(2000));
    d.press_key(K::Enter, false);
    assert_eq!((d.a.ed_text.len(), d.a.pending.len()), (0, 1));
}

#[test]
fn buttons_over_selected_text_mark_it() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.set_editor("some words");
    d.paint();
    assert!(d.a.format_at.empty());
    d.a.key(KeyIn { k: K::Char, text: "a".into(), ctrl: true, shift: false, alt: false });
    d.paint();
    let bar = d.a.format_at;
    assert!(!bar.empty() && bar.bottom() <= d.a.area_ed.y);
    let press = |d: &mut Desk, mark: &str| {
        let hit = d.a.hits.iter().rev().find(|h| matches!(h.act, Act::Wrap(m) if m == mark)).unwrap().r;
        d.a.pointer(hit.x + hit.w / 2, hit.y + hit.h / 2);
        // As the mouse does it: over messages a press counts once it is let go.
        d.a.down();
        d.a.up();
        d.paint();
    };
    press(&mut d, "||");
    press(&mut d, "**");
    assert_eq!(d.a.ed_string(), "||**some words**||");
    press(&mut d, "**");
    press(&mut d, "||");
    assert_eq!(d.a.ed_string(), "some words");
    for mark in ["*", "__", "~~", "`"] {
        press(&mut d, mark);
        assert_eq!(d.a.ed_string(), format!("{mark}some words{mark}"));
        press(&mut d, mark);
    }
    // It waits while the mouse still selects, and goes with what was selected.
    let r = d.a.area_ed;
    d.a.pointer(r.x + 1, r.y + 5);
    d.a.down();
    d.a.drag(r.x + 60, r.y + 5);
    d.paint();
    assert!(d.a.format_at.empty());
    d.a.up();
    d.paint();
    assert!(!d.a.format_at.empty());
    d.a.typed("x");
    d.paint();
    assert!(d.a.format_at.empty());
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
    let n = crate::notify::Notice {
        server: d.a.notice_server(),
        account: ME,
        chan: RANDOM,
        message: 989,
        read: false,
        can_reply: true,
    };
    d.a.touch.on = true;
    d.on(Ev::Notice(crate::notify::Notice { account: MIRA, ..n }));
    assert_eq!(d.a.chan, GENERAL);
    d.on(Ev::Notice(n));
    assert_eq!(d.a.chan, RANDOM);
    assert!(d.a.touch.page == crate::touch::Page::Chat);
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
    let n = crate::notify::Notice {
        server: d.a.notice_server(),
        account: ME,
        chan: RANDOM,
        message: 1001,
        read: true,
        can_reply: false,
    };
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
    let items = items.iter().find_map(|(s, a)| match a {
        Act::More(items) if s == "Notifications" => Some(items),
        _ => None,
    });
    assert!(items.unwrap().iter().any(|(_, a)| matches!(a, Act::Notify(TEA, 0, crate::notify::Change::Level(3)))));
}

#[test]
fn shortcuts_in_search_do_not_cut_or_undo_the_channel_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("keep this");
    d.a.act(Act::Search);
    d.a.typed("query");
    // Undone and redone in the field itself.
    for (key, left) in [("z", ""), ("y", "query"), ("a", "query"), ("x", "query")] {
        d.a.key(KeyIn { k: K::Char, text: key.into(), ctrl: true, shift: false, alt: false });
        assert_eq!((d.a.ed_string().as_str(), d.a.search.as_ref().unwrap().q.as_str()), ("keep this", left));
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
        items: vec![Item { means: Some(Means::User(MIRA)), ..Item::plain("@Helen", "@Helen ") }],
        ..Default::default()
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
    let names: Vec<_> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(names, ["@ann", "@anny", "@mary_ann", "@joanna"]);
    d.press_key(K::Down, false);
    d.press_key(K::Down, false);
    d.on(joined(7, "anna"));
    let list = d.a.comp.as_ref().unwrap();
    assert_eq!(list.items[list.sel].label, "@mary_ann");
    d.press_key(K::PgDn, false);
    let list = d.a.comp.as_ref().unwrap();
    assert_eq!(list.items[list.sel].label, "@joanna");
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
    assert_eq!(d.a.comp.as_ref().unwrap().items[0].label, "#gen");
    d.a.clear_editor();
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().stickers = from(json!([
        {"id": 31, "name": "wave_back"}, {"id": 32, "name": "wave"}
    ]));
    d.a.d.prefs.stickers = vec![31];
    d.a.typed("/sticker wave");
    assert_eq!(d.a.comp.as_ref().unwrap().items[0].emoji.as_ref().unwrap().id, 32);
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
    let n = crate::notify::Notice {
        server: d.a.notice_server(),
        account: ME,
        chan: RANDOM,
        message: 1001,
        read: false,
        can_reply: true,
    };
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
    let n = crate::notify::Notice {
        server: d.a.notice_server(),
        account: ME,
        chan: RANDOM,
        message: 984,
        read: false,
        can_reply: true,
    };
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

#[test]
fn the_picker_field_selects_like_a_text_box_and_leaves_the_arrows_to_the_grid() {
    let mut d = desk();
    d.a.popup = Some(Popup::Picker { tab: Tab::Emoji, q: String::new(), react: None, scroll: 0.0 });
    d.paint();
    d.a.typed("cat memes");
    d.paint();
    let ctrl = |t: &str| KeyIn { k: K::Char, text: t.into(), ctrl: true, shift: false, alt: false };
    let q = |d: &Desk| match &d.a.popup {
        Some(Popup::Picker { q, .. }) => q.clone(),
        _ => panic!("the picker is gone"),
    };
    let r = d.a.line.r;
    let mid = r.y + r.h / 2;
    // Two presses take a word, three all of it.
    d.a.mouse = (r.x + d.a.px(16.0), mid);
    for said in ["selected \"\"", "selected \"cat\"", "selected \"cat memes\""] {
        d.a.down();
        d.a.up();
        d.paint();
        assert!(d.a.line_words().ends_with(said), "{}", d.a.line_words());
    }
    d.a.typed("dog");
    d.paint();
    assert_eq!(q(&d), "dog");
    // By dragging from one end to beyond the other.
    d.a.mouse = (r.x + d.a.px(10.0), mid);
    d.a.clicked = None;
    d.a.down();
    d.a.mouse = (r.right() + 50, mid + 90);
    d.a.pull();
    d.a.up();
    d.paint();
    assert_eq!(d.a.line_words(), "\"dog\" at 3, selected \"dog\"");
    d.press_key(K::Left, false);
    d.a.typed("a ");
    d.paint();
    assert_eq!(q(&d), "a dog");
    d.a.key(ctrl("a"));
    d.a.pasted("one\ntwo");
    d.paint();
    assert_eq!((q(&d), d.a.line_words()), ("one two".into(), "\"one two\" at 7, selected \"\"".into()));
    d.a.key(ctrl("a"));
    d.a.key(ctrl("x"));
    d.paint();
    assert_eq!(q(&d), "");
    // With nothing to its right, the arrow goes on to the results.
    d.a.typed("a");
    d.paint();
    assert!(!d.a.line_key(&KeyIn { k: K::Right, text: String::new(), ctrl: false, shift: false, alt: false }));
}

#[test]
fn a_long_search_scrolls_with_its_cursor_and_a_window_on_top_has_its_own() {
    let mut d = desk();
    d.a.popup = Some(Popup::Picker { tab: Tab::Emoji, q: "many words ".repeat(20), react: None, scroll: 0.0 });
    d.paint();
    let whole = d.px.clone();
    d.press_key(K::Home, false);
    assert!(d.a.line_words().contains("at 0,") && d.px != whole);
    d.press_key(K::End, false);
    assert!(d.a.line_words().contains("at 220,") && d.px == whole);
    // A place the pointer is over, not one that was there before it scrolled.
    d.a.mouse = (d.a.line.r.x + d.a.px(12.0), d.a.line.r.y + 5);
    d.a.down();
    d.a.up();
    d.paint();
    let at: usize = d.a.line_words().split(" at ").nth(1).unwrap().split(',').next().unwrap().parse().unwrap();
    assert!((100..220).contains(&at), "{at}");
    d.a.over(Popup::Menu { x: 9, y: 9, items: vec![("Copy".into(), Act::Close)] });
    d.paint();
    assert_eq!(d.a.line_words(), "no field");
}

#[test]
fn another_server_shows_at_once_and_catches_up() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    d.open(QUARTZ, 990..1001);
    d.a.open(GENERAL);
    // All of it is there, and is asked for again.
    assert_eq!(d.ids(), (951..1001).collect::<Vec<_>>());
    assert!(d.a.log().loading);
    // One comes while that is on its way. The newest of before was deleted meanwhile.
    d.said(1002, GENERAL, MIRA);
    d.page(At::Newest, 950..1000);
    assert_eq!(d.ids(), (950..1000).chain([1002]).collect::<Vec<_>>());
    // In the same server nothing was missed.
    d.open(RANDOM, 990..1001);
    d.a.open(GENERAL);
    assert!(!d.a.log().loading);
}

#[test]
fn an_answer_from_before_leaving_a_server_is_dropped() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.open(QUARTZ, 990..1001);
    d.a.open(GENERAL);
    let request = d.a.log().want.unwrap();
    d.a.open(QUARTZ);
    let late = vec![msg(5, GENERAL, MIRA)];
    d.on(Ev::Messages { request, channel: GENERAL, at: At::Newest, res: Ok(late) });
    d.a.open(GENERAL);
    assert_eq!(d.ids(), (990..1001).collect::<Vec<_>>());
    assert!(d.a.log().loading);
}

#[test]
fn a_new_session_keeps_the_place_but_not_for_another_account() {
    let mut d = desk();
    d.open(GENERAL, 901..1001);
    d.a.log().scroll = 320.0;
    d.paint();
    let (id, y, _) = d.a.log().anchor.unwrap();
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert_eq!((d.a.chan, d.ids().len()), (GENERAL, 100));
    d.page(At::Return(id, y), 911..1001);
    d.paint();
    assert_eq!(d.a.log().anchor.map(|a| (a.0, a.1)), Some((id, y)));

    let mut other = ready();
    other["user"]["id"] = "9".into();
    d.on(Ev::Ready(Box::new(from(other))));
    assert!(d.a.logs.values().all(|l| l.msgs.is_empty()));
}

#[test]
fn few_messages_stay_of_what_is_not_open() {
    let mut d = desk();
    d.open(GENERAL, 801..1001);
    d.a.open(RANDOM);
    assert_eq!(d.a.logs[&GENERAL].msgs.len(), 50);
    assert!(d.a.logs[&GENERAL].more);
    for i in 0..60 {
        let log = Log { msgs: (1..=100).map(|m| msg(m, GENERAL, MIRA)).collect(), used: i, ..Default::default() };
        d.a.logs.insert(5000 + i, log);
    }
    d.a.spare_logs();
    assert!(d.a.logs.len() <= 20 && d.a.logs.contains_key(&RANDOM) && d.a.logs.contains_key(&5059));
}

#[test]
fn a_search_shows_what_it_found_last_time_until_the_answer_comes() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let find = |d: &mut Desk| {
        d.a.search = Some(Search { q: "tea".into(), ..Default::default() });
        d.a.find(None);
    };
    let answer = |d: &mut Desk, ids: &[Id]| {
        let key = d.a.search.as_ref().unwrap().key.clone();
        let messages = ids.iter().map(|i| msg(*i, GENERAL, MIRA)).collect();
        let total = ids.len() as u32;
        d.on(Ev::Found { key, page: 1, res: Ok(Box::new(Found { messages, total, ..Default::default() })) });
    };
    let hits = |d: &Desk| d.a.search.as_ref().unwrap().hits.iter().map(|m| m.id).collect::<Vec<_>>();
    find(&mut d);
    assert!(hits(&d).is_empty());
    answer(&mut d, &[995, 994, 993]);
    d.a.act(Act::CloseSearch);
    // It isn't open, and still a deleted message doesn't come back.
    d.on(Ev::Delete { channel: GENERAL, ids: vec![994] });
    find(&mut d);
    assert_eq!(hits(&d), [995, 993]);
    assert!(d.a.search.as_ref().unwrap().busy);
    d.paint();
    answer(&mut d, &[998, 995]);
    assert_eq!(hits(&d), [998, 995]);
    d.paint();
    // The same words elsewhere are another search.
    d.open(QUARTZ, 990..1001);
    find(&mut d);
    assert!(hits(&d).is_empty());
}

#[test]
fn a_profile_looked_at_a_moment_ago_is_not_asked_for_again() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let known = |d: &Desk| matches!(&d.a.popup, Some(Popup::Profile(s)) if s.data.is_some());
    d.a.act(Act::Profile(MIRA));
    assert!(!known(&d));
    let p = Profile { user: User { id: MIRA, username: "mira".into(), ..Default::default() }, ..Default::default() };
    d.on(Ev::Profile { user: MIRA, guild: TEA, res: Ok(Box::new(p.clone())) });
    d.a.act(Act::Close);
    d.a.act(Act::Profile(MIRA));
    assert!(known(&d));
    d.a.act(Act::Close);
    d.on(Ev::UserUp(Box::new(p.user)));
    d.a.act(Act::Profile(MIRA));
    assert!(!known(&d));
}

#[test]
fn a_forum_is_still_there_after_another_channel() {
    let mut d = desk();
    d.a.open(FORUM);
    d.a.forum.as_mut().unwrap().q = "typed".into();
    d.a.open(GENERAL);
    assert!(d.a.forum.is_none() && d.a.forums.len() == 1);
    d.a.open(FORUM);
    let f = d.a.forum.as_ref().unwrap();
    assert!(f.id == FORUM && f.q.is_empty() && d.a.forums.is_empty());
}

/// What the open profile says about whether they are here.
fn standing(d: &Desk) -> &'static str {
    d.a.standing(d.a.sheet().unwrap()).words()
}

fn here(d: &mut Desk, user: Id, status: &str) {
    d.on(Ev::Here(Box::new(from(json!({"user": {"id": user.to_string()}, "status": status})))));
}

fn profile_came(d: &mut Desk, guild: Id, profile: Value) {
    d.on(Ev::Profile { user: MIRA, guild, res: Ok(Box::new(from(profile))) });
}

/// Makes everything asked so far as old as an answer may take.
fn no_answer(d: &mut Desk) {
    d.a.told.wait_over();
}

#[test]
fn a_profile_asks_whether_someone_is_here_and_follows_it() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.subs();
    d.a.act(Act::Profile(MIRA));
    assert_eq!(d.subs(), [json!({"10": {"members": ["2"]}})]);
    assert_eq!(standing(&d), "Checking status\u{2026}");
    for (status, words) in [("online", "Online"), ("idle", "Away"), ("dnd", "Do not disturb"), ("offline", "Offline")] {
        here(&mut d, MIRA, status);
        assert!(!d.a.dirty.empty(), "it is drawn again");
        assert_eq!(standing(&d), words);
        d.paint();
    }
    // Fluxer doesn't repeat what it told, so it is remembered and not asked again.
    here(&mut d, MIRA, "dnd");
    d.a.act(Act::Close);
    d.a.act(Act::FullProfile(MIRA));
    // Painting asks for the member list, which is something else.
    assert!(d.subs().iter().all(|s| s["10"].get("members").is_none()));
    assert_eq!(standing(&d), "Do not disturb");
}

#[test]
fn silence_means_offline_only_for_someone_in_the_server() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Profile(MIRA));
    no_answer(&mut d);
    // Whether they are still in the server isn't known yet.
    assert_eq!(standing(&d), "Checking status\u{2026}");
    profile_came(&mut d, TEA, json!({"user": {"id": "2"}, "guild_member": {"user": {"id": "2"}}}));
    assert_eq!(standing(&d), "Offline");

    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Profile(MIRA));
    no_answer(&mut d);
    profile_came(&mut d, TEA, json!({"user": {"id": "2"}}));
    assert_eq!(standing(&d), "Status unknown");
}

#[test]
fn a_profile_ends_its_wait_by_itself() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Profile(MIRA));
    profile_came(&mut d, TEA, json!({"user": {"id": "2"}, "guild_member": {"user": {"id": "2"}}}));
    d.paint();
    assert_eq!(standing(&d), "Checking status\u{2026}");
    assert!(d.a.minute.unwrap() <= Instant::now() + Duration::from_secs(3));
}

#[test]
fn a_wait_that_ends_while_something_else_is_drawn_still_shows() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Profile(MIRA));
    profile_came(&mut d, TEA, json!({"user": {"id": "2"}, "guild_member": {"user": {"id": "2"}}}));
    d.paint();
    no_answer(&mut d);
    d.a.minute = Some(Instant::now());
    let (w, h) = d.a.size;
    let mut buf = vec![0; (w * h) as usize];
    d.a.dirty = Rect::default();
    d.a.paint(&mut Canvas { buf: &mut buf, w, clip: Rect::new(0, 0, 4, 4) });
    assert_eq!(d.a.dirty, Rect::new(0, 0, w, h));
}

#[test]
fn outside_a_server_a_common_one_tells() {
    let mut d = desk();
    d.a.chan = 0;
    d.subs();
    d.a.act(Act::Profile(MIRA));
    assert!(d.subs().is_empty());
    assert_eq!(standing(&d), "Checking status\u{2026}");
    profile_came(&mut d, 0, json!({"user": {"id": "2"}, "mutual_guilds": [{"id": "77"}, {"id": "20"}]}));
    assert_eq!(d.subs(), [json!({"20": {"members": ["2"]}})]);
    here(&mut d, MIRA, "online");
    assert_eq!(standing(&d), "Online");

    let mut d = desk();
    d.a.chan = 0;
    d.a.act(Act::Profile(MIRA));
    profile_came(&mut d, 0, json!({"user": {"id": "2"}}));
    assert_eq!(standing(&d), "Status unknown");
}

#[test]
fn the_status_of_a_profile_survives_a_dead_line() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Profile(MIRA));
    here(&mut d, MIRA, "online");
    d.on(Ev::Offline(Some("connection lost".into())));
    assert_eq!(standing(&d), "Status unknown");
    d.subs();
    d.on(Ev::Resumed);
    assert_eq!(standing(&d), "Online");
    assert!(d.subs().contains(&json!({"10": {"members": ["2"]}})));
    // A new session forgets everything, and so does what was known.
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert_ne!(d.a.sheet().map(|s| d.a.standing(s).words()), Some("Online"));
}

#[test]
fn friends_and_oneself_need_no_question() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": MIRA, "type": 1})))));
    d.subs();
    d.a.act(Act::Profile(MIRA));
    assert_eq!(standing(&d), "Offline");
    here(&mut d, MIRA, "idle");
    assert_eq!(standing(&d), "Away");
    d.a.act(Act::Profile(ME));
    for (status, words) in [("online", "Online"), ("invisible", "Invisible")] {
        d.a.d.set.status = status.into();
        assert_eq!(standing(&d), words);
    }
    assert!(d.subs().is_empty());
}

/// Makes this account the owner of a server, who may do everything there.
fn own(d: &mut Desk, guild: Id) {
    d.a.d.guilds.iter_mut().find(|g| g.id == guild).unwrap().owner = ME;
}

fn words(d: &Desk) -> Vec<String> {
    let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!("no menu is open") };
    items.iter().map(|i| i.0.clone()).collect()
}

#[test]
fn what_is_open_beside_the_chat_closes_with_its_server() {
    use crate::modview::Do;
    let mut d = desk();
    own(&mut d, TEA);
    own(&mut d, ROCKS);
    let both = |d: &mut Desk| {
        d.open(GENERAL, 990..1001);
        if !d.a.cfg.mod_view {
            d.a.act(Act::Mod(Do::Toggle));
        }
        d.a.search = Some(Search::default());
        d.paint();
    };
    let there = |d: &Desk| (d.a.search.is_some(), d.a.cfg.mod_view);
    both(&mut d);
    d.a.open(RANDOM);
    assert_eq!(there(&d), (true, true), "another channel of the same server closed them");
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert_eq!(there(&d), (true, true), "a new session closed them");
    own(&mut d, TEA);
    both(&mut d);
    d.a.act(Act::Inbox(crate::inbox::Do::Open));
    d.a.act(Act::View(Place::Guild(ROCKS)));
    assert_eq!((d.a.chan, there(&d)), (QUARTZ, (false, false)));
    assert!(d.a.popup.is_none() && d.a.under.is_none());
    d.paint();
    // Also where there is no channel to open.
    d.a.d.channels.retain(|_, c| c.guild_id != ROCKS);
    both(&mut d);
    d.a.act(Act::View(Place::Guild(ROCKS)));
    assert_eq!(there(&d), (false, false));
}

#[test]
fn the_menu_of_a_person_is_about_the_server_they_were_seen_in() {
    let mut d = desk();
    own(&mut d, ROCKS);
    d.a.d.guilds.iter_mut().find(|g| g.id == ROCKS).unwrap().members.insert(MIRA, Default::default());
    d.open(GENERAL, 990..1001);
    let nick = |d: &Desk, g: Id| d.a.person_items(MIRA, g).into_iter().find(|i| i.0 == "Change nickname");
    assert!(nick(&d, TEA).is_none(), "nothing is allowed in the open server");
    let Some((_, Act::Ask(a))) = nick(&d, ROCKS) else { panic!() };
    assert!(a.title.ends_with("in Rocks"), "{}", a.title);
    // The mod view only knows the open server.
    let modview = |d: &Desk| d.a.person_items(MIRA, ROCKS).iter().any(|i| i.0 == "Open in the mod view");
    assert!(!modview(&d));
    d.open(QUARTZ, 990..1001);
    assert!(modview(&d));
}

#[test]
fn nothing_is_read_while_only_what_was_kept_shows() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.said(1001, GENERAL, MIRA);
    d.a.focused = true;
    d.a.log().old = Some(1000);
    d.a.ack_at = Some(Instant::now());
    d.a.tick();
    assert!(d.a.d.unread(GENERAL), "what may be missing was marked as read");
    d.a.log().old = None;
    d.a.ack_at = Some(Instant::now());
    d.a.tick();
    assert!(!d.a.d.unread(GENERAL));
}

#[test]
fn a_hidden_message_is_not_offered_to_a_translator() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let offered = |d: &mut Desk| {
        d.a.act(Act::MsgMenu(1000));
        let v = words(d).iter().any(|s| s == "Open in Google Translate");
        d.a.act(Act::Close);
        v
    };
    assert!(offered(&mut d));
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": "2", "type": 2})))));
    assert!(!offered(&mut d));
    d.a.revealed.insert(1000);
    assert!(offered(&mut d));
}

#[test]
fn an_emoji_in_a_reaction_only_reacts() {
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    let emoji = Emoji { id: 77, name: "leaf".into(), animated: false };
    d.a.log().msgs[0].reactions = vec![Reaction { emoji, count: 2, me: false }];
    d.a.all();
    d.paint();
    let r = d.a.hits.iter().find(|h| matches!(h.act, Act::React(1000, _))).unwrap().r;
    for x in (r.x + 1..r.right() - 1).step_by(3) {
        let top = d.a.hits.iter().rev().find(|h| h.r.contains(x, r.y + r.h / 2)).unwrap();
        assert!(matches!(top.act, Act::React(1000, _)), "at {x}");
    }
}

/// The inbox with one mention and one unread message of another server.
fn inbox_desk() -> Desk {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.act(Act::Inbox(crate::inbox::Do::Open));
    let i = d.a.inbox().unwrap();
    i.hits = vec![msg(999, QUARTZ, MIRA)];
    i.previews.insert(QUARTZ, vec![msg(999, QUARTZ, MIRA), msg(1000, QUARTZ, MIRA)]);
    d
}

#[test]
fn the_inbox_follows_edits_and_deletions() {
    let mut d = inbox_desk();
    let ids = |d: &mut Desk| {
        let i = d.a.inbox().unwrap();
        let of = |v: &[Message]| v.iter().map(|m| m.id).collect::<Vec<_>>();
        (of(&i.hits), of(&i.previews[&QUARTZ]))
    };
    let edit = json!({"id": "999", "channel_id": "200", "content": "other words"});
    d.on(Ev::Update(Box::new(from(edit))));
    assert_eq!(d.a.inbox().unwrap().messages().filter(|m| m.content == "other words").count(), 2);
    // A mention that is taken off the list is still an unread message.
    d.on(Ev::MentionGone(999));
    assert_eq!(ids(&mut d), (vec![], vec![999, 1000]));
    d.on(Ev::Delete { channel: QUARTZ, ids: vec![999] });
    assert_eq!(ids(&mut d), (vec![], vec![1000]));
}

#[test]
fn a_listed_message_of_an_unknown_channel_is_not_put_in_the_wrong_server() {
    let mut d = desk();
    own(&mut d, TEA);
    d.open(GENERAL, 990..1001);
    // Threads nobody told about: one says its server, the other doesn't.
    let (told, untold) = (8, 9);
    let lost = |id: Id, guild: Id, author: Id| Message { guild_id: guild, ..msg(id, 900 + id, author) };
    let both = || vec![lost(1, ROCKS, told), lost(2, 0, untold)];
    // The server in the menu of the name, and in the one of the message.
    let homes = |d: &mut Desk, id: Id, who: Id| {
        d.a.all();
        d.paint();
        let name = d.a.hits.iter().find_map(|h| match h.alt {
            Some(Act::PersonMenu(u, g)) if u == who => Some(g),
            _ => None,
        });
        d.a.act(Act::Found(crate::view::found::Do::Menu(id)));
        let Some(Popup::Menu { items, .. }) = &d.a.popup else { panic!("no menu is open") };
        let entry = items.iter().find_map(|i| match i.1 {
            Act::PersonMenu(_, g) => Some(g),
            _ => None,
        });
        d.a.act(Act::Close);
        (name, entry)
    };
    d.a.act(Act::Inbox(crate::inbox::Do::Open));
    d.a.act(Act::Inbox(crate::inbox::Do::Tab(true)));
    d.a.inbox().unwrap().hits = both();
    assert_eq!(homes(&mut d, 1, told), (Some(ROCKS), Some(ROCKS)));
    assert_eq!(homes(&mut d, 2, untold), (Some(0), Some(0)));
    assert!(d.a.deed_items(0, untold).is_empty());
    // What was searched for is from the open server.
    d.a.act(Act::Close);
    d.a.search = Some(Search { hits: both(), ..Default::default() });
    assert_eq!(homes(&mut d, 2, untold), (Some(TEA), Some(TEA)));
}

#[test]
fn reacting_from_the_inbox_goes_back_to_it() {
    let mut d = inbox_desk();
    d.a.act(Act::Picker(Tab::Emoji, Some(999)));
    assert!(matches!(d.a.popup, Some(Popup::Picker { react: Some(999), .. })));
    assert!(d.a.inbox().is_some(), "nobody knows any more where the message is");
    d.paint();
    d.a.act(Act::Close);
    assert!(matches!(d.a.popup, Some(Popup::Inbox(_))));
}

#[test]
fn previews_that_fail_can_be_asked_for_again() {
    let mut d = inbox_desk();
    d.a.act(Act::Inbox(crate::inbox::Do::Tab(false)));
    let length = d.a.inbox().unwrap().length;
    d.on(Ev::Previews(Err(vec![QUARTZ])));
    assert!(d.a.inbox().unwrap().lost);
    d.a.act(Act::Inbox(crate::inbox::Do::More));
    let i = d.a.inbox().unwrap();
    assert!(!i.lost && i.length == length);
}

#[test]
fn the_list_of_who_reacted_is_whole_and_stays_right() {
    let mut d = desk();
    d.open(GENERAL, 1000..1001);
    let heart = Emoji { name: "♥".into(), ..Default::default() };
    d.a.log().msgs[0].reactions = vec![Reaction { emoji: heart.clone(), count: 2, me: false }];
    let user = |id: Id, name: &str| User { id, username: name.into(), ..Default::default() };
    let came =
        |all: bool, users: Vec<User>| Ev::Reactors { all, message: 1000, emoji: heart.clone(), users: Some(users) };
    d.a.act(Act::Express(crate::express::Do::Who(1000, heart.clone())));
    d.on(came(true, vec![user(MIRA, "mira"), user(7, "seven")]));
    // The first few, for the tip at the pointer, don't replace everyone.
    d.on(came(false, vec![user(MIRA, "mira")]));
    let shows = |d: &mut Desk, s: &str| {
        d.a.all();
        d.paint();
        d.a.hits.iter().any(|h| matches!(h.act, Act::FullProfile(u) if u.to_string() == s))
    };
    assert!(shows(&mut d, "2") && shows(&mut d, "7"));
    let ev = |u: Id| {
        from(json!({"user_id": u.to_string(), "channel_id": "100", "message_id": "1000", "emoji": {"name": "♥"}}))
    };
    d.on(Ev::Reaction { ev: ev(7), add: false });
    assert!(shows(&mut d, "2") && !shows(&mut d, "7"));
    d.on(Ev::Reaction { ev: ev(7), add: true });
    assert!(shows(&mut d, "7"));
}

#[test]
fn many_reactions_leave_room_for_who_used_them() {
    let mut d = desk();
    d.a.resize(360, 560, 1.0);
    d.open(GENERAL, 1000..1001);
    let named = |n: u64| Emoji { id: 500 + n, name: format!("a_rather_long_name_{n}"), animated: false };
    d.a.log().msgs[0].reactions = (0..20).map(|n| Reaction { emoji: named(n), count: 1, me: false }).collect();
    d.a.act(Act::Express(crate::express::Do::Who(1000, named(0))));
    let users = Some(vec![User { id: MIRA, username: "mira".into(), ..Default::default() }]);
    d.on(Ev::Reactors { all: true, message: 1000, emoji: named(0), users });
    d.paint();
    let row = d.a.hits.iter().rev().find(|h| matches!(h.act, Act::FullProfile(MIRA))).unwrap().r;
    assert!(row.h > 20 && row.bottom() < 560);
}

#[test]
fn publishing_and_clearing_are_only_offered_where_they_work() {
    let mut d = desk();
    own(&mut d, TEA);
    d.a.d.channels.get_mut(&GENERAL).unwrap().kind = 5;
    d.open(GENERAL, 990..1001);
    let has = |d: &mut Desk, s: &str| {
        d.a.act(Act::MsgMenu(1000));
        let v = words(d).iter().any(|w| w == s);
        d.a.act(Act::Close);
        v
    };
    assert!(has(&mut d, "Publish"));
    d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap().announcements_off = true;
    assert!(!has(&mut d, "Publish"));
    let m = d.a.log().msgs[0].clone();
    assert!(d.a.clears_reactions(&m));
    let c = d.a.d.channels.get_mut(&GENERAL).unwrap();
    (c.kind, c.thread_metadata) = (11, Some(from(json!({"archived": true}))));
    assert!(!d.a.clears_reactions(&m));
}

#[test]
fn many_empty_lines_leave_no_hole_above_show_more() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(1001, GENERAL, ME);
    m.content = format!("before{}- item", "\n".repeat(120));
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    let more = d.a.hits.iter().find(|h| matches!(h.act, Act::ShowMore(1001))).unwrap().r;
    let text = d.a.find_text("before").unwrap();
    assert!(more.y - text.bottom() < 40, "{} below the text", more.y - text.bottom());
}

#[test]
fn a_post_shows_nothing_of_a_deleted_or_blocked_first_message() {
    let mut d = desk();
    let post = json!({"id": "150", "name": "why", "type": 11, "parent_id": "102", "guild_id": "10",
        "last_message_id": "150", "thread_metadata": {"archived": false}});
    d.on(Ev::ChannelUp(Box::new(from(post))));
    d.a.open(FORUM);
    let shows = |d: &mut Desk, blocked: bool, gone: bool| {
        d.on(Ev::Bond(MIRA, blocked.then(|| from(json!({"id": "2", "type": 2})))));
        d.a.took_posts(vec![Message { id: 150, ..msg(150, 150, MIRA) }]);
        if gone {
            d.on(Ev::Delete { channel: 150, ids: vec![150] });
        }
        d.a.all();
        d.paint();
        d.a.shows_post(150)
    };
    assert!(shows(&mut d, false, false));
    assert!(!shows(&mut d, true, false));
    assert!(!shows(&mut d, false, true));
}

/// The settings of the first server, which is ours, with a change to a role that isn't saved.
fn settings_with_a_change(page: crate::admin::Page) -> Desk {
    use crate::admin::desk::Of;
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let g = d.a.d.guilds.iter_mut().find(|g| g.id == TEA).unwrap();
    g.owner = ME;
    g.roles.insert(50, Role { id: 50, name: "Helpers".into(), ..Default::default() });
    g.roles.insert(51, Role { id: 51, name: "Guides".into(), ..Default::default() });
    d.a.admin(TEA, page);
    d.a.desk_set(Of::Role(50), "name", json!("Hosts"));
    assert!(unsaved(&d));
    d
}

fn unsaved(d: &Desk) -> bool {
    use crate::admin::desk::Of;
    d.a.window_ref().is_some_and(|a| a.desk.has(Of::Role(50), "name"))
}

#[test]
fn no_shortcut_throws_unsaved_settings_away() {
    use crate::keys::Cmd;
    let mut d = settings_with_a_change(crate::admin::Page::Roles);
    d.open_trail();
    for cmd in [
        Cmd::Saved,
        Cmd::Emoji,
        Cmd::Gifs,
        Cmd::Inbox,
        Cmd::Search,
        Cmd::Find,
        Cmd::Settings,
        Cmd::Themes,
        Cmd::Shortcuts,
        Cmd::People,
        Cmd::Mods,
        Cmd::Back,
        Cmd::Forward,
    ] {
        d.a.run_command(cmd);
        assert!(unsaved(&d), "{cmd:?} lost them");
    }
    for act in [Act::Message(MIRA), Act::Mod(crate::modview::Do::Show(MIRA, 0))] {
        let name = format!("{act:?}");
        d.a.act(act);
        assert!(unsaved(&d), "{name} lost them");
    }
}

#[test]
fn a_deleted_channel_takes_only_its_own_changes_along() {
    use crate::admin::{desk::Of, Page};
    let mut d = settings_with_a_change(Page::Channel(RANDOM));
    d.a.desk_set(Of::Channel(RANDOM), "name", json!("other"));
    d.on(Ev::ChannelDel(RANDOM));
    assert!(unsaved(&d));
    let a = d.a.window_ref().unwrap();
    assert!(a.page == Page::Channels && !a.desk.changed(Of::Channel(RANDOM)));
    // With nothing to lose the window closes, as before.
    let mut d = desk();
    d.a.admin(TEA, Page::Channel(RANDOM));
    d.on(Ev::ChannelDel(RANDOM));
    assert!(d.a.window_ref().is_none());
}

#[test]
fn rules_go_with_their_role_and_when_they_were_replaced() {
    use crate::admin::desk::{News, Of};
    let mut d = settings_with_a_change(crate::admin::Page::Roles);
    for chan in [GENERAL, RANDOM] {
        for who in [50, 51] {
            d.a.desk_set(Of::Channel(chan), &format!("rule:{who}"), json!({"type": 0, "allow": "1024", "deny": "0"}));
        }
    }
    let has = |d: &Desk, chan, who| d.a.window_ref().unwrap().desk.has(Of::Channel(chan), &format!("rule:{who}"));
    d.on(Ev::Desk(TEA, Box::new(News::Ruled(GENERAL, 51))));
    assert!(!has(&d, GENERAL, 51) && has(&d, RANDOM, 51) && has(&d, GENERAL, 50));
    d.on(Ev::RoleDel { guild: TEA, role: 50 });
    assert!(!has(&d, GENERAL, 50) && !has(&d, RANDOM, 50) && has(&d, RANDOM, 51));
}

#[test]
fn a_failed_save_is_told_after_the_settings_were_closed() {
    use crate::admin::desk::News;
    let mut d = desk();
    d.on(Ev::Desk(TEA, Box::new(News::Saved(vec![], None))));
    assert!(d.a.toast.is_none());
    d.on(Ev::Desk(TEA, Box::new(News::Saved(vec![], Some("No room.".into())))));
    assert_eq!(d.a.toast.as_ref().unwrap().0, "Not everything was saved: No room.");
}

#[test]
fn an_empty_field_brings_nothing_back_from_another() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let ctrl = |a: &mut App, key: &str| {
        a.key(KeyIn { k: K::Char, text: key.into(), ctrl: true, shift: false, alt: false });
    };
    let back = |a: &mut App| a.key(KeyIn { k: K::Back, text: String::new(), ctrl: false, shift: false, alt: false });
    // Notes about two people, which are editors.
    let note = |a: &App| a.note_words();
    d.a.act(Act::EditNote(MIRA));
    d.a.typed("secret");
    ctrl(&mut d.a, "a");
    back(&mut d.a);
    assert_eq!(note(&d.a), "");
    d.a.act(Act::Close);
    d.a.act(Act::EditNote(ME));
    ctrl(&mut d.a, "z");
    assert_eq!(note(&d.a), "");
    // In the same one it comes back, also after something was pasted.
    d.a.typed("one ");
    d.a.pasted("two");
    ctrl(&mut d.a, "z");
    assert_eq!(note(&d.a), "one ");
    ctrl(&mut d.a, "z");
    assert_eq!(note(&d.a), "");
    d.a.act(Act::Close);
    // Search and the switcher, which are lines.
    d.a.act(Act::Search);
    d.a.typed("secret");
    ctrl(&mut d.a, "a");
    back(&mut d.a);
    d.a.act(Act::Switcher);
    ctrl(&mut d.a, "z");
    assert!(matches!(&d.a.popup, Some(Popup::Switcher { q, .. }) if q.is_empty()));
    d.a.act(Act::Close);
    // The same question about two things, and the same place on two pages.
    let ask = |path: &str| {
        let r = crate::admin::req("POST", path.into(), Value::Null, "");
        let Act::Ask(a) = crate::admin::ask("Name".into(), "", "", "name", r) else { panic!() };
        Popup::Ask(*a)
    };
    d.a.popup = Some(ask("/one"));
    d.a.typed("secret");
    ctrl(&mut d.a, "a");
    back(&mut d.a);
    d.a.popup = Some(ask("/two"));
    ctrl(&mut d.a, "z");
    assert!(matches!(&d.a.popup, Some(Popup::Ask(a)) if a.q.is_empty()));
}

#[test]
fn a_filter_that_was_clicked_can_be_undone() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.typed("a draft");
    d.a.key(KeyIn { k: K::Left, text: String::new(), ctrl: false, shift: false, alt: false });
    d.a.act(Act::Search);
    d.a.act(Act::SearchTool(crate::find::Tool::Add("from:")));
    assert_eq!(d.a.search.as_ref().unwrap().q, "from:");
    d.a.key(KeyIn { k: K::Char, text: "z".into(), ctrl: true, shift: false, alt: false });
    assert_eq!(d.a.search.as_ref().unwrap().q, "");
}

#[test]
fn a_closed_strip_is_of_one_account_and_of_one_pause() {
    let mut d = desk();
    d.a.cfg.shut = ["invites:10", "mfa:10", "notice:7"].map(String::from).into();
    let mut paused = ready();
    paused["guilds"][0]["properties"]["features"] = json!(["INVITES_DISABLED"]);
    d.on(Ev::Ready(Box::new(from(paused))));
    assert!(d.a.cfg.shut.contains("invites:10") && !d.a.cfg.shut.contains("mfa:10"));
    // Invites were enabled again while nyxr was closed.
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert_eq!(d.a.cfg.shut, ["notice:7"].map(String::from).into());
    d.a.cfg.settle(Default::default());
    assert!(d.a.cfg.shut.is_empty());
}

#[test]
fn phone_reply_and_back_leave_the_channel_in_place() {
    use crate::touch::Page;
    use winit::event::TouchPhase::*;
    let mut d = desk();
    d.a.touch.on = true;
    d.a.touch.page = Page::Chat;
    d.a.resize(411, 820, 1.);
    d.open(GENERAL, 951..1001);
    d.paint();
    let (at, id, _) = d.a.texts[d.a.texts.len() / 2];
    let y = at.y + at.h / 2;
    for phase in [Cancelled, Ended] {
        d.a.finger(Started, 1, (164, y));
        d.a.finger(Moved, 1, (260, y));
        d.a.finger(phase, 1, (260, y));
        assert_eq!(d.a.touch.page, Page::Chat);
        assert_eq!(d.a.reply.map(|r| r.id()), (phase == Ended).then_some(id));
    }
    assert!(d.a.touch.typing && d.a.step_back());
    assert!(d.a.reply.is_none());
    assert_eq!(d.a.touch.page, Page::Chat);
    d.a.finger(Started, 1, (40, y));
    d.a.finger(Moved, 1, (344, y));
    d.a.finger(Cancelled, 1, (344, y));
    assert_eq!(d.a.touch.page, Page::Chat);
    assert!(d.a.motion.slide.is_none());
    d.a.resize(910, 480, 1.);
    d.a.typed("ready");
    d.paint();
    assert!(!d.a.area_side.empty());
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::SendIt) && h.r.w >= 44 && h.r.h >= 44));
    let (net, _, _) = fake("http://127.0.0.1:1".into());
    d.a.succeed(net, Config::load());
    assert!(d.a.touch.on);
    assert!(!d.a.touch.typing);
    assert_eq!(d.a.touch.page, Page::Lists);
}

#[test]
fn picture_follows_fingers_until_release() {
    use winit::event::TouchPhase::{Cancelled, Ended, Moved, Started};
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    a.touch.on = true;
    a.resize(400, 800, 1.);
    for id in ["72", "73"] {
        let url = format!("http://127.0.0.1:1/{id}");
        a.log().msgs.last_mut().unwrap().attachments.push(from(json!({
            "id":id, "url":url, "proxy_url":url, "width":840, "height":920,
            "filename":"post.png", "content_type":"image/png"
        })));
    }
    a.popup = Some(Popup::Zoom(Zoom { attachment: 72, w: 840, h: 920, ..Default::default() }));
    let zoom = |a: &App| match &a.popup {
        Some(Popup::Zoom(z)) => z.clone(),
        _ => panic!("closed"),
    };
    let mid = (200, 400);
    a.hits.push(Hit { r: zoom(a).rect(a.size, a.scale), act: Act::Grab, alt: None });
    for expected in [0., 2.5] {
        a.finger(Started, 1, mid);
        a.finger(Ended, 1, mid);
        assert_eq!(zoom(a).k, expected);
    }
    a.finger(Started, 1, (150, 400));
    a.finger(Started, 2, (250, 400));
    a.finger(Moved, 2, (300, 400));
    assert!(zoom(a).k > 3.);
    a.finger(Ended, 1, (150, 400));
    let was = zoom(a).off;
    a.finger(Moved, 2, (240, 400));
    assert!(zoom(a).off.0 < was.0);
    a.finger(Ended, 2, (240, 400));
    a.zoom_by(0., mid);
    a.finger(Started, 1, mid);
    a.finger(Moved, 1, (40, 400));
    assert_eq!(zoom(a).off.0, -160.);
    a.finger(Ended, 1, (40, 400));
    assert_eq!(zoom(a).attachment, 73);
    for phase in [Cancelled, Ended] {
        a.finger(Started, 1, mid);
        a.finger(Moved, 1, (200, 530));
        assert_eq!(zoom(a).off.1, 130.);
        a.finger(phase, 1, (200, 530));
        assert_eq!(a.popup.is_none(), phase == Ended);
    }
}

#[test]
fn english_in_a_translated_channel_is_not_sent_out() {
    let mut d = desk();
    let said = ["I don't think that's right", "lol", "can you mute him please?"];
    d.open(GENERAL, 990..993);
    let chan = d.a.chan;
    for (m, s) in d.a.logs.get_mut(&chan).unwrap().msgs.iter_mut().zip(said) {
        m.content = s.into();
    }
    d.a.lay.clear();
    d.a.cfg.translate_channels.insert(chan);
    d.paint();
    for id in 990..993 {
        assert!(!d.a.translations.has(id), "{id} stays here");
    }
    // By hand it can still be asked for.
    let m = d.a.logs[&chan].msgs[0].clone();
    assert!(matches!(d.a.translate_here_item(&m), Some((_, Act::Translate(990)))));
}

#[test]
fn only_the_open_channel_is_translated() {
    let mut d = desk();
    d.open(RANDOM, 890..893);
    d.a.cfg.translate_channels.insert(RANDOM);
    d.open(GENERAL, 990..993);
    d.paint();
    let mut m = msg(893, RANDOM, MIRA);
    m.content = "ich komme heute später".into();
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    assert!(d.a.logs[&RANDOM].msgs.iter().any(|m| m.id == 893), "it came in");
    for id in (890..894).chain(990..993) {
        assert!(!d.a.translations.has(id), "{id} isn't asked about");
    }
    // Nor is the open one while the window can't be seen.
    d.a.cfg.translate_channels.insert(GENERAL);
    d.a.video_hidden(true);
    let mut m = msg(993, GENERAL, MIRA);
    m.content = "ich komme heute später".into();
    d.on(Ev::Create(Box::new(m)));
    d.paint();
    assert!(!d.a.translations.has(993));
    d.a.video_hidden(false);
    d.a.log().old = Some(993);
    d.paint();
    assert!(!d.a.translations.has(993), "a parked log is still catching up");
    d.a.log().old = None;
    d.a.all();
    d.paint();
    assert!(d.a.translations.has(993));
}

#[test]
fn a_refused_translation_is_asked_for_again() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let chan = d.a.chan;
    let m = d.a.logs[&chan].msgs.iter().find(|m| m.id == 995).unwrap().clone();
    let no = || Err(crate::translate::REFUSED.to_string());
    // In a translated channel it's as if it was never asked for.
    d.a.cfg.translate_channels.insert(chan);
    let first = d.a.translations.wait_for(995, true);
    d.on(Ev::Translated(Some(995), first, no()));
    assert!(!d.a.translations.has(995));
    // Asked for by hand it says so, and waits again when it's over.
    let next = d.a.translations.wait_for(995, false);
    d.on(Ev::Translated(Some(995), next, no()));
    assert!(d.a.translations.failed(995));
    assert!(matches!(d.a.translate_here_item(&m), Some((_, Act::Untranslate(995)))));
}

#[test]
fn a_quiet_failure_can_retry_and_has_no_translation_to_hide() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    a.cfg.translate_channels.insert(GENERAL);
    let m = a.logs.get_mut(&GENERAL).unwrap().msgs.iter_mut().find(|m| m.id == 995).unwrap();
    m.content = "ich komme heute später".into();
    let m = m.clone();
    let first = a.translations.wait_for(m.id, true);
    a.translated(Some(m.id), first, Err("The translation queue is busy. Try again.".into()));
    assert!(a.translations.failed(m.id));
    let due = a.translation_wake().unwrap();
    let now = std::time::Instant::now();
    assert!(due > now);
    a.translate_quietly(&m, now);
    assert!(a.translations.failed(m.id));
    assert!(matches!(a.translate_here_item(&m), Some((_, Act::Translate(995)))));
    a.translate_again(due);
    a.translate_quietly(&m, due);
    assert!(!a.translations.failed(m.id));
    a.translate(m.id);
    assert!(matches!(a.translate_here_item(&m), Some((label, Act::Untranslate(995))) if label == "Cancel translation"));

    let next = a.translations.wait_for(m.id, true);
    a.translated(Some(m.id), next, Ok(("already English".into(), "en".into())));
    assert!(a.translate_here_item(&m).is_none());
}

#[test]
fn a_translation_retry_waits_until_the_chat_is_in_use() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let a = &mut d.a;
    let refused = a.translations.wait_for(995, false);
    a.translated(Some(995), refused, Err(crate::translate::REFUSED.into()));
    let due = std::time::Instant::now();
    a.translations.again = Some(due);
    for (hidden, focused, offline) in [(true, true, false), (false, false, false), (false, true, true)] {
        a.voice.hidden = hidden;
        a.focused = focused;
        a.offline = offline.then(|| "Disconnected".into());
        assert_eq!(a.translation_wake(), None);
        a.tick();
        assert_eq!(a.translations.again, Some(due));
        assert!(a.translations.failed(995));
    }
    a.offline = None;
    assert_eq!(a.translation_wake(), Some(due));
    a.tick();
    assert_eq!(a.translations.again, None);
    assert!(a.translations.has(995) && !a.translations.failed(995));
}

#[test]
fn what_is_hidden_is_not_offered_to_be_translated() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let chan = d.a.chan;
    let mut m = d.a.logs[&chan].msgs.iter().find(|m| m.id == 995).unwrap().clone();
    m.content = "ich komme heute später".into();
    assert!(d.a.translate_here_item(&m).is_some());
    d.a.cfg.display.translate = false;
    d.a.cfg.translate_channels.insert(chan);
    assert!(d.a.translate_here_item(&m).is_none());
    assert!(!d.a.auto_translated(chan));
    // An edit takes the translation of what it said before with it.
    d.a.translations.wait_for(995, false);
    d.on(Ev::Update(Box::new(from(json!({"id": "995", "channel_id": chan.to_string(), "content": "something else"})))));
    assert!(!d.a.translations.has(995));
}

#[test]
fn translating_a_draft_puts_it_in_and_undo_brings_it_back() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.set_editor("hello there");
    d.a.edited();
    d.a.set_draft_language(Some("ja".into()));
    let ticket = d.a.draft_ticket();
    d.on(Ev::Translated(None, ticket, Ok(("こんにちは".into(), "en".into()))));
    assert_eq!(d.a.ed_text, "こんにちは");
    d.a.undo_text(false);
    assert_eq!(d.a.ed_text, "hello there");
    d.a.translate_draft();
    let old = d.a.draft_ticket();
    d.a.typed("!");
    d.a.undo_text(false);
    d.on(Ev::Translated(None, old, Ok(("bonjour".into(), "en".into()))));
    assert_eq!(d.a.ed_text, "hello there");
}

#[test]
fn a_draft_takes_the_language_of_the_answered_message_or_the_channel() {
    let mut d = desk();
    d.open(GENERAL, 0..0);
    let said = ["ich komme heute später", "alguien juega hoy", "I swear this game is so laggy today"];
    for (i, s) in (990..).zip(said) {
        let mut m = msg(i, GENERAL, MIRA);
        m.content = s.into();
        d.on(Ev::Create(Box::new(m)));
    }
    // Before translating anything, only English can be recognised locally.
    assert_eq!(d.a.draft_hint().as_deref(), Some("en"));
    d.a.act(Act::Reply(990));
    assert_eq!(d.a.draft_hint(), None);
    for (id, from) in [(990, "de"), (991, "es")] {
        let ticket = d.a.translations.wait_for(id, false);
        d.on(Ev::Translated(Some(id), ticket, Ok(("words".into(), from.into()))));
    }
    assert_eq!(d.a.draft_hint().as_deref(), Some("de"));
    d.a.reply = None;
    assert_eq!(d.a.draft_hint().as_deref(), Some("es"));
}

#[test]
fn a_mention_survives_the_translation_of_a_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.put_chip(0, "@Mira", crate::compose::Means::User(MIRA));
    d.a.ed.insert_string("hello", None);
    d.a.edited();
    d.a.set_draft_language(Some("es".into()));
    d.on(Ev::Translated(None, d.a.draft_ticket(), Ok(("hola \u{e000}".into(), "en".into()))));
    let chip = d.a.picked.first().unwrap();
    assert_eq!((chip.at, &chip.means), (5, &crate::compose::Means::User(MIRA)));
}

#[test]
fn hiding_translate_stops_the_channel_until_asked_again() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    assert!(d.a.cfg.display.translate);
    assert!(!d.a.auto_translated(GENERAL));
    d.a.cfg.translate_channels.insert(GENERAL);
    d.a.translations.wait_for(995, true);
    d.a.chat_change(crate::view::display::Change::Translate);
    assert!(!d.a.translations.has(995));
    assert!(d.a.translate_here_item(&d.a.logs[&GENERAL].msgs[5]).is_none());
    d.a.act(Act::TranslateChannel(GENERAL));
    d.a.chat_change(crate::view::display::Change::Translate);
    assert!(!d.a.auto_translated(GENERAL));
}

#[test]
fn an_answer_belongs_to_one_request_even_after_an_edit() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let old = d.a.translations.wait_for(995, false);
    d.on(Ev::Update(Box::new(from(json!({"id":"995","channel_id":"100","content":"otra vez"})))));
    let current = d.a.translations.wait_for(995, false);
    d.on(Ev::Translated(Some(995), old, Ok(("old".into(), "ja".into()))));
    assert_eq!(d.a.translations.detected(995), None);
    d.on(Ev::Translated(Some(995), current, Ok(("again".into(), "es".into()))));
    assert_eq!(d.a.translations.detected(995), Some("es"));
    d.on(Ev::Delete { channel: GENERAL, ids: vec![995] });
    assert!(!d.a.translations.has(995));
}

#[test]
fn a_translation_stops_when_its_message_is_hidden_or_left() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let first = d.a.translations.wait_for(995, true);
    d.a.video_hidden(true);
    assert_eq!(first.strong_count(), 0);
    d.a.video_hidden(false);
    let next = d.a.translations.wait_for(995, false);
    d.on(Ev::Bond(MIRA, Some(from(json!({"id": "2", "type": 2})))));
    assert_eq!(next.strong_count(), 0);
    d.on(Ev::Bond(MIRA, None));
    let last = d.a.translations.wait_for(995, false);
    d.a.set_editor("a draft");
    d.a.set_draft_language(Some("es".into()));
    let draft = d.a.draft_ticket();
    d.open(RANDOM, 990..1001);
    assert_eq!(last.strong_count(), 0);
    assert_eq!(draft.strong_count(), 0);
    assert!(!d.a.translations.has(995));
}

#[test]
fn the_translator_only_gets_words() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let mut m = msg(995, GENERAL, MIRA);
    m.content = "hola <@3322> <:leaf:4242> ||secret <@11>|| `password` https://example.org/key 😀".into();
    let words = d.a.translatable(&m).unwrap();
    assert_eq!(words.query.split_whitespace().filter(|s| s.is_ascii()).collect::<Vec<_>>(), ["hola"]);
    let reply = words.query.replace("hola", "hello");
    let (shown, _) = words.restore(&reply).unwrap();
    assert!(shown.contains("hello <@3322> <:leaf:4242>"));
    assert!(shown.contains("`password`") && shown.ends_with('😀'));
    assert!(!shown.contains("secret"));
    m.content = "||secret|| <@123> <:leaf:567> https://example.org/key".into();
    assert!(d.a.translatable(&m).is_none());
    m.content = "é".repeat(crate::translate::LIMIT + 1);
    assert!(d.a.translatable(&m).is_none());
}

#[test]
fn a_draft_keeps_typed_emoji_names() {
    let mut d = desk();
    let original = "hola :smile: :wave::skin-tone-4: :not_an_emoji:";
    d.a.set_editor(original);
    let words = crate::translate::Words::draft(&d.a).unwrap();
    assert_eq!(words.query, "hola \u{e000} \u{e001} :not_an_emoji:");
    let reply = words.query.replace("hola", "hello");
    assert_eq!(words.restore(&reply).unwrap().0, original.replace("hola", "hello"));
}

#[test]
fn a_translation_cannot_drop_or_duplicate_part_of_a_draft() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    let original = "héllo ||secret|| `code` <@123> 😀";
    d.a.set_editor(original);
    let words = crate::translate::Words::draft(&d.a).unwrap();
    assert!(!words.query.contains("secret") && !words.query.contains("code") && !words.query.contains("123"));
    let reply = words.query.replace("héllo", "こんにちは");
    assert_eq!(words.restore(&reply).unwrap().0, original.replace("héllo", "こんにちは"));
    for bad in ["missing", "extra \u{e000}\u{e000}"] {
        d.a.set_draft_language(Some("es".into()));
        d.on(Ev::Translated(None, d.a.draft_ticket(), Ok((bad.into(), "en".into()))));
        assert_eq!(d.a.ed_text, original);
    }
}

#[test]
fn translating_a_dm_takes_a_separate_choice() {
    let mut d = desk();
    d.a.d.channels.insert(300, from(json!({"id":"300","type":1,"recipients":[{"id":"2","username":"u2"}]})));
    d.open(300, 990..1001);
    d.a.log().msgs[10].content = "buenos días".into();
    d.paint();
    assert!(!d.a.translations.has(1000));
    d.a.act(Act::TranslateChannel(300));
    assert!(words(&d).iter().any(|s| s.contains("DMs") && s.contains("Google")));
    assert!(!d.a.auto_translated(300));
    d.a.act(Act::StartTranslating(300));
    d.paint();
    assert!(d.a.translations.has(1000));
    d.a.act(Act::TranslateChannel(300));
    assert!(!d.a.translations.has(1000));
    assert!(!d.a.auto_translated(300));
}

#[test]
fn a_phone_has_translation_in_the_message_menu_and_room_to_send() {
    use winit::event::TouchPhase::*;
    let mut d = desk();
    d.a.touch.on = true;
    d.a.touch.page = crate::touch::Page::Chat;
    d.a.resize(360, 760, 1.);
    d.open(GENERAL, 970..1001);
    d.paint();
    let (r, id, _) = d.a.texts[d.a.texts.len() / 2];
    let at = (r.x + 2, r.y + r.h / 2);
    d.a.finger(Started, 1, at);
    d.a.finger_tick(Instant::now() + Duration::from_secs(2));
    d.a.finger(Ended, 1, at);
    assert!(matches!(&d.a.popup, Some(Popup::Menu { items, .. })
        if items.iter().any(|i| matches!(i.1, Act::Translate(m) if m == id))));
    d.a.act(Act::Close);
    d.a.typed("ready");
    for width in [320, 411] {
        d.a.resize(width, 760, 1.);
        d.paint();
        let send = d.a.hits.iter().find(|h| matches!(h.act, Act::SendIt)).unwrap().r;
        let tr = d.a.hits.iter().find(|h| matches!(h.act, Act::TranslateDraft)).unwrap();
        assert!(tr.r.w >= 44 && tr.r.h >= 44 && tr.r.intersect(&send).empty());
        assert!(tr.r.x >= d.a.area_ed.right());
        assert!(matches!(tr.alt, Some(Act::DraftLangMenu)));
        assert!(d.a.hits.iter().any(|h| matches!(&h.act, Act::More(items)
            if items.iter().any(|i| matches!(i.1, Act::TranslateMenu)))));
    }
}

#[test]
fn a_translation_keeps_the_reader_and_the_hovered_button_in_place() {
    let mut d = desk();
    d.open(GENERAL, 910..1001);
    d.a.log().scroll = 330.;
    d.paint();
    let (top, y, _) = d.a.log().anchor.unwrap();
    let area = d.a.area_msgs;
    d.a.pointer(area.x + 120, area.y + area.h / 2);
    d.paint();
    let (id, button) =
        d.a.hits
            .iter()
            .find_map(|h| match h.act {
                Act::Translate(id) => Some((id, h.r)),
                _ => None,
            })
            .unwrap();
    let at = (button.x + button.w / 2, button.y + button.h / 2);
    d.a.pointer(at.0, at.1);
    let ticket = d.a.translations.wait_for(id, false);
    d.on(Ev::Translated(Some(id), ticket, Ok(("another line".into(), "de".into()))));
    d.paint();
    assert_eq!(d.a.log().anchor.map(|a| (a.0, a.1)), Some((top, y)));
    assert!(matches!(d.a.hit(at.0, at.1).map(|h| &h.act), Some(Act::Untranslate(m)) if *m == id));
}
