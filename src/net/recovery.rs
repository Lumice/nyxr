//! Fluxer keeps a session for one minute. Replay skips live-only events,
//! and RESUMED repeats the last sequence instead of taking a new one.
use super::{dispatch, End, Frame, Session, Tx};
use std::time::{Duration, Instant, SystemTime};

const WINDOW: Duration = Duration::from_secs(60);

impl Session {
    pub(super) fn expired(&self, now: SystemTime) -> bool {
        self.lost.is_some_and(|t| now.duration_since(t).is_ok_and(|d| d >= WINDOW))
    }

    pub(super) fn close(&mut self, code: u16) -> End {
        match code {
            4004 => return End::Fatal,
            4010..=4012 => return End::Incompatible,
            4008 => return End::Limited,
            1000 | 1001 | 4007 => *self = Self::default(),
            _ => {}
        }
        End::Retry("connection lost".into())
    }

    pub(super) fn event(&mut self, f: Frame<'_>, ready: &mut bool, tx: &Tx) -> Result<(), End> {
        let bad = || End::Retry("incomplete update".into());
        let (Some(name), Some(d), Some(seq)) = (f.t.as_deref(), f.d, f.s) else {
            return Err(bad());
        };
        if let Some(last) = self.seq {
            if name == "RESUMED" {
                if *ready || seq < last {
                    return Err(bad());
                }
            } else if seq <= last {
                return Ok(());
            } else if *ready && seq != last + 1 {
                // Resume from the last good event, before acknowledging the gap.
                return Err(bad());
            }
        } else if name != "READY" || seq != 1 {
            return Err(bad());
        }
        // An old typing indicator is misleading after replay.
        if *ready || name != "TYPING_START" {
            dispatch(name, d.get(), tx, self);
        }
        if name == "READY" || name == "RESUMED" {
            if self.id.is_empty() {
                return Err(bad());
            }
            *ready = true;
            self.lost = None;
        }
        self.seq = Some(seq);
        Ok(())
    }
}

/// Leave room in the 600 commands per minute for heartbeats. Keep a small
/// burst for opening a server, but never flush a minute of work at once.
#[derive(Default)]
pub(super) struct Budget {
    sent: std::collections::VecDeque<Instant>,
}

impl Budget {
    pub(super) fn wait(&mut self, now: Instant) -> Option<Instant> {
        while self.sent.front().is_some_and(|t| now.duration_since(*t) >= Duration::from_secs(1)) {
            self.sent.pop_front();
        }
        (self.sent.len() >= 9).then(|| self.sent[0] + Duration::from_secs(1))
    }

    pub(super) fn sent(&mut self, now: Instant) {
        self.sent.push_back(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::Ev;
    use std::sync::{mpsc, Arc};

    #[test]
    fn backlog_waits_without_blocking_heartbeats() {
        let mut b = Budget::default();
        let now = Instant::now();
        for _ in 0..9 {
            assert_eq!(b.wait(now), None);
            b.sent(now);
        }
        let next = now + Duration::from_secs(1);
        assert_eq!(b.wait(now), Some(next));
        assert_eq!(b.wait(next), None);
    }

    #[test]
    fn replay_skips_live_only_events_but_a_live_gap_needs_resume() {
        let (send, received) = mpsc::channel();
        let tx: Tx = Arc::new(move |e| send.send(e).unwrap());
        let mut s = Session { id: "s".into(), seq: Some(5), ..Default::default() };
        let mut ready = false;
        let mut feed = |name, seq| {
            let frame = format!(r#"{{"op":0,"t":"{name}","s":{seq},"d":{{"id":"3"}}}}"#);
            s.event(serde_json::from_str(&frame).unwrap(), &mut ready, &tx)
        };
        assert!(feed("TYPING_START", 6).is_ok());
        assert!(feed("MESSAGE_DELETE", 9).is_ok());
        assert!(feed("MESSAGE_DELETE", 9).is_ok());
        assert!(feed("RESUMED", 9).is_ok());
        assert!(feed("MESSAGE_DELETE", 11).is_err());
        assert_eq!(s.seq, Some(9));
        assert!(matches!(received.try_recv(), Ok(Ev::Delete { .. })));
        assert!(matches!(received.try_recv(), Ok(Ev::Resumed)));
        assert!(received.try_recv().is_err());
    }

    #[test]
    fn a_broken_ready_cannot_open_an_empty_account() {
        let mut s = Session::default();
        let mut ready = false;
        let f = serde_json::from_str(r#"{"op":0,"t":"READY","s":1,"d":{}}"#).unwrap();
        let tx: Tx = Arc::new(|_| panic!("bad account"));
        assert!(s.event(f, &mut ready, &tx).is_err());
        assert!(!ready && s.seq.is_none());
    }

    #[test]
    fn reconnect_only_while_possible() {
        let now = SystemTime::now();
        let mut s = Session { id: "s".into(), seq: Some(5), lost: Some(now), ..Default::default() };
        assert!(!s.expired(now + Duration::from_secs(59)));
        assert!(s.expired(now + Duration::from_secs(3600)));
        assert!(matches!(s.close(4004), End::Fatal));
        assert!(matches!(s.close(4012), End::Incompatible));
        assert!(matches!(s.close(4008), End::Limited));
        assert!(matches!(s.close(4009), End::Retry(_)));
        assert_eq!(s.seq, Some(5));
        assert!(matches!(s.close(4007), End::Retry(_)));
        assert_eq!(s.seq, None);
    }
}
