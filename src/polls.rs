//! Polls: what a poll message holds, how its votes are counted and drawn, who
//! voted, and the form that makes one.

use crate::app::{edit_key, press_text, Act, App, Edited, KeyIn, Popup, Sz, K};
use crate::canvas::{with_alpha, Canvas, Rect};
use crate::model::*;
use crate::net::{enc, Ev};
use crate::text::{self, Run, Span, BOLD};
use crate::view::{Face, Lay, Part, Pk};
use cosmic_text::{Action, Attrs, Buffer, Edit, Editor, Family, Metrics, Shaping, Wrap};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// The kind of the message that announces a result.
pub const RESULT: u8 = 46;
const SEND_POLLS: u8 = 49;
const SEE_VOTES: u8 = 56;
const EXTERNAL_EMOJI: u8 = 18;
const ANSWERS: usize = 10;
const QUESTION_LEN: usize = 300;
const ANSWER_LEN: usize = 55;
const LENGTHS: [(u32, &str); 6] =
    [(1, "1 hour"), (4, "4 hours"), (8, "8 hours"), (24, "1 day"), (72, "3 days"), (168, "1 week")];
/// Times Fluxer is asked again before waiting for it to speak up.
const TRIES: u8 = 6;

#[derive(Clone, Default, Debug)]
pub struct Answer {
    pub id: Id,
    pub text: String,
    pub emoji: Option<Emoji>,
    pub count: u32,
}

#[derive(Clone, Default, Debug, Deserialize)]
#[serde(from = "Wire")]
pub struct Poll {
    pub question: String,
    answers: Vec<Answer>,
    /// When voting ends, in seconds since 1970.
    ends: i64,
    multi: bool,
    anonymous: bool,
    mods_see: bool,
    /// When people see the counts: 0 always, 1 after voting, 2 at the end.
    shows: u8,
    /// Fluxer keeps the counts to itself.
    hidden: bool,
    total: u32,
    mine: Vec<Id>,
    /// Counted for the last time.
    done: bool,
    /// The copy said which answers are the viewer's.
    told: bool,
    st: State,
}

/// What this client is doing with a poll.
#[derive(Clone, Default, Debug)]
struct State {
    /// Ticked and not sent yet.
    chosen: Vec<Id>,
    /// Looking at the results before voting.
    peek: bool,
    /// Votes on their way.
    busy: u8,
    serial: u32,
    /// Events that will only repeat what is counted already, by answer. Events
    /// that don't name one are under 0. Positive for votes added.
    owed: Vec<(Id, i32)>,
    /// The counts may be off.
    stale: bool,
    /// Own votes as heard while one was on its way.
    later: Option<Vec<Id>>,
    fetching: bool,
    tries: u8,
    next: Option<Instant>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Wire {
    #[serde(deserialize_with = "nul")]
    question: Media,
    #[serde(deserialize_with = "nul")]
    answers: Vec<WireAnswer>,
    expiry: Option<String>,
    #[serde(deserialize_with = "nul")]
    allow_multiselect: bool,
    #[serde(deserialize_with = "nul")]
    anonymous_voting: bool,
    #[serde(deserialize_with = "nul")]
    moderators_see_votes: bool,
    #[serde(deserialize_with = "oid")]
    results_visibility: u64,
    results: Option<Results>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Media {
    #[serde(deserialize_with = "nul")]
    text: String,
    emoji: Option<Emoji>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct WireAnswer {
    #[serde(deserialize_with = "oid")]
    answer_id: Id,
    #[serde(deserialize_with = "nul")]
    poll_media: Media,
}

/// A number that may come as a string.
#[derive(Deserialize, Default, Clone, Copy)]
struct Num(#[serde(deserialize_with = "oid")] u64);

#[derive(Deserialize, Default)]
#[serde(default)]
struct Results {
    #[serde(deserialize_with = "nul")]
    is_finalized: bool,
    #[serde(deserialize_with = "nul")]
    total_votes: Num,
    answer_counts: Option<Vec<Count>>,
    me_answer_ids: Option<Vec<Num>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Count {
    #[serde(deserialize_with = "nul")]
    id: Num,
    #[serde(deserialize_with = "nul")]
    count: Num,
    me_voted: Option<bool>,
}

impl From<Wire> for Poll {
    fn from(w: Wire) -> Poll {
        let shows = w.results_visibility.min(2) as u8;
        let mut p = Poll {
            question: w.question.text,
            answers: w
                .answers
                .into_iter()
                .map(|a| Answer {
                    id: a.answer_id,
                    text: a.poll_media.text,
                    emoji: a.poll_media.emoji.filter(|e| !e.name.is_empty()),
                    count: 0,
                })
                .collect(),
            // Rounded up, so that Fluxer has closed it when this client has.
            ends: w.expiry.as_deref().and_then(iso_secs).map_or(0, |t| t + 1),
            multi: w.allow_multiselect,
            anonymous: w.anonymous_voting,
            mods_see: w.moderators_see_votes,
            shows,
            // Without any results, only an open tally can be taken as empty.
            hidden: shows != 0,
            ..Default::default()
        };
        let Some(r) = w.results else { return p };
        p.done = r.is_finalized;
        p.total = r.total_votes.0 as u32;
        p.hidden = r.answer_counts.is_none();
        if let Some(ids) = r.me_answer_ids {
            (p.told, p.mine) = (true, ids.into_iter().map(|n| n.0).collect());
        }
        for c in r.answer_counts.unwrap_or_default() {
            if let Some(a) = p.answers.iter_mut().find(|a| a.id == c.id.0) {
                a.count = c.count.0 as u32;
            }
            if let Some(mine) = c.me_voted {
                p.told = true;
                if mine && !p.mine.contains(&c.id.0) {
                    p.mine.push(c.id.0);
                }
            }
        }
        p
    }
}

fn add(n: u32, by: i32) -> u32 {
    n.saturating_add_signed(by)
}

/// How many of `sum` votes `n` are, in whole percent.
fn share(n: u32, sum: u32) -> u32 {
    if sum == 0 {
        return 0;
    }
    ((u64::from(n) * 200 + u64::from(sum)) / (2 * u64::from(sum))) as u32
}

fn votes(n: u32) -> String {
    if n == 1 {
        "1 vote".into()
    } else {
        format!("{n} votes")
    }
}

/// What to say about the time left, and in how many ms that stops being right.
fn time_left(ms: i64) -> (String, Option<i64>) {
    const MIN: i64 = 60_000;
    let (unit, name) = match ms {
        ..=0 => return ("Poll closed".into(), None),
        1..MIN => return ("Less than a minute left".into(), Some(ms)),
        m if m < 60 * MIN => (MIN, "minute"),
        m if m < 24 * 60 * MIN => (60 * MIN, "hour"),
        _ => (24 * 60 * MIN, "day"),
    };
    let n = ms / unit;
    let s = if n == 1 { "" } else { "s" };
    (format!("{n} {name}{s} left"), Some(ms - n * unit + 1))
}

impl Poll {
    fn ended(&self, now: i64) -> bool {
        self.done || self.ends != 0 && self.ends <= now
    }

    /// Whether Fluxer lets this viewer see the counts.
    fn visible(&self, now: i64) -> bool {
        self.ended(now) || self.shows == 0 || self.shows == 1 && !self.mine.is_empty()
    }

    /// Whether counts and shares are drawn.
    fn bars(&self, now: i64) -> bool {
        self.visible(now) && !self.hidden && (self.ended(now) || !self.mine.is_empty() || self.st.peek)
    }

    fn count(&self, answer: Id) -> u32 {
        self.answers.iter().find(|a| a.id == answer).map_or(0, |a| a.count)
    }

    fn tally(&mut self, answer: Id, by: i32) {
        if let Some(a) = self.answers.iter_mut().find(|a| a.id == answer) {
            a.count = add(a.count, by);
        }
    }

    fn owe(&mut self, key: Id, by: i32) {
        match self.st.owed.iter_mut().find(|o| o.0 == key) {
            Some(o) => o.1 += by,
            None => self.st.owed.push((key, by)),
        }
        self.st.owed.retain(|o| o.1 != 0);
    }

    /// Takes an event off what is owed, if it was expected.
    fn expected(&mut self, key: Id, sign: i32) -> bool {
        let due = self.st.owed.iter().any(|o| o.0 == key && o.1.signum() == sign);
        if due {
            self.owe(key, -sign);
        }
        due
    }

    /// Forgets counts this viewer may no longer see.
    fn hide(&mut self, now: i64) {
        if !self.visible(now) {
            self.hidden = true;
            self.answers.iter_mut().for_each(|a| a.count = 0);
        }
    }

    /// Shows the own vote at once. The events that will repeat it are noted.
    fn cast(&mut self, to: Vec<Id>, now: i64) {
        let from = std::mem::replace(&mut self.mine, to.clone());
        let gone: Vec<Id> = from.iter().copied().filter(|a| !to.contains(a)).collect();
        let new: Vec<Id> = to.iter().copied().filter(|a| !from.contains(a)).collect();
        for (ids, by) in [(gone, -1), (new, 1)] {
            for a in ids {
                if !self.hidden {
                    self.tally(a, by);
                }
                self.total = add(self.total, by);
                // Only results shown to everyone name the answer in events,
                // and only public ones name who it was.
                if self.shows != 0 {
                    self.owe(0, by);
                } else if self.anonymous {
                    self.owe(a, by);
                }
            }
        }
        self.hide(now);
    }

    /// A vote added or taken back, as the gateway tells it. `user` and
    /// `answer` are 0 when Fluxer doesn't say. True if something changed.
    fn heard(&mut self, me: Id, user: Id, answer: Id, added: bool, now: i64) -> bool {
        let sign = if added { 1 } else { -1 };
        if self.done {
            return false;
        }
        if answer == 0 {
            if self.expected(0, sign) {
                return false;
            }
            self.total = add(self.total, sign);
            // The counts on screen can't follow without knowing the answer.
            self.st.stale |= !self.hidden;
            return true;
        }
        if user == me && me != 0 {
            if self.mine.contains(&answer) == added {
                return false;
            }
            // Voted from somewhere else.
            if added {
                self.mine.push(answer);
            } else {
                self.mine.retain(|a| *a != answer);
            }
        } else if user == 0 && self.expected(answer, sign) {
            return false;
        }
        if !self.hidden {
            self.tally(answer, sign);
        }
        self.total = add(self.total, sign);
        self.hide(now);
        true
    }

    /// Fluxer says which answers are the viewer's, without changing counts.
    fn mine_are(&mut self, ids: Vec<Id>, now: i64) {
        if self.st.busy > 0 {
            self.st.later = Some(ids);
            return;
        }
        self.mine = ids;
        self.st.tries = 0;
        self.hide(now);
    }

    /// Takes over what a newer copy of the poll says.
    pub fn merge(&mut self, new: Poll) {
        self.ends = match (self.ends, new.ends) {
            (0, n) => n,
            (o, 0) => o,
            (o, n) => o.min(n),
        };
        self.done |= new.done;
        if self.st.busy > 0 && !new.done {
            // It may not know the vote that is on its way.
            self.st.stale = true;
            return;
        }
        if !new.hidden {
            for a in &mut self.answers {
                a.count = new.count(a.id);
            }
            (self.total, self.hidden) = (new.total, false);
            if new.told {
                self.mine = new.mine;
            } else {
                let counted: Vec<Id> = self.answers.iter().filter(|a| a.count > 0).map(|a| a.id).collect();
                self.mine.retain(|a| counted.contains(a));
            }
        } else if new.told {
            self.answers.iter_mut().for_each(|a| a.count = 0);
            (self.total, self.hidden, self.mine) = (new.total, true, new.mine);
        } else if self.hidden {
            self.total = new.total;
        }
    }

    /// Whether Fluxer should be asked for the message again.
    fn wants(&self, now: i64) -> bool {
        let s = &self.st;
        s.busy == 0 && !s.fetching && s.tries < TRIES && (s.stale || self.hidden && self.visible(now))
    }
}

/// A short line for a message that is a poll or announces one's result.
pub fn brief(m: &Message) -> Option<String> {
    if let Some(p) = &m.poll {
        return Some(format!("Poll: {}", p.question));
    }
    (m.kind == RESULT).then(|| format!("Poll closed: {}", result_field(m, "poll_question_text")))
}

fn result_field<'a>(m: &'a Message, name: &str) -> &'a str {
    let e = m.embeds.iter().find(|e| e.kind == "poll_result");
    e.and_then(|e| e.fields.iter().find(|f| f.name == name)).map_or("", |f| &f.value)
}

/// What the gateway or a request says about polls.
pub enum News {
    /// Pairs of who and which answer, 0 where Fluxer doesn't say.
    Votes {
        channel: Id,
        message: Id,
        votes: Vec<(Id, Id)>,
        added: bool,
    },
    Mine {
        channel: Id,
        message: Id,
        ids: Vec<Id>,
    },
    Voted {
        channel: Id,
        message: Id,
        serial: u32,
        from: Vec<Id>,
        result: Result<(), (String, String)>,
    },
    Fetched {
        channel: Id,
        message: Id,
        msg: Option<Box<Message>>,
    },
    Voters {
        message: Id,
        answer: Id,
        after: Id,
        users: Option<Vec<User>>,
    },
    Made {
        channel: Id,
        result: Result<(), String>,
    },
}

impl News {
    pub fn event(name: &str, d: &str) -> Option<News> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Who {
            #[serde(deserialize_with = "oid")]
            user_id: Id,
            #[serde(deserialize_with = "oid")]
            answer_id: Id,
        }
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Heard {
            #[serde(deserialize_with = "oid")]
            channel_id: Id,
            #[serde(deserialize_with = "oid")]
            message_id: Id,
            #[serde(deserialize_with = "oid")]
            user_id: Id,
            #[serde(deserialize_with = "oid")]
            answer_id: Id,
            #[serde(deserialize_with = "nul")]
            votes: Vec<Who>,
            #[serde(deserialize_with = "ids")]
            answer_ids: Vec<Id>,
        }
        let e: Heard = serde_json::from_str(d).map_err(|e| crate::net::skip(name, &e)).ok()?;
        let (channel, message) = (e.channel_id, e.message_id);
        let added = match name {
            "MESSAGE_POLL_VOTE_ADD" | "MESSAGE_POLL_VOTE_ADD_MANY" => true,
            "MESSAGE_POLL_VOTE_REMOVE" | "MESSAGE_POLL_VOTE_REMOVE_MANY" => false,
            "MESSAGE_POLL_OWN_VOTES_UPDATE" => return Some(News::Mine { channel, message, ids: e.answer_ids }),
            _ => return None,
        };
        let votes = if name.ends_with("_MANY") {
            e.votes.iter().map(|v| (v.user_id, v.answer_id)).collect()
        } else {
            vec![(e.user_id, e.answer_id)]
        };
        Some(News::Votes { channel, message, votes, added })
    }
}

/// Why a vote was refused, in words.
fn refused(code: &str, said: &str) -> String {
    match code {
        "COMMUNICATION_DISABLED" => "You can't vote in polls while you're timed out.",
        "POLL_EXPIRED" => "This poll has ended.",
        "UNKNOWN_POLL_ANSWER" => "That answer isn't part of this poll.",
        "CANNOT_SELECT_MULTIPLE_ANSWERS" => "This poll only allows one answer.",
        "MAX_POLL_VOTES" => "That answer already has the most votes it can get.",
        "POLL_VOTE_EMAIL_VERIFICATION_REQUIRED" => "Verify your email address to vote.",
        "UNCLAIMED_ACCOUNT_CANNOT_VOTE" => "Claim your account to vote.",
        "UNKNOWN_MESSAGE" => "That poll is gone.",
        _ if said.is_empty() => "Your vote didn't go through. Try again.",
        _ => return format!("Your vote didn't go through: {said}"),
    }
    .into()
}

#[derive(Clone, Debug)]
pub enum PollAct {
    /// Ticks an answer of a message without sending anything.
    Choose(Id, Id),
    Vote(Id),
    Unvote(Id),
    Peek(Id),
    Voters(Id, Id),
    MoreVoters,
    /// The composer's + where a poll can be made.
    Plus,
    New,
    /// A field of the form: 0 is the question, then the answers.
    Field(usize),
    Add,
    Remove(usize),
    /// Chooses an emoji for an answer.
    Emoji(usize),
    NoEmoji,
    Back,
    Hours(u32),
    Multi(bool),
    Anonymous(bool),
    Shows(u8),
    Post,
    Discard,
}

#[derive(Default)]
pub struct Polls {
    /// The gateway session, so that Fluxer can tell this client apart.
    pub session: String,
    /// Polls on screen: channel and message.
    seen: Vec<(Id, Id)>,
    /// When the time left, as laid out, stops being right. In ms since 1970.
    due: HashMap<Id, i64>,
    /// Votes heard while their channel was loading.
    missed: HashSet<(Id, Id)>,
    /// Half-written polls, by channel.
    pub(crate) drafts: HashMap<Id, Draft>,
}

impl Polls {
    /// See `App::give_up`.
    pub fn give_up(&mut self) {
        self.drafts.values_mut().for_each(|d| d.sending = false);
    }
}

/// The popup: who voted, or the form for a channel.
pub enum Panel {
    Voters(Voters),
    Form(Id),
}

pub struct Voters {
    channel: Id,
    message: Id,
    answer: Id,
    users: Vec<Id>,
    more: bool,
    busy: bool,
    failed: bool,
    pub scroll: f32,
}

pub struct Draft {
    /// The question, then the answers.
    fields: Vec<Editor<'static>>,
    emoji: Vec<Option<Emoji>>,
    at: Vec<Rect>,
    pub(crate) on: usize,
    hours: u32,
    multi: bool,
    anonymous: bool,
    shows: Option<u8>,
    /// The answer an emoji is being chosen for, and the search.
    pub(crate) picking: Option<usize>,
    q: String,
    error: Option<String>,
    sending: bool,
    pub scroll: f32,
    /// The focused field has to be scrolled into sight.
    follow: bool,
}

fn typed(ed: &Editor<'static>) -> String {
    ed.with_buffer(|b| b.lines.iter().map(|l| l.text()).collect::<Vec<_>>().join("\n"))
}

/// Fluxer counts like JavaScript does.
fn length(s: &str) -> usize {
    s.encode_utf16().count()
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

impl App {
    fn poll(&self, channel: Id, message: Id) -> Option<&Poll> {
        self.logs.get(&channel)?.msgs.iter().find(|m| m.id == message)?.poll.as_deref()
    }

    fn poll_mut(&mut self, channel: Id, message: Id) -> Option<&mut Poll> {
        self.logs.get_mut(&channel)?.msgs.iter_mut().find(|m| m.id == message)?.poll.as_deref_mut()
    }

    fn redraw_poll(&mut self, message: Id) {
        self.lay.forget(message);
        self.all();
    }

    // ---- what Fluxer says ----

    pub fn poll_news(&mut self, news: News) {
        let now = crate::now();
        match news {
            News::Votes { channel, message, votes, added } => {
                self.voters_heard(message, &votes, added);
                let me = self.d.me.id;
                let mut changed = false;
                match self.poll_mut(channel, message) {
                    Some(p) => {
                        for (user, answer) in votes {
                            changed |= p.heard(me, user, answer, added, now);
                        }
                    }
                    None => {
                        if self.logs.get(&channel).is_some_and(|l| l.loading) {
                            self.polls.missed.insert((channel, message));
                        }
                    }
                }
                if changed && channel == self.chan {
                    self.redraw_poll(message);
                }
            }
            News::Mine { channel, message, ids } => {
                if let Some(p) = self.poll_mut(channel, message) {
                    p.mine_are(ids, now);
                    self.redraw_poll(message);
                }
            }
            News::Voted { channel, message, serial, from, result } => {
                let why = result.err();
                if let Some(p) = self.poll_mut(channel, message) {
                    let expired = why.as_ref().is_some_and(|w| w.0 == "POLL_EXPIRED");
                    if p.st.busy == 0 {
                        // Loaded again meanwhile, perhaps without the vote.
                        p.st.stale = true;
                    } else {
                        p.st.busy -= 1;
                        if why.is_some() {
                            if p.st.serial == serial {
                                p.cast(from, now);
                            }
                            (p.st.stale, p.st.tries) = (true, 0);
                        }
                        if p.st.busy == 0 {
                            if let Some(ids) = p.st.later.take() {
                                p.mine_are(ids, now);
                            }
                        }
                    }
                    if expired {
                        p.ends = now;
                    }
                }
                if let Some((code, said)) = why {
                    self.say(refused(&code, &said));
                }
                self.redraw_poll(message);
            }
            News::Fetched { channel, message, msg } => {
                let Some(p) = self.poll_mut(channel, message) else { return };
                p.st.fetching = false;
                match msg.and_then(|m| m.poll) {
                    Some(new) if p.st.busy == 0 => {
                        p.st.stale = false;
                        p.merge(*new);
                        if !p.hidden || !p.visible(now) {
                            p.st.tries = 0;
                        }
                    }
                    Some(_) => p.st.stale = true,
                    None => {}
                }
                self.redraw_poll(message);
            }
            News::Voters { message, answer, after, users } => {
                let guild = self.guild_of(self.chan);
                if let Some(users) = &users {
                    for u in users {
                        self.d.users.entry(u.id).or_insert_with(|| u.clone());
                        self.ask.want(guild, u.id);
                    }
                }
                let Some(Popup::Polls(Panel::Voters(v))) = &mut self.popup else { return };
                if (v.message, v.answer, v.users.last().copied().unwrap_or(0)) != (message, answer, after) {
                    return;
                }
                v.busy = false;
                match users {
                    Some(users) => {
                        v.more = users.len() >= if after == 0 { 25 } else { 100 };
                        for u in users {
                            if !v.users.contains(&u.id) {
                                v.users.push(u.id);
                            }
                        }
                    }
                    None => v.failed = true,
                }
                self.all();
            }
            News::Made { channel, result } => {
                match result {
                    Ok(()) => {
                        self.polls.drafts.remove(&channel);
                        if matches!(self.popup, Some(Popup::Polls(Panel::Form(c))) if c == channel) {
                            self.popup = None;
                        }
                    }
                    Err(e) => {
                        let shown = matches!(self.popup, Some(Popup::Polls(Panel::Form(c))) if c == channel);
                        if let Some(d) = self.polls.drafts.get_mut(&channel) {
                            (d.sending, d.error) = (false, Some(e.clone()));
                        }
                        if !shown {
                            self.say(format!("The poll wasn't posted: {e}"));
                        }
                    }
                }
                self.all();
            }
        }
    }

    /// Keeps an open list of voters up to date.
    fn voters_heard(&mut self, message: Id, votes: &[(Id, Id)], added: bool) {
        let guild = self.guild_of(self.chan);
        let Some(Popup::Polls(Panel::Voters(v))) = &mut self.popup else { return };
        if v.message != message {
            return;
        }
        for &(user, answer) in votes {
            if user == 0 || answer != v.answer {
                continue;
            }
            if !added {
                v.users.retain(|u| *u != user);
            } else if !v.more && !v.busy && !v.users.contains(&user) {
                v.users.push(user);
                self.ask.want(guild, user);
            }
        }
        self.all();
    }

    /// History arrived; votes heard while it was on its way may be missing.
    pub fn poll_loaded(&mut self, channel: Id) {
        let missed: Vec<Id> = self.polls.missed.iter().filter(|m| m.0 == channel).map(|m| m.1).collect();
        for message in missed {
            self.polls.missed.remove(&(channel, message));
            if let Some(p) = self.poll_mut(channel, message) {
                (p.st.stale, p.st.tries) = (true, 0);
            }
        }
    }

    /// The open channel's polls in words, oldest first, for scripts.
    pub fn poll_tally(&self) -> String {
        let msgs = self.logs.get(&self.chan).map_or(&[][..], |l| &l.msgs);
        let one = |p: &Poll| {
            let counts = if p.hidden {
                "hidden".into()
            } else {
                format!("{:?}", p.answers.iter().map(|a| a.count).collect::<Vec<_>>())
            };
            let closed = if p.done { " closed" } else { "" };
            format!("{} {counts} of {} mine {:?}{closed}", p.question, p.total, p.mine)
        };
        msgs.iter().filter_map(|m| m.poll.as_deref()).map(one).collect::<Vec<_>>().join("; ")
    }

    // ---- time ----

    pub fn polls_unseen(&mut self) {
        self.polls.seen.clear();
    }

    pub fn poll_seen(&mut self, m: &Message) {
        if m.poll.is_some() {
            self.polls.seen.push((m.channel_id, m.id));
        }
    }

    /// Whether a kept layout says the wrong time.
    pub fn poll_outdated(&self, message: Id) -> bool {
        self.polls.due.get(&message).is_some_and(|t| *t <= now_ms())
    }

    /// When a poll on screen next needs something.
    pub fn poll_wake(&self) -> Option<Instant> {
        let (i, ms) = (Instant::now(), now_ms());
        let now = ms / 1000;
        self.polls
            .seen
            .iter()
            .flat_map(|&(channel, message)| {
                let label = self.polls.due.get(&message).map(|t| i + Duration::from_millis((t - ms).max(0) as u64));
                let fetch = self.poll(channel, message).filter(|p| p.wants(now)).map(|p| p.st.next.unwrap_or(i));
                [label, fetch]
            })
            .flatten()
            .min()
    }

    pub fn poll_tick(&mut self, i: Instant) {
        let ms = now_ms();
        for (channel, message) in self.polls.seen.clone() {
            if self.polls.due.get(&message).is_some_and(|t| *t <= ms) {
                self.polls.due.remove(&message);
                self.lay.forget(message);
                self.dirty = self.dirty.union(&self.area_msgs);
            }
            let Some(p) = self.poll_mut(channel, message) else { continue };
            if !p.wants(ms / 1000) || p.st.next.is_some_and(|t| t > i) {
                continue;
            }
            let wait = if p.hidden { 4u64 << p.st.tries } else { 10 };
            p.st.next = Some(i + Duration::from_secs(wait));
            p.st.tries += 1;
            p.st.fetching = true;
            let path = format!("/channels/{channel}/messages/{message}");
            self.net.side(move |h| {
                let msg = h.get::<Message>(&path).ok().map(Box::new);
                Some(Ev::Poll(News::Fetched { channel, message, msg }))
            });
        }
    }

    // ---- voting ----

    fn vote(&mut self, message: Id, take_back: bool) {
        let channel = self.chan;
        let now = crate::now();
        let session = self.polls.session.clone();
        let Some(p) = self.poll_mut(channel, message) else { return };
        let to = if take_back { Vec::new() } else { p.st.chosen.clone() };
        if to == p.mine || p.ended(now) {
            return;
        }
        let from = p.mine.clone();
        p.cast(to.clone(), now);
        p.st.busy += 1;
        p.st.serial += 1;
        p.st.chosen.clear();
        (p.st.peek, p.st.tries, p.st.next) = (false, 0, None);
        let serial = p.st.serial;
        let path = format!("/channels/{channel}/polls/{message}/answers/@me?session_id={}", enc(&session));
        let body = json!({"answer_ids": to});
        // In order, so that the last click wins.
        self.net.job(move |h| {
            let result = h.coded("PUT", &path, body);
            Some(Ev::Poll(News::Voted { channel, message, serial, from, result }))
        });
        self.redraw_poll(message);
    }

    pub fn poll_act(&mut self, a: PollAct) {
        let channel = self.chan;
        match a {
            PollAct::Choose(message, answer) => {
                if let Some(p) = self.poll_mut(channel, message) {
                    let had = p.st.chosen.contains(&answer);
                    if !p.multi {
                        p.st.chosen.clear();
                    }
                    p.st.chosen.retain(|a| *a != answer);
                    if !had {
                        p.st.chosen.push(answer);
                    }
                    self.redraw_poll(message);
                }
            }
            PollAct::Vote(message) => self.vote(message, false),
            PollAct::Unvote(message) => self.vote(message, true),
            PollAct::Peek(message) => {
                if let Some(p) = self.poll_mut(channel, message) {
                    p.st.peek = !p.st.peek;
                    self.redraw_poll(message);
                }
            }
            PollAct::Voters(message, answer) => {
                let v = Voters {
                    channel,
                    message,
                    answer,
                    users: Vec::new(),
                    more: false,
                    busy: false,
                    failed: false,
                    scroll: 0.0,
                };
                self.popup = Some(Popup::Polls(Panel::Voters(v)));
                self.more_voters();
            }
            PollAct::MoreVoters => self.more_voters(),
            PollAct::Plus => {
                let mut items = Vec::new();
                if self.d.can_attach(channel) {
                    #[cfg(target_os = "android")]
                    items.extend(crate::os::attachment_items());
                    #[cfg(not(target_os = "android"))]
                    items.push(("Attach files".into(), Act::Attach));
                }
                if self.can_poll(channel) {
                    items.push(("Create a poll".into(), Act::Poll(PollAct::New)));
                }
                let (x, y) = self.mouse;
                self.popup = Some(Popup::Menu { x, y, items });
            }
            PollAct::New => {
                if !self.can_poll(channel) {
                    return;
                }
                if !self.polls.drafts.contains_key(&channel) {
                    let fields = (0..3).map(|_| self.text_editor()).collect();
                    let d = Draft {
                        fields,
                        emoji: vec![None; 2],
                        at: vec![Rect::default(); 3],
                        on: 0,
                        hours: 24,
                        multi: false,
                        anonymous: false,
                        shows: None,
                        picking: None,
                        q: String::new(),
                        error: None,
                        sending: false,
                        scroll: 0.0,
                        follow: false,
                    };
                    self.polls.drafts.insert(channel, d);
                }
                self.popup = Some(Popup::Polls(Panel::Form(channel)));
            }
            a => self.draft_act(a),
        }
        self.all();
    }

    fn more_voters(&mut self) {
        let Some(Popup::Polls(Panel::Voters(v))) = &mut self.popup else { return };
        if v.busy {
            return;
        }
        (v.busy, v.failed) = (true, false);
        let (channel, message, answer) = (v.channel, v.message, v.answer);
        let after = v.users.last().copied().unwrap_or(0);
        let mut path = format!("/channels/{channel}/polls/{message}/answers/{answer}?limit=");
        path += &if after == 0 { "25".to_string() } else { format!("100&after={after}") };
        self.net.side(move |h| {
            #[derive(Deserialize)]
            struct List {
                users: Vec<User>,
            }
            let users = h.get::<List>(&path).ok().map(|l| l.users);
            Some(Ev::Poll(News::Voters { message, answer, after, users }))
        });
    }

    /// Whether this viewer may see who voted.
    fn sees_voters(&self, p: &Poll, channel: Id, now: i64) -> bool {
        let guild = self.guild_of(channel);
        p.visible(now) && !p.hidden && (!p.anonymous || p.mods_see && guild != 0 && self.d.can_in(channel, SEE_VOTES))
    }

    // ---- where polls can be made and ended ----

    pub fn can_poll(&self, channel: Id) -> bool {
        self.d.channels.get(&channel).is_some_and(|c| {
            matches!(c.kind, 0 | 1 | 2 | 3 | 5 | 10..=12)
                && self.d.silenced(channel).is_none()
                && (c.guild_id == 0 || self.d.can_in(channel, SEND_POLLS))
        })
    }

    /// The menu entry that ends one's own poll early.
    pub fn poll_items(&self, m: &Message) -> Option<(String, Act)> {
        let p = m.poll.as_ref()?;
        if m.author.id != self.d.me.id || p.ended(crate::now()) {
            return None;
        }
        let path = format!("/channels/{}/polls/{}/expire", m.channel_id, m.id);
        let r = crate::admin::req("POST", path, Value::Null, "");
        let ask = "End now and show the final results".to_string();
        Some(("End poll".into(), Act::Sure(ask, Box::new(r))))
    }

    // ---- in a message ----

    /// Lays out the poll of a message below `y` and returns where it ends.
    pub fn poll_parts(&mut self, out: &mut Vec<Part>, m: &Message, x: i32, mut y: i32, w: i32) -> i32 {
        let Some(p) = &m.poll else { return y };
        let t = self.theme.clone();
        let c = &t.colors;
        let guild = self.guild_of(m.channel_id);
        let ms = now_ms();
        let now = ms / 1000;
        let k = self.cfg.size(Sz::Text);
        let (pad, small, line) = (self.px(12.0 * k), self.px(22.0 * k), self.px(18.0 * k));
        let w = w.min(self.px(460.0 * k));
        let rad = self.px(t.shape.radius as f32);
        let (ix, inner) = (x + pad, w - 2 * pad);
        y += self.px(4.0);
        let top = y;
        let card = out.len();
        out.push(Part { r: Rect::default(), k: Pk::Box(c.border, c.raised, rad), act: None });
        y += pad;

        let ended = p.ended(now);
        let quiet = self.d.quiet_until(m.channel_id) != 0;
        let open = !ended && p.mine.is_empty();
        let bars = p.bars(now);
        let pickable = open && !quiet && !bars;
        let voters = bars && self.sees_voters(p, m.channel_id, now);

        let runs: Vec<Run> = text::parse_with(&self.cfg.display, &p.question)
            .into_iter()
            .flat_map(|b| b.runs)
            .map(|r| Run { st: r.st | BOLD, ..r })
            .collect();
        let q = self.rich(&runs, t.fonts.size, c.bright, inner, guild, false);
        let h = q.h;
        out.push(Part { r: Rect::new(ix, y, inner, h), k: Pk::Text(q, c.bright), act: None });
        y += h;

        let mut about = Vec::new();
        if open {
            about.push(if p.multi { "choose any" } else { "choose one" });
        }
        if p.anonymous {
            about.push(if p.mods_see { "anonymous except to moderators" } else { "anonymous" });
        } else if open {
            about.push("votes are public");
        }
        if open && p.shows == 1 {
            about.push("results after you vote");
        } else if !ended && p.shows == 2 {
            about.push("results at the end");
        }
        let about = about.join(" · ");
        if let Some(first) = about.chars().next() {
            let s = first.to_uppercase().collect::<String>() + &about[first.len_utf8()..];
            out.push(Part { r: Rect::new(ix, y, inner, line), k: Pk::Label(s, Face::MsgSmall, c.muted), act: None });
            y += line;
        }
        y += self.px(6.0);

        let sum: u32 = p.answers.iter().map(|a| a.count).sum();
        let most = if ended { p.answers.iter().map(|a| a.count).max().unwrap_or(0) } else { 0 };
        let marked = open && !bars || !p.mine.is_empty();
        let size = self.px(14.0 * k);
        let es = self.px(18.0 * k);
        let pct_w = if bars { self.tw("100%", Face::MsgSmall) + self.px(8.0) } else { 0 };
        let n_w = if bars {
            let widest = p.answers.iter().map(|a| a.count).max().unwrap_or(0).to_string();
            self.tw(&widest, Face::MsgSmall) + self.px(8.0)
        } else {
            0
        };
        for a in &p.answers {
            let mine = p.mine.contains(&a.id);
            let picked = mine || pickable && p.st.chosen.contains(&a.id);
            let won = most > 0 && a.count == most;
            let mut tx = ix + self.px(8.0);
            let mark_x = tx;
            if marked {
                tx += size + self.px(8.0);
            }
            let emoji_x = tx;
            if a.emoji.is_some() {
                tx += es + self.px(6.0);
            }
            let room = (ix + inner - tx - pct_w - n_w - self.px(8.0)).max(self.px(40.0));
            let runs: Vec<Run> =
                text::parse_with(&self.cfg.display, &a.text).into_iter().flat_map(|b| b.runs).collect();
            let col = if won { c.bright } else { c.text };
            let label = self.rich(&runs, t.fonts.size, col, room, guild, false);
            let h = (label.h + self.px(14.0)).max(self.px(34.0 * k));
            let row = Rect::new(ix, y, inner, h);
            let edge = if picked { c.accent } else { c.border };
            out.push(Part { r: row, k: Pk::Box(edge, c.input, rad), act: None });
            let act = if pickable {
                Some(PollAct::Choose(m.id, a.id))
            } else if voters && a.count > 0 {
                Some(PollAct::Voters(m.id, a.id))
            } else {
                None
            };
            if let Some(act) = act {
                out.push(Part { r: row, k: Pk::Hover(rad), act: Some(Act::Poll(act)) });
            }
            if bars && a.count > 0 {
                let fill = row.inset(self.px(1.0));
                let fill = Rect { w: (i64::from(fill.w) * i64::from(a.count) / i64::from(sum.max(1))) as i32, ..fill };
                let col = with_alpha(if mine || won { c.accent } else { c.muted }, 56);
                out.push(Part { r: fill, k: Pk::Box(col, col, rad), act: None });
            }
            if marked {
                let mr = Rect::new(mark_x, y + (h - size) / 2, size, size);
                // Round for one answer, square for several.
                let round = if p.multi { rad.min(size / 4) } else { size / 2 };
                let ring = if picked { c.accent } else { c.muted };
                out.push(Part { r: mr, k: Pk::Box(ring, c.input, round), act: None });
                if picked {
                    let dot = mr.inset(self.px(3.0));
                    let round = if p.multi { round / 2 } else { dot.w / 2 };
                    out.push(Part { r: dot, k: Pk::Box(c.accent, c.accent, round), act: None });
                }
            }
            if let Some(e) = &a.emoji {
                let er = Rect::new(emoji_x, y + (h - es) / 2, es, es);
                if e.id != 0 {
                    out.push(Part { r: er, k: Pk::Pic(self.emoji_req(e, es), 0), act: None });
                } else {
                    let tb = self.plain_text(&e.name, es as f32 * 0.8, c.text);
                    let tr = Rect::new(er.x + (es - tb.w) / 2, er.y + (es - tb.h) / 2, tb.w, tb.h);
                    out.push(Part { r: tr, k: Pk::Mark(tb, c.text), act: None });
                }
            }
            let tr = Rect::new(tx, y + (h - label.h) / 2, room, label.h);
            out.push(Part { r: tr, k: Pk::Mark(label, col), act: None });
            if bars {
                let right = row.right() - self.px(8.0);
                let pct = format!("{}%", share(a.count, sum));
                let pw = self.tw(&pct, Face::MsgSmall);
                let col = if won { c.accent } else { c.bright };
                let pr = Rect::new(right - pw, y, pw + 1, h);
                out.push(Part { r: pr, k: Pk::Label(pct, Face::MsgSmall, col), act: None });
                let n = a.count.to_string();
                let nw = self.tw(&n, Face::MsgSmall);
                let nr = Rect::new(right - pct_w - nw, y, nw + 1, h);
                out.push(Part { r: nr, k: Pk::Label(n, Face::MsgSmall, c.muted), act: None });
            }
            y += h + self.px(4.0);
        }

        if !ended {
            y += self.px(2.0);
            if quiet {
                let s = "You can't vote in polls while you're timed out.".to_string();
                let r = Rect::new(ix, y, inner, small);
                out.push(Part { r, k: Pk::Label(s, Face::MsgSmall, c.danger), act: None });
                y += small + self.px(4.0);
            } else {
                let h = self.px(30.0 * k);
                let mut bx = ix;
                let mut button = |app: &mut App, s: &str, act: Option<PollAct>, strong: bool| {
                    let r = Rect::new(bx, y, app.tw(s, Face::Ui) + app.px(28.0), h);
                    let kind = match act {
                        Some(_) if strong => Pk::Button(s.into(), true),
                        Some(_) => {
                            out.push(Part { r, k: Pk::Box(c.border, c.input, rad), act: None });
                            Pk::Button(s.into(), false)
                        }
                        // Nothing to send yet.
                        None => {
                            out.push(Part { r, k: Pk::Box(c.border, c.raised, rad), act: None });
                            Pk::Centre(s.into(), Face::Ui, c.faint)
                        }
                    };
                    out.push(Part { r, k: kind, act: act.map(Act::Poll) });
                    bx = r.right() + app.px(8.0);
                };
                if !p.mine.is_empty() {
                    button(self, "Remove vote", Some(PollAct::Unvote(m.id)), false);
                } else if bars {
                    button(self, "Go back", Some(PollAct::Peek(m.id)), false);
                } else {
                    let ready = !p.st.chosen.is_empty();
                    button(self, "Vote", ready.then_some(PollAct::Vote(m.id)), true);
                    if p.shows == 0 {
                        button(self, "Show results", Some(PollAct::Peek(m.id)), false);
                    }
                }
                y += h + self.px(6.0);
            }
        }

        let (left, change) = time_left(p.ends.saturating_mul(1000) - ms);
        let (left, change) = if ended { ("Poll closed".into(), None) } else { (left, change) };
        match change {
            Some(c) => self.polls.due.insert(m.id, ms + c),
            None => self.polls.due.remove(&m.id),
        };
        let s = format!("{} · {left}", votes(p.total));
        out.push(Part { r: Rect::new(ix, y, inner, line), k: Pk::Label(s, Face::MsgSmall, c.muted), act: None });
        y += line + pad - self.px(4.0);
        out[card].r = Rect::new(x, top, w, y - top);
        y + self.px(4.0)
    }

    /// The message Fluxer posts when a poll closes.
    pub fn poll_result(&mut self, m: &Message, x: i32, y: i32, w: i32, guild: Id) -> Lay {
        let t = self.theme.clone();
        let c = &t.colors;
        let k = self.cfg.size(Sz::Text);
        let mut out = Vec::new();
        let mut y = y + self.px(2.0);
        // Written like the other lines Fluxer writes itself.
        let whose = if m.author.id == self.d.me.id {
            "Your".into()
        } else {
            format!("{}'s", self.d.user_name(m.author.id, guild))
        };
        let run = |text: String, st| Run { text, st, span: None };
        let at = unix_secs(m.id);
        let runs = [
            run(whose, BOLD),
            run(" poll ".into(), 0),
            run(result_field(m, "poll_question_text").into(), BOLD),
            run(" has closed.  ".into(), 0),
            Run { text: self.cfg.display.clock(at), st: 0, span: Some(Span::When(at)) },
        ];
        let text = self.rich(&runs, t.fonts.size * 0.95, c.muted, w, guild, false);
        let (tw, h) = (text.w, text.h);
        out.push(Part { r: Rect::new(x, y, tw, h), k: Pk::Text(text, c.muted), act: None });
        y += h + self.px(4.0);

        let (pad, line) = (self.px(10.0), self.px(20.0 * k));
        let w = w.min(self.px(420.0 * k));
        let rad = self.px(t.shape.radius as f32);
        let card = Rect::new(x, y, w, 2 * line + 2 * pad);
        out.push(Part { r: card, k: Pk::Box(c.border, c.raised, rad), act: None });
        let bw = self.tw("View poll", Face::Ui) + self.px(24.0);
        let room = w - bw - 3 * pad;
        let number = |n: &str| result_field(m, n).parse::<u32>().unwrap_or(0);
        let (total, top) = (number("total_votes"), number("victor_answer_votes"));
        let victor = result_field(m, "victor_answer_text");
        let (first, second) = if !victor.is_empty() {
            (victor.to_string(), format!("Winning answer · {}%", share(top, total)))
        } else if total > 0 {
            ("The results were tied".into(), votes(total))
        } else {
            ("There were no votes".into(), String::new())
        };
        let mut tx = x + pad;
        let name = result_field(m, "victor_answer_emoji_name");
        if !name.is_empty() {
            let es = self.px(18.0 * k);
            let er = Rect::new(tx, y + pad + (line - es) / 2, es, es);
            let id = result_field(m, "victor_answer_emoji_id").parse::<Id>().unwrap_or(0);
            if id != 0 {
                let animated = result_field(m, "victor_answer_emoji_animated") == "true";
                let e = Emoji { id, name: name.into(), animated };
                out.push(Part { r: er, k: Pk::Pic(self.emoji_req(&e, es), 0), act: None });
            } else {
                let tb = self.plain_text(name, es as f32 * 0.8, c.text);
                let tr = Rect::new(er.x + (es - tb.w) / 2, er.y + (es - tb.h) / 2, tb.w, tb.h);
                out.push(Part { r: tr, k: Pk::Mark(tb, c.text), act: None });
            }
            tx += es + self.px(6.0);
        }
        let fr = Rect::new(tx, y + pad, (x + pad + room - tx).max(0), line);
        out.push(Part { r: fr, k: Pk::Label(first, Face::Ui, c.bright), act: None });
        let sr = Rect::new(x + pad, fr.bottom(), room, line);
        out.push(Part { r: sr, k: Pk::Label(second, Face::MsgSmall, c.muted), act: None });
        if let Some(to) = m.message_reference.map(|r| r.message_id).filter(|id| *id != 0) {
            let br = Rect::new(card.right() - pad - bw, y + (card.h - self.px(30.0)) / 2, bw, self.px(30.0));
            out.push(Part { r: br, k: Pk::Box(c.border, c.input, rad), act: None });
            out.push(Part { r: br, k: Pk::Button("View poll".into(), false), act: Some(Act::Jump(to)) });
        }
        Lay { h: card.bottom() + self.px(4.0), parts: out }
    }

    // ---- who voted ----

    fn voters_view(&mut self, cv: &mut Canvas, v: &mut Voters) {
        let now = crate::now();
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let pad = self.px(12.0);
        let w = self.px(380.0).min(self.size.0 - 2 * pad);
        let h = self.px(460.0).min(self.size.1 - 2 * pad);
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let inner = w - 2 * pad;
        let mut y = r.y + pad;
        let poll = self.poll(v.channel, v.message).cloned();
        let Some(p) = poll.filter(|p| self.sees_voters(p, v.channel, now)) else {
            self.centre(cv, "These votes can't be shown now.", r, Face::Ui, c.muted);
            return;
        };
        self.txt(cv, &p.question, r.x + pad, y + self.px(11.0), inner, Face::Name, c.bright);
        y += self.px(30.0);

        let (mut x, ch) = (r.x + pad, self.px(28.0));
        for a in &p.answers {
            let emoji = a.emoji.as_ref();
            let lead = emoji.filter(|e| e.id == 0).map_or(String::new(), |e| format!("{} ", e.name));
            let s = format!("{lead}{}  {}", a.text, a.count);
            let pic = if emoji.is_some_and(|e| e.id != 0) { self.px(22.0) } else { 0 };
            let cw = (self.tw(&s, Face::Small) + pic + self.px(18.0)).min(inner);
            if x + cw > r.right() - pad && x > r.x + pad {
                (x, y) = (r.x + pad, y + ch + self.px(4.0));
            }
            let chip = Rect::new(x, y, cw, ch);
            let on = a.id == v.answer;
            let hot = self.hot(&chip);
            let bg = if on {
                c.selected
            } else if hot {
                c.hover
            } else {
                c.raised
            };
            cv.boxed(chip, rad, self.px(1.0), c.border, bg);
            let col = if on { c.selected_text } else { c.text };
            let mut tx = chip.x + self.px(9.0);
            if let Some(e) = emoji.filter(|e| e.id != 0) {
                let es = self.px(18.0);
                let req = self.emoji_req(e, es);
                self.pic(cv, Rect::new(tx, y + (ch - es) / 2, es, es), &req, 0);
                tx += pic;
            }
            self.txt(cv, &s, tx, y + ch / 2, chip.right() - tx - self.px(6.0), Face::Small, col);
            self.on(chip, if on { Act::Block } else { Act::Poll(PollAct::Voters(v.message, a.id)) });
            x += cw + self.px(4.0);
        }
        y += ch + self.px(10.0);
        self.rule(cv, r.x + pad, y - self.px(5.0), inner);

        let view = Rect::new(r.x + pad, y, inner, r.bottom() - pad - y);
        let rh = self.px(34.0);
        let more = v.more || v.busy || v.failed;
        let total = v.users.len() as i32 * rh + if more { rh } else { 0 };
        v.scroll = v.scroll.min((total - view.h).max(0) as f32);
        let old = cv.push_clip(view);
        let first = self.hits.len();
        let mut ry = view.y - v.scroll as i32;
        let guild = self.guild_of(v.channel);
        for &id in &v.users {
            let row = Rect::new(view.x, ry, view.w, rh);
            ry += rh;
            if row.bottom() < view.y || row.y > view.bottom() {
                continue;
            }
            if self.hot(&row) {
                cv.rrect(row, rad, c.hover);
            }
            let u = self.d.users.get(&id).cloned().unwrap_or(User { id, ..Default::default() });
            let s = self.px(26.0);
            self.avatar(cv, Rect::new(row.x + self.px(4.0), row.y + (rh - s) / 2, s, s), &u, guild);
            let name = self.d.user_name(id, guild);
            let nx = row.x + s + self.px(14.0);
            self.txt(cv, &name, nx, row.y + rh / 2, row.right() - nx, Face::Ui, c.text);
            self.hits.push(crate::app::Hit { r: row, act: Act::Profile(id), alt: Some(Act::PersonMenu(id, guild)) });
        }
        let last = Rect::new(view.x, ry, view.w, rh);
        if v.busy {
            self.centre(cv, "Loading", last, Face::Ui, c.muted);
        } else if v.failed {
            self.button(cv, last, "Couldn't load. Try again", Act::Poll(PollAct::MoreVoters), false);
        } else if v.more {
            self.button(cv, last, "Show more", Act::Poll(PollAct::MoreVoters), false);
        } else if v.users.is_empty() {
            self.centre(cv, "Nobody has voted for this.", last, Face::Ui, c.muted);
        }
        cv.clip = old;
        for h in &mut self.hits[first..] {
            h.r = h.r.intersect(&view);
        }
    }

    pub fn poll_panel(&mut self, cv: &mut Canvas, panel: &mut Panel) {
        match panel {
            Panel::Voters(v) => self.voters_view(cv, v),
            Panel::Form(channel) => {
                let channel = *channel;
                if let Some(mut d) = self.polls.drafts.remove(&channel) {
                    self.poll_form(cv, channel, &mut d);
                    self.polls.drafts.insert(channel, d);
                }
            }
        }
    }

    pub fn poll_wheel(&mut self, dy: f32) {
        let scroll = match &mut self.popup {
            Some(Popup::Polls(Panel::Voters(v))) => Some(&mut v.scroll),
            Some(Popup::Polls(Panel::Form(c))) => self.polls.drafts.get_mut(c).map(|d| &mut d.scroll),
            _ => None,
        };
        if let Some(s) = scroll {
            *s = (*s - dy).max(0.0);
        }
        self.all();
    }

    // ---- making one ----

    pub fn text_editor(&mut self) -> Editor<'static> {
        let th = self.theme.clone();
        let attrs = Attrs::new().family(Family::Name(&th.fonts.ui));
        let mut ed = Editor::new(Buffer::new(&mut self.fonts.fs, Metrics::new(14.0, 20.0)));
        ed.with_buffer_mut(|b| {
            b.set_wrap(Wrap::WordOrGlyph);
            b.set_text("", &attrs, Shaping::Advanced, None);
        });
        ed
    }

    /// The channel and draft of the open form.
    fn draft(&mut self) -> Option<(Id, &mut Draft)> {
        let Some(Popup::Polls(Panel::Form(c))) = self.popup else { return None };
        self.polls.drafts.get_mut(&c).map(|d| (c, d))
    }

    fn draft_act(&mut self, a: PollAct) {
        match a {
            PollAct::Field(i) => {
                let (x, y) = self.mouse;
                let Some(Popup::Polls(Panel::Form(c))) = self.popup else { return };
                let at = self.polls.drafts.get(&c).filter(|d| i < d.fields.len()).map(|d| d.at[i]);
                let Some(r) = at else { return };
                let n = self.presses();
                if let Some(d) = self.polls.drafts.get_mut(&c) {
                    d.on = i;
                    press_text(&mut d.fields[i], &mut self.fonts.fs, (x - r.x, y - r.y), n);
                }
            }
            PollAct::Add => {
                let ed = self.text_editor();
                if let Some((_, d)) = self.draft().filter(|d| d.1.emoji.len() < ANSWERS) {
                    d.fields.push(ed);
                    d.emoji.push(None);
                    d.at.push(Rect::default());
                    (d.on, d.follow) = (d.fields.len() - 1, true);
                }
            }
            PollAct::Remove(i) => {
                if let Some((_, d)) = self.draft().filter(|d| d.1.emoji.len() > 1 && i < d.1.emoji.len()) {
                    d.fields.remove(i + 1);
                    d.emoji.remove(i);
                    d.at.remove(i + 1);
                    d.on = d.on.min(d.fields.len() - 1);
                }
            }
            PollAct::Post => self.poll_post(),
            PollAct::Discard => {
                if let Some((c, _)) = self.draft() {
                    self.polls.drafts.remove(&c);
                    self.popup = None;
                }
            }
            a => {
                let Some((_, d)) = self.draft() else { return };
                match a {
                    PollAct::Emoji(i) => {
                        (d.picking, d.scroll) = (Some(i), 0.0);
                        d.q.clear();
                    }
                    PollAct::NoEmoji => {
                        if let Some(e) = d.picking.take().and_then(|i| d.emoji.get_mut(i)) {
                            *e = None;
                        }
                    }
                    PollAct::Back => d.picking = None,
                    PollAct::Hours(h) => d.hours = h,
                    PollAct::Multi(on) => d.multi = on,
                    PollAct::Anonymous(on) => d.anonymous = on,
                    PollAct::Shows(s) => d.shows = Some(s),
                    _ => {}
                }
            }
        }
    }

    /// Takes a click in the emoji grid if the form is choosing one.
    pub fn poll_emoji(&mut self, e: &Emoji) -> bool {
        let Some(Popup::Polls(Panel::Form(channel))) = self.popup else { return false };
        let guild = self.guild_of(channel);
        let foreign = e.id != 0
            && guild != 0
            && !self.d.guild(guild).is_some_and(|g| g.emojis.iter().any(|o| o.id == e.id))
            && !self.d.can_in(channel, EXTERNAL_EMOJI);
        if foreign {
            self.say("You can't use other servers' emoji here.");
        } else if let Some((_, d)) = self.draft() {
            if let Some(slot) = d.picking.take().and_then(|i| d.emoji.get_mut(i)) {
                *slot = Some(e.clone());
            }
        }
        self.all();
        true
    }

    fn poll_post(&mut self) {
        let Some((channel, d)) = self.draft() else { return };
        if d.sending {
            return;
        }
        let texts: Vec<String> = d.fields.iter().map(typed).collect();
        let emoji = d.emoji.clone();
        let (hours, multi, anonymous, shows) = (d.hours, d.multi, d.anonymous, d.shows);
        let one_to_one = self.d.channels.get(&channel).is_some_and(|c| c.kind == 1);
        let anonymous = anonymous && !one_to_one;
        let question = self.encode(&texts[0]);
        let mut answers = Vec::new();
        let mut problem = None;
        for (i, (text, emoji)) in texts[1..].iter().zip(emoji).enumerate() {
            let text = self.encode(text);
            if text.is_empty() {
                if emoji.is_some() {
                    problem = Some("Give every answer with an emoji some text.".to_string());
                }
                continue;
            }
            if length(&text) > ANSWER_LEN {
                problem = Some(format!("Answer {} is longer than {ANSWER_LEN} characters.", i + 1));
            }
            let mut media = json!({"text": text});
            if let Some(e) = emoji {
                media["emoji"] = match e.id {
                    0 => json!({"name": e.name}),
                    id => json!({"id": id.to_string(), "name": e.name, "animated": e.animated}),
                };
            }
            answers.push(json!({"poll_media": media}));
        }
        if question.is_empty() {
            problem = Some("Enter a question.".into());
        } else if length(&question) > QUESTION_LEN {
            problem = Some(format!("The question is longer than {QUESTION_LEN} characters."));
        } else if answers.is_empty() && problem.is_none() {
            problem = Some("Add at least one answer.".into());
        }
        if !self.can_poll(channel) {
            problem = Some("You can't make polls in this channel.".into());
        }
        let Some((_, d)) = self.draft() else { return };
        d.error = problem.clone();
        if problem.is_some() {
            return;
        }
        d.sending = true;
        let body = json!({
            "nonce": format!("{}", now_ms()),
            "poll": {
                "question": {"text": question},
                "answers": answers,
                "duration": hours,
                "allow_multiselect": multi,
                "anonymous_voting": anonymous,
                "results_visibility": shows.unwrap_or(if anonymous { 2 } else { 0 }),
                "layout_type": 1,
            },
        });
        self.net.job(move |h| {
            let result = h.call("POST", &format!("/channels/{channel}/messages"), Some(body)).map(|_| ());
            Some(Ev::Poll(News::Made { channel, result }))
        });
    }

    pub fn poll_key(&mut self, e: KeyIn) {
        let paste = e.ctrl && e.k == K::Char && e.text.eq_ignore_ascii_case("v");
        if paste {
            return self.paste();
        }
        let Some(Popup::Polls(Panel::Form(c))) = self.popup else {
            if e.k == K::Esc {
                self.popup = None;
                self.all();
            }
            return;
        };
        let Some(d) = self.polls.drafts.get_mut(&c) else { return };
        if d.picking.is_some() {
            if e.k == K::Esc {
                d.picking = None;
            } else if self.line.edit(&mut d.q, &e) {
                d.scroll = 0.0;
            }
            return self.all();
        }
        let (on, last) = (d.on, d.fields.len() - 1);
        match e.k {
            K::Esc => self.popup = None,
            K::Enter if e.ctrl => self.poll_post(),
            K::Tab => {
                d.on = (on + if e.shift { last } else { 1 }) % (last + 1);
                d.follow = true;
            }
            K::Enter => {
                if on < last {
                    (d.on, d.follow) = (on + 1, true);
                } else if on > 0 && !typed(&d.fields[on]).is_empty() {
                    self.draft_act(PollAct::Add);
                }
            }
            K::Back if on > 1 && typed(&d.fields[on]).is_empty() => {
                self.draft_act(PollAct::Remove(on - 1));
                if let Some((_, d)) = self.draft() {
                    (d.on, d.follow) = (on - 1, true);
                }
            }
            _ => {
                let got = edit_key(&mut d.fields[on], &mut self.fonts, &e, false);
                if matches!(got, Edited::Changed(_)) {
                    d.error = None;
                }
                d.follow = true;
                if let Edited::Copied(s) | Edited::Changed(Some(s)) = got {
                    self.copy(&s);
                }
            }
        }
        self.all();
    }

    pub fn poll_paste(&mut self, s: &str) {
        let s = s.replace('\n', " ");
        let Some(Popup::Polls(Panel::Form(c))) = self.popup else { return };
        let Some(d) = self.polls.drafts.get_mut(&c) else { return };
        if d.picking.is_some() {
            self.line.put(&mut d.q, &s);
        } else {
            self.fonts.pages.put(&mut d.fields[d.on], &s);
            (d.follow, d.error) = (true, None);
        }
    }

    pub fn poll_drag(&mut self, x: i32, y: i32) {
        let Some(Popup::Polls(Panel::Form(c))) = self.popup else { return };
        let Some(d) = self.polls.drafts.get_mut(&c).filter(|d| d.picking.is_none()) else { return };
        let r = d.at[d.on];
        d.fields[d.on].action(&mut self.fonts.fs, Action::Drag { x: x - r.x, y: y - r.y });
        self.all();
    }

    /// One choice among a few, in a row that wraps.
    fn chips(&mut self, cv: &mut Canvas, view: Rect, y: i32, items: &[(&str, bool, PollAct)]) -> i32 {
        let t = self.theme.clone();
        let c = &t.colors;
        let (h, gap) = (self.target_height(28.0), self.px(4.0));
        let (mut x, mut y) = (view.x, y);
        for (s, on, act) in items {
            let w = self.tw(s, Face::Ui) + self.px(20.0);
            if x + w > view.right() && x > view.x {
                (x, y) = (view.x, y + h + gap);
            }
            let r = Rect::new(x, y, w, h);
            let hot = self.hot(&r) && self.hot(&view);
            let bg = if *on {
                c.selected
            } else if hot {
                c.hover
            } else {
                c.input
            };
            cv.boxed(r, self.px(t.shape.radius as f32), self.px(1.0), c.border, bg);
            self.centre(cv, s, r, Face::Ui, if *on { c.selected_text } else { c.text });
            self.on(r, Act::Poll(act.clone()));
            x += w + gap;
        }
        y + h
    }

    fn poll_form(&mut self, cv: &mut Canvas, channel: Id, d: &mut Draft) {
        let t = self.theme.clone();
        let c = &t.colors;
        let rad = self.px(t.shape.radius as f32);
        let one = self.px(1.0);
        let pad = self.px(14.0);
        let mine = self.hits.len();
        let w = self.px(500.0).min(self.size.0 - 2 * pad);
        let h = self.px(640.0).min(self.size.1 - 2 * pad);
        let r = Rect::new((self.size.0 - w) / 2, (self.size.1 - h) / 2, w, h);
        self.panel(cv, r);
        let inner = w - 2 * pad;
        let head = self.px(30.0);
        let title = if d.picking.is_some() { "Choose an emoji" } else { "Create a poll" };
        self.txt(cv, title, r.x + pad, r.y + pad + self.px(10.0), inner, Face::Name, c.bright);
        let top = r.y + pad + head;
        let foot = self.target_height(34.0);

        if d.picking.is_some() {
            self.field(cv, Rect::new(r.x + pad, top, inner, self.px(34.0)), &d.q, "Search emoji");
            let y = top + self.px(42.0);
            let grid = Rect::new(r.x + pad, y, inner, r.bottom() - pad - foot - self.px(8.0) - y);
            let old = cv.push_clip(grid);
            let first = self.hits.len();
            let (total, _) = self.emoji_grid(cv, grid, &d.q, d.scroll);
            cv.clip = old;
            for h in &mut self.hits[first..] {
                h.r = h.r.intersect(&grid);
            }
            d.scroll = d.scroll.min((total - grid.h).max(0) as f32);
            let by = r.bottom() - pad - foot;
            let bw = self.px(110.0);
            self.button(cv, Rect::new(r.x + pad, by, bw, foot), "Back", Act::Poll(PollAct::Back), false);
            let chosen = d.picking.and_then(|i| d.emoji.get(i)).is_some_and(Option::is_some);
            if chosen {
                let br = Rect::new(r.right() - pad - bw * 2, by, bw * 2, foot);
                self.button(cv, br, "No emoji", Act::Poll(PollAct::NoEmoji), false);
            }
            return;
        }

        let errh = self.px(22.0);
        let view = Rect::new(r.x + pad, top, inner, r.bottom() - pad - foot - errh - top);
        let old = cv.push_clip(view);
        let first = self.hits.len();
        let mut y = view.y - d.scroll as i32;
        let start = y;
        let label = self.px(20.0);
        let size = t.fonts.size * self.scale;
        let lh = (size * 1.45).round() as i32;
        let inset = self.px(7.0);
        let side = self.target_height(34.0);
        let mut focus = (0, 0);
        for i in 0..d.fields.len() {
            let text = typed(&d.fields[i]);
            let limit = if i == 0 { QUESTION_LEN } else { ANSWER_LEN };
            let used = length(text.trim());
            if i < 2 {
                let name = if i == 0 { "Question" } else { "Answers" };
                self.txt(cv, name, view.x, y + label / 2, inner, Face::Small, c.muted);
                y += label;
            }
            let (bx, bw) = if i == 0 {
                (view.x, inner)
            } else {
                (view.x + side + self.px(4.0), inner - 2 * (side + self.px(4.0)))
            };
            let count = (i == 0 || used * 5 > limit * 4).then(|| format!("{used}/{limit}"));
            let cw = count.as_ref().map_or(0, |s| self.tw(s, Face::Small) + self.px(8.0));
            let ed = &mut d.fields[i];
            ed.with_buffer_mut(|b| {
                b.set_metrics(Metrics::new(size, lh as f32));
                b.set_size(Some((bw - 2 * inset - cw).max(40) as f32), None);
            });
            crate::text::color_emoji(ed);
            ed.shape_as_needed(&mut self.fonts.fs, false);
            let lines = ed.with_buffer(|b| b.layout_runs().count().max(1) as i32);
            let bh = (lines * lh + 2 * inset).max(side);
            let bx = Rect::new(bx, y, bw, bh);
            let on = d.on == i;
            cv.boxed(bx, rad, one, if on { c.accent } else { c.border }, c.input);
            let at = Rect::new(bx.x + inset, bx.y + (bh - lines * lh) / 2, bx.w - 2 * inset - cw, lines * lh);
            d.at[i] = at;
            if text.is_empty() {
                let hint = if i == 0 { "What do you want to ask?".into() } else { format!("Answer {i}") };
                self.txt(cv, &hint, at.x, at.y + lh / 2, at.w, Face::Ui, c.faint);
            }
            self.draw_editor(cv, &d.fields[i], (at.x, at.y), on && self.focused);
            if let Some(s) = count {
                let col = if used > limit { c.danger } else { c.faint };
                self.txt(cv, &s, bx.right() - cw, bx.y + bh / 2, cw, Face::Small, col);
            }
            self.on(bx, Act::Poll(PollAct::Field(i)));
            if on {
                focus = (bx.y - start, bx.bottom() - start);
            }
            if i > 0 {
                let er = Rect::new(view.x, y, side, side);
                if self.hot(&er) {
                    cv.rrect(er, rad, c.hover);
                }
                match &d.emoji[i - 1] {
                    Some(e) if e.id != 0 => {
                        let req = self.emoji_req(e, self.px(22.0));
                        self.pic(cv, er.inset(self.px(6.0)), &req, 0);
                    }
                    Some(e) => self.centre(cv, &e.name, er, Face::Emoji, c.text),
                    None => self.centre(cv, ":)", er, Face::Ui, c.faint),
                }
                self.on(er, Act::Poll(PollAct::Emoji(i - 1)));
                if d.emoji.len() > 1 {
                    let xr = Rect::new(bx.right() + self.px(4.0), y, side, side);
                    self.cross(cv, xr, Act::Poll(PollAct::Remove(i - 1)));
                }
            }
            y += bh + self.px(6.0);
        }
        if d.emoji.len() < ANSWERS {
            let s = "Add an answer";
            let br = Rect::new(
                view.x + side + self.px(4.0),
                y,
                self.tw(s, Face::Ui) + self.px(24.0),
                self.target_height(28.0),
            );
            self.button(cv, br, s, Act::Poll(PollAct::Add), false);
            y += br.h + self.px(6.0);
        }

        let one_to_one = self.d.channels.get(&channel).is_some_and(|c| c.kind == 1);
        let anonymous = d.anonymous && !one_to_one;
        let shows = d.shows.unwrap_or(if anonymous { 2 } else { 0 });
        let group = |app: &mut App, cv: &mut Canvas, y: i32, name: &str, items: &[(&str, bool, PollAct)]| {
            app.txt(cv, name, view.x, y + label / 2, inner, Face::Small, c.muted);
            app.chips(cv, view, y + label, items) + app.px(6.0)
        };
        let lengths = LENGTHS.map(|(h, s)| (s, d.hours == h, PollAct::Hours(h)));
        y = group(self, cv, y, "Open for", &lengths);
        let multi = [("One", !d.multi, PollAct::Multi(false)), ("Several", d.multi, PollAct::Multi(true))];
        y = group(self, cv, y, "Answers per person", &multi);
        if !one_to_one {
            let who =
                [("Public", !anonymous, PollAct::Anonymous(false)), ("Anonymous", anonymous, PollAct::Anonymous(true))];
            y = group(self, cv, y, "Votes", &who);
        }
        let when =
            [(0, "Always"), (1, "After voting"), (2, "When it ends")].map(|(v, s)| (s, shows == v, PollAct::Shows(v)));
        y = group(self, cv, y, "Results show", &when);
        let note = "You can't change these after posting.";
        self.txt(cv, note, view.x, y + label / 2, inner, Face::Small, c.faint);
        y += label;

        cv.clip = old;
        for h in &mut self.hits[first..] {
            h.r = h.r.intersect(&view);
        }
        let max = (y - start - view.h).max(0) as f32;
        let mut scroll = d.scroll.min(max);
        if std::mem::take(&mut d.follow) {
            scroll = scroll.min(focus.0 as f32).max((focus.1 - view.h) as f32);
        }
        if scroll != d.scroll {
            // Drawn where it was; once more where it belongs.
            d.scroll = scroll;
            self.hits.truncate(mine);
            return self.poll_form(cv, channel, d);
        }

        if let Some(e) = &d.error {
            self.txt(cv, e, r.x + pad, view.bottom() + errh / 2, inner, Face::Small, c.danger);
        }
        let by = r.bottom() - pad - foot;
        let dw = self.tw("Discard", Face::Ui) + self.px(28.0);
        self.button(cv, Rect::new(r.x + pad, by, dw, foot), "Discard", Act::Poll(PollAct::Discard), false);
        let s = if d.sending { "Posting" } else { "Post poll" };
        let pw = self.tw(s, Face::Ui) + self.px(36.0);
        let act = if d.sending { Act::Block } else { Act::Poll(PollAct::Post) };
        self.button(cv, Rect::new(r.right() - pad - pw, by, pw, foot), s, act, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A poll with three answers, the first counted twice.
    fn poll(shows: u8, anonymous: bool) -> Poll {
        let counts = if shows == 0 { r#","answer_counts":[{"id":1,"count":2,"me_voted":false}]"# } else { "" };
        let s = format!(
            r#"{{"question":{{"text":"Lunch?"}},
            "answers":[{{"answer_id":1,"poll_media":{{"text":"Soup"}}}},
                {{"answer_id":"2","poll_media":{{"text":"Bread","emoji":{{"id":null,"name":"x"}}}}}},
                {{"answer_id":3,"poll_media":{{"text":"Both","emoji":null}}}}],
            "expiry":"2100-01-01T00:00:00.000Z","allow_multiselect":true,"anonymous_voting":{anonymous},
            "results_visibility":{shows},"results":{{"is_finalized":false,"total_votes":2{counts}}}}}"#
        );
        serde_json::from_str(&s).unwrap()
    }

    fn counts(p: &Poll) -> (Vec<u32>, u32) {
        (p.answers.iter().map(|a| a.count).collect(), p.total)
    }

    const ME: Id = 9;
    const NOW: i64 = 1000;

    #[test]
    fn an_own_vote_is_counted_once() {
        let mut p = poll(0, false);
        p.cast(vec![2], NOW);
        assert_eq!(counts(&p), (vec![2, 1, 0], 3));
        assert!(!p.heard(ME, ME, 2, true, NOW), "the echo adds nothing");
        assert!(p.heard(ME, 5, 2, true, NOW));
        assert_eq!(counts(&p), (vec![2, 2, 0], 4));
        // Changed from another session.
        assert!(p.heard(ME, ME, 2, false, NOW));
        assert!(p.heard(ME, ME, 3, true, NOW));
        assert_eq!((counts(&p), p.mine.clone()), ((vec![2, 1, 1], 4), vec![3]));
    }

    #[test]
    fn echoes_without_a_name_are_expected() {
        let mut p = poll(0, true);
        p.cast(vec![1, 2], NOW);
        assert_eq!(counts(&p), (vec![3, 1, 0], 4));
        assert!(!p.heard(ME, 0, 1, true, NOW));
        assert!(p.heard(ME, 0, 1, true, NOW), "the next one is somebody else");
        assert!(!p.heard(ME, 0, 2, true, NOW));
        assert_eq!(counts(&p), (vec![4, 1, 0], 5));
        // Taken back before the echo: the two cancel, whether they come or not.
        p.cast(vec![1, 2, 3], NOW);
        p.cast(vec![1, 2], NOW);
        assert!(p.st.owed.is_empty());
        assert_eq!(counts(&p), (vec![4, 1, 0], 5));
    }

    #[test]
    fn hidden_results_only_move_the_total() {
        let mut p = poll(2, false);
        assert!(p.hidden && !p.visible(NOW) && !p.bars(NOW));
        p.cast(vec![2], NOW);
        assert_eq!(counts(&p), (vec![0, 0, 0], 3));
        assert!(!p.heard(ME, 0, 0, true, NOW), "the echo");
        assert!(p.heard(ME, 0, 0, true, NOW));
        assert_eq!(p.total, 4);
        assert!(!p.wants(NOW), "nothing to ask for before the end");
        assert!(p.wants(p.ends), "the counts are due at the end");
    }

    #[test]
    fn results_after_voting_are_fetched_and_dropped_again() {
        let mut p = poll(1, false);
        assert!(!p.visible(NOW));
        p.cast(vec![1], NOW);
        assert!(p.visible(NOW) && p.wants(NOW));
        let mut fresh = poll(1, false);
        (fresh.hidden, fresh.told, fresh.total, fresh.mine) = (false, true, 3, vec![1]);
        fresh.answers[0].count = 3;
        p.merge(fresh);
        assert!(p.bars(NOW) && !p.wants(NOW));
        assert!(!p.heard(ME, 0, 0, true, NOW), "the echo");
        // Another vote can't be placed, so the counts have to be asked for.
        assert!(p.heard(ME, 0, 0, true, NOW));
        assert!(p.st.stale);
        p.cast(vec![], NOW);
        assert!(p.hidden && !p.bars(NOW));
        assert_eq!(counts(&p), (vec![0, 0, 0], 3));
    }

    #[test]
    fn a_broadcast_keeps_what_the_viewer_knows() {
        let mut p = poll(0, false);
        p.cast(vec![1], NOW);
        // An update that doesn't say whose the votes are.
        let mut new = poll(0, false);
        new.told = false;
        new.answers[0].count = 3;
        new.total = 3;
        p.st.busy = 1;
        p.merge(new.clone());
        assert_eq!(p.total, 3);
        assert!(p.st.stale, "not applied over a vote on its way");
        p.st.busy = 0;
        p.merge(new.clone());
        assert_eq!((counts(&p), p.mine.clone()), ((vec![3, 0, 0], 3), vec![1]));
        // Nobody left on that answer: the vote was taken back elsewhere.
        new.answers[0].count = 0;
        new.total = 0;
        p.merge(new);
        assert!(p.mine.is_empty());
    }

    #[test]
    fn reads_who_the_viewer_voted_for() {
        let s = r#"{"results_visibility":2,"results":{"total_votes":"4","me_answer_ids":["2"]}}"#;
        let p: Poll = serde_json::from_str(s).unwrap();
        assert!(p.told && p.hidden);
        assert_eq!((p.mine, p.total), (vec![2], 4));
    }

    #[test]
    fn shares_and_time_left() {
        assert_eq!((share(1, 3), share(2, 3), share(1, 8), share(0, 0)), (33, 67, 13, 0));
        let at = |ms| time_left(ms).0;
        assert_eq!(at(0), "Poll closed");
        assert_eq!(at(59_999), "Less than a minute left");
        assert_eq!(at(60_000), "1 minute left");
        assert_eq!(at(3_599_999), "59 minutes left");
        assert_eq!(at(3_600_000), "1 hour left");
        assert_eq!(at(49 * 3_600_000), "2 days left");
        // The label holds until just after the next whole unit.
        for ms in [59_999, 60_000, 90_000, 7_200_001, 200_000_000] {
            let (s, change) = time_left(ms);
            let change = change.unwrap();
            assert_ne!(at(ms - change), s, "{ms}");
            assert!(change == 1 || at(ms - change + 1) == s, "{ms}");
        }
    }

    #[test]
    fn previews_name_the_poll() {
        let message = |s: &str| serde_json::from_str::<Message>(s).unwrap();
        let m = message(r#"{"id":"1","channel_id":"2","poll":{"question":{"text":"Lunch?"}}}"#);
        assert_eq!(brief(&m).unwrap(), "Poll: Lunch?");
        let m = message(
            r#"{"id":"1","channel_id":"2","type":46,"embeds":[{"type":"poll_result",
            "fields":[{"name":"poll_question_text","value":"Lunch?"}]}]}"#,
        );
        assert_eq!(brief(&m).unwrap(), "Poll closed: Lunch?");
        assert!(brief(&message(r#"{"id":"1","channel_id":"2"}"#)).is_none());
    }

    #[test]
    fn events_say_what_they_can() {
        let ev = News::event(
            "MESSAGE_POLL_VOTE_ADD_MANY",
            r#"{"channel_id":"1","message_id":"2","votes":[{"user_id":"3","answer_id":1},{}]}"#,
        );
        assert!(matches!(ev, Some(News::Votes { votes, added: true, .. }) if votes == [(3, 1), (0, 0)]));
        let ev = News::event("MESSAGE_POLL_VOTE_REMOVE", r#"{"channel_id":"1","message_id":"2"}"#);
        assert!(matches!(ev, Some(News::Votes { votes, added: false, .. }) if votes == [(0, 0)]));
    }
}
