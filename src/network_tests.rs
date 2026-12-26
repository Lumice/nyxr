//! Events that reach the window in a different order on a poor connection.
use super::*;

#[test]
fn http_delivery_survives_a_dead_gateway_and_a_late_echo() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.on(Ev::Offline(Some("lost".into())));
    d.a.post(json!({"content":"words 1002"}), vec![], "words 1002".into());
    let nonce = d.a.pending[0].nonce.clone();
    let mut m = msg(1002, GENERAL, ME);
    m.nonce = json!(nonce);
    d.on(Ev::Sent { nonce, res: Ok(Box::new(m.clone())) });
    assert!(d.a.pending.is_empty());
    assert_eq!(d.ids().last(), Some(&1002));

    // The edit also gets through over HTTP alone.
    d.a.begin_edit(1002, "edited", vec![]);
    d.a.send();
    let nonce = d.a.pending[0].nonce.clone();
    let mut edit = m.clone();
    edit.content = "edited".into();
    d.on(Ev::Sent { nonce, res: Ok(Box::new(edit)) });
    assert_eq!(d.a.log().msgs.last().unwrap().content, "edited");

    // The replay fills in an older message, then echoes our original send.
    d.said(1001, GENERAL, MIRA);
    d.said(1003, GENERAL, ME);
    d.on(Ev::Create(Box::new(m)));
    d.on(Ev::Resumed);
    assert_eq!(d.ids(), (990..1004).collect::<Vec<_>>());
    assert_eq!(d.a.d.read_to(GENERAL), 1003);
    assert_eq!(d.a.log().msgs[12].content, "edited");
}

#[test]
fn lost_edit_reply_is_confirmed_by_the_gateway() {
    let mut d = desk();
    d.open(GENERAL, 990..1000);
    d.said(1000, GENERAL, ME);
    d.a.begin_edit(1000, "fixed", vec![]);
    d.a.send();
    let nonce = d.a.pending[0].nonce.clone();
    d.on(Ev::Sent { nonce, res: Err("lost".into()) });
    assert!(d.a.pending[0].error.is_some());
    d.on(Ev::Update(Box::new(from(json!({"id":"1000","channel_id":"100","content":"fixed"})))));
    assert!(d.a.pending.is_empty());
}

#[test]
fn typing_stops_on_disconnect() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.on(Ev::Typing { channel: GENERAL, guild: TEA, user: MIRA, member: None });
    assert_eq!(d.a.typing.len(), 1);
    d.on(Ev::Offline(Some("lost".into())));
    assert!(d.a.typing.is_empty());
}

#[test]
fn old_history_cannot_replace_the_new_sessions_page() {
    let mut d = desk();
    d.a.open(GENERAL);
    let request = d.a.log().want.unwrap();
    d.on(Ev::Ready(Box::new(from(ready()))));
    d.on(Ev::Messages { request, channel: GENERAL, at: At::Newest, res: Ok(vec![msg(1, GENERAL, ME)]) });
    assert!(d.a.log().loading && d.ids().is_empty());
    d.page(At::Newest, 951..1001);
    assert_eq!(d.ids().len(), 50);
}

#[test]
fn a_failed_older_page_can_be_retried_without_reopening_the_channel() {
    let mut d = desk();
    d.open(GENERAL, 951..1001);
    let at = At::Before(951);
    d.a.load(at);
    let request = d.a.log().want.unwrap();
    d.on(Ev::Messages { request, channel: GENERAL, at, res: Err("lost".into()) });
    d.paint();
    assert!(d.a.hits.iter().any(|h| matches!(h.act, Act::RetryHistory)));
    d.a.act(Act::RetryHistory);
    assert!(d.a.log().loading);
    d.page(at, 901..952);
    assert_eq!(d.ids(), (901..1001).collect::<Vec<_>>());
}

#[test]
fn a_failed_read_mark_returns_only_if_nothing_newer_replaced_it() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.mark_unread(999);
    assert_eq!(d.a.d.read_to(GENERAL), 998);
    let fail = || Ev::ReadFailed { channel: GENERAL, to: (998, 0), was: Some((1000, 0)), manual: true };
    d.on(fail());
    assert_eq!(d.a.d.read_to(GENERAL), 1000);
    assert_eq!(d.a.kept, 0);
    assert_eq!(d.a.log().mark, 1000);
    d.a.mark_unread(999);
    d.a.mark_unread(996);
    d.on(fail());
    assert_eq!(d.a.d.read_to(GENERAL), 995);
}

#[test]
fn switching_accounts_after_revocation_leaves_no_outgoing_messages() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.post(json!({"content":"mine"}), vec![], "mine".into());
    d.a.set_editor("another");
    d.a.edits = Some(d.a.form_for(from(json!({"user": {"id": "1", "global_name": "Account A"}}))));
    d.a.devices = Some(Ok(vec![]));
    d.a.favs.push(from(json!({"id": "77", "kind": "gif"})));
    d.a.fav_next = Some("cursor".into());
    d.a.invites.insert("code".into(), crate::join::Info::Loading);
    d.a.revealed.insert(999);
    d.a.cool.insert(GENERAL, Instant::now() + Duration::from_secs(30));
    d.a.counted = Some((TEA, Instant::now()));
    d.a.status_at = Some(Instant::now() + Duration::from_secs(60));
    d.a.drafts_written = "{\"user\":1}".into();
    d.a.popup = Some(Popup::Inbox(Default::default()));
    d.a.under = Some(Box::new(Popup::Topic { scroll: 0.0 }));

    d.on(Ev::LoggedOut);
    assert!(d.a.popup.is_none() && d.a.under.is_none() && d.a.status_at.is_none());

    // Even if a popup survived into READY, a different account starts clean.
    d.a.popup = Some(Popup::Inbox(Default::default()));
    let mut next = ready();
    next["user"]["id"] = json!("2");
    next["guilds"] = json!([{"id": "30", "properties": {"name": "Other"}, "channels": [{"id": "300", "name": "hi"}]}]);
    d.on(Ev::Ready(Box::new(from(next))));
    assert!(d.a.pending.is_empty() && d.a.ed_string().is_empty());
    assert!(d.a.popup.is_none() && d.a.under.is_none());
    assert!(d.a.edits.is_none() && d.a.devices.is_none());
    assert!(d.a.favs.is_empty() && d.a.fav_next.is_none());
    assert_eq!((d.a.chan, d.a.cfg.last, d.a.place), (0, 0, Place::Dms));
    assert!(d.a.cfg.been.is_empty() && d.a.trail.is_empty());
    assert!(d.a.cool.is_empty() && d.a.invites.is_empty() && d.a.revealed.is_empty());
    assert!(d.a.counted.is_none() && d.a.drafts_written.is_empty());
}

#[test]
fn logout_forgets_saved_draft_cache_and_status_timer() {
    let mut d = desk();
    d.a.drafts_written = "{\"user\":1}".into();
    d.a.status_at = Some(Instant::now() + Duration::from_secs(60));
    d.a.act(Act::Logout);
    assert!(d.a.drafts_written.is_empty() && d.a.status_at.is_none());
}

#[test]
fn a_new_session_replaces_voice_states_and_members() {
    let mut d = desk();
    let mut state = ready();
    state["guilds"][0]["voice_states"] = json!([{"connection_id":"c","channel_id":"100","user_id":"2"}]);
    state["guilds"][0]["members"] = json!([{"user":{"id":"2","username":"mira"},"nick":"old"}]);
    d.on(Ev::Ready(Box::new(from(state.clone()))));
    assert_eq!(d.a.d.voices.len(), 1);
    state["guilds"][0]["voice_states"] = json!([]);
    state["guilds"][0]["members"][0]["nick"] = json!("new");
    d.on(Ev::Ready(Box::new(from(state))));
    assert!(d.a.d.voices.is_empty());
    assert_eq!(d.a.d.user_name(MIRA, TEA), "new");
}

#[test]
fn signing_in_again_leaves_nothing_waiting_for_the_old_session() {
    let mut d = desk();
    d.open(GENERAL, 990..1001);
    d.a.post(json!({"content":"mine"}), vec![], "mine".into());
    d.a.grid_busy = true;
    d.on(Ev::LoggedOut);
    d.on(Ev::Ready(Box::new(from(ready()))));
    assert_eq!(d.a.pending.len(), 1);
    assert!(d.a.pending[0].error.is_some() && !d.a.grid_busy);
}
