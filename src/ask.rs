//! Asking who people are in a server: their nickname, picture and roles.
//! Fluxer answers a dozen such requests in ten seconds and drops the rest
//! without a word, so they are gathered, spaced out and repeated.

use crate::model::Id;
use std::collections::{HashSet, VecDeque};
use std::time::{Duration, Instant};

const WINDOW: Duration = Duration::from_secs(10);
/// How many requests about people fit in a window. What is left of the dozen
/// is for the names suggested while typing.
const PEOPLE: usize = 8;
const ALL: usize = 11;
const GAP: Duration = Duration::from_millis(250);
/// The most people one request may name.
const BATCH: usize = 100;
const TRIES: u32 = 5;

pub struct Request {
    pub nonce: u64,
    pub guild: Id,
    pub users: Vec<Id>,
    tries: u32,
    due: Instant,
}

#[derive(Default)]
pub struct Asker {
    /// Who has been asked for or is about to be, by server.
    known: HashSet<(Id, Id)>,
    queue: Vec<(Id, Id)>,
    out: Vec<Request>,
    sent: VecDeque<Instant>,
    count: u64,
}

impl Asker {
    /// Asks for someone, unless that happened already.
    pub fn want(&mut self, guild: Id, user: Id) {
        if guild != 0 && user != 0 && self.known.insert((guild, user)) {
            self.queue.push((guild, user));
        }
    }

    /// Asks for someone again, because what is known may be old.
    pub fn renew(&mut self, guild: Id, user: Id) {
        let waiting =
            self.queue.contains(&(guild, user)) || self.out.iter().any(|r| r.guild == guild && r.users.contains(&user));
        if !waiting {
            self.known.remove(&(guild, user));
            self.want(guild, user);
        }
    }

    /// Everyone in a server is worth asking for again.
    pub fn forget(&mut self, guild: Id) {
        self.known.retain(|k| k.0 != guild);
        self.queue.retain(|k| k.0 != guild);
        self.out.retain(|r| r.guild != guild);
    }

    /// The connection was cut, and answers don't come after that.
    pub fn cut(&mut self, now: Instant) {
        self.out.iter_mut().for_each(|r| r.due = now);
    }

    pub fn answered(&mut self, nonce: u64) {
        self.out.retain(|r| r.nonce != nonce);
    }

    fn room(&mut self, now: Instant, most: usize) -> bool {
        while self.sent.front().is_some_and(|t| now.duration_since(*t) >= WINDOW) {
            self.sent.pop_front();
        }
        self.sent.len() < most
    }

    /// Whether a request for suggestions may go out now. Counts it if so.
    pub fn spare(&mut self, now: Instant) -> bool {
        let ok = self.room(now, ALL);
        if ok {
            self.sent.push_back(now);
        }
        ok
    }

    /// The next request to send, if one is due.
    pub fn next(&mut self, now: Instant) -> Option<&Request> {
        if self.wake(now).is_none_or(|t| t > now) {
            return None;
        }
        self.sent.push_back(now);
        self.count += 1;
        let nonce = self.count;
        if let Some(i) = self.out.iter().position(|r| r.due <= now) {
            let r = &mut self.out[i];
            r.tries += 1;
            (r.nonce, r.due) = (nonce, now + Duration::from_secs(4 << r.tries));
            if r.tries >= TRIES {
                // Nobody answers. The next page of history may ask again.
                let r = self.out.remove(i);
                self.known.retain(|(g, u)| *g != r.guild || !r.users.contains(u));
                return None;
            }
            return self.out.get(i);
        }
        let guild = self.queue.last()?.0;
        let mut users = Vec::new();
        self.queue.retain(|(g, u)| {
            let take = *g == guild && users.len() < BATCH;
            if take {
                users.push(*u);
            }
            !take
        });
        self.out.push(Request { nonce, guild, users, tries: 0, due: now + Duration::from_secs(4) });
        self.out.last()
    }

    /// When `next` has something to send.
    pub fn wake(&mut self, now: Instant) -> Option<Instant> {
        let again = self.out.iter().map(|r| r.due).min();
        let first = if self.queue.is_empty() { again } else { Some(now) }?;
        let free = if self.room(now, PEOPLE) { now } else { self.sent[self.sent.len() - PEOPLE] + WINDOW };
        let apart = self.sent.back().map_or(now, |t| *t + GAP);
        Some(first.max(free).max(apart))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asks_once_in_batches() {
        let (mut a, t) = (Asker::default(), Instant::now());
        for u in 1..=150 {
            a.want(9, u);
            a.want(9, u);
        }
        let r = a.next(t).unwrap();
        assert_eq!((r.guild, r.users.len()), (9, 100));
        assert!(a.next(t).is_none());
        assert_eq!(a.next(t + GAP).unwrap().users.len(), 50);
        a.answered(1);
        a.answered(2);
        assert!(a.wake(t + WINDOW).is_none());
        a.want(9, 1);
        assert!(a.wake(t + WINDOW).is_none());
        a.renew(9, 1);
        assert_eq!(a.next(t + WINDOW).unwrap().users, [1]);
    }

    #[test]
    fn repeats_what_was_dropped() {
        let (mut a, t) = (Asker::default(), Instant::now());
        a.want(9, 1);
        a.next(t);
        assert!(a.next(t + Duration::from_secs(3)).is_none());
        assert_eq!(a.next(t + Duration::from_secs(4)).unwrap().users, [1]);
        // A late answer to the first one no longer counts, one to the second does.
        a.answered(1);
        assert!(a.wake(t).is_some());
        a.answered(2);
        assert!(a.wake(t).is_none());
        a.renew(9, 1);
        a.next(t + WINDOW);
        a.cut(t + WINDOW + GAP);
        assert!(a.next(t + WINDOW + GAP).is_some());
    }

    #[test]
    fn stays_under_the_limit() {
        let (mut a, t) = (Asker::default(), Instant::now());
        let mut sent: Vec<Instant> = Vec::new();
        for ms in (0..60_000).step_by(50) {
            let now = t + Duration::from_millis(ms);
            a.want(ms + 1, 1);
            if a.next(now).is_some() {
                sent.push(now);
            }
            if ms % 200 == 0 && a.spare(now) {
                sent.push(now);
            }
        }
        for w in sent.windows(12) {
            assert!(w[11] - w[0] >= WINDOW);
        }
        assert!(sent.len() > 50);
    }
}
