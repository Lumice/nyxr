//! Moving through the same lists the sidebar draws.

use crate::app::{Act, App, Place};
use crate::model::Id;

fn neighbour<T: Copy + PartialEq>(rows: &[T], here: T, previous: bool, keep: impl Fn(T) -> bool) -> Option<T> {
    let at = rows.iter().position(|&id| id == here).unwrap_or(0);
    let (before, after) = rows.split_at(at);
    let mut order = after.iter().chain(before).copied().filter(|&id| id != here && keep(id));
    if previous {
        order.next_back()
    } else {
        order.next()
    }
}

impl App {
    pub fn side_channels(&self) -> Vec<Id> {
        match self.place {
            Place::Favs => {
                let ch = &self.d.channels;
                self.d.prefs.channels.iter().map(|f| f.channel).filter(|c| ch.contains_key(c)).collect()
            }
            Place::Dms => self.d.dms(),
            Place::Guild(g) => {
                let call = self.voice.call.as_ref().map_or(0, |c| c.chan);
                self.d.sidebar_rows(g, &self.cfg.collapsed, self.chan, call)
            }
        }
    }

    pub fn step_channel(&mut self, previous: bool, unread: bool) {
        let channels = self.side_channels();
        let keep = |id| {
            self.d.channels.get(&id).is_some_and(|c| c.has_text() || c.is_forum())
                && (!unread || self.d.lit(id) || self.d.badge_mentions(id) > 0)
                && self.d.sees(id)
        };
        if let Some(id) = neighbour(&channels, self.chan, previous, keep) {
            self.act(Act::Open(id));
        } else if unread {
            self.say("No other unread channels here.");
        }
    }

    /// Keep the boundary from when the channel opened, even after the banner disappears.
    pub fn first_unread(&mut self) {
        let Some(log) = self.logs.get(&self.chan) else { return };
        let mark = log.mark;
        let i = log.msgs.partition_point(|m| m.id <= mark);
        if mark == 0 || i == log.msgs.len() && !log.newer {
            return self.say("No new messages here.");
        }
        let target = if i == 0 && log.more || i == log.msgs.len() { mark } else { log.msgs[i].id };
        self.act(Act::ToNew(target));
    }

    pub fn step_server(&mut self, previous: bool) {
        let places: Vec<_> =
            std::iter::once(Place::Dms).chain(self.d.guilds.iter().map(|g| Place::Guild(g.id))).collect();
        if let Some(p) = neighbour(&places, self.place, previous, |_| true) {
            self.act(Act::View(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn move_in_either_direction_skipping_the_current_channel() {
        let next = |at, back| neighbour(&[1, 2, 3, 4], at, back, |i| i != 2);
        assert_eq!(next(1, false), Some(3));
        assert_eq!(next(3, true), Some(1));
        assert_eq!(next(4, false), Some(1));
        assert_eq!(next(1, true), Some(4));
        assert_eq!(next(0, false), Some(1));
        assert_eq!(next(0, true), Some(4));
        assert_eq!(neighbour(&[1, 2], 1, false, |i| i == 1), None);
        assert_eq!(neighbour(&[], 1, true, |_| true), None);
    }
}
