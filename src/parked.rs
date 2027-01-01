//! What stays of an account while another one is in use, so that going back to it shows
//! at once what was there. Until its connection is up again, this is as good as after a
//! lost connection: `App::ready` puts everything right.
use crate::accounts::{Key, Known};
use crate::app::*;
use crate::images::Store;
use crate::model::Id;
use crate::net::Http;

/// How many accounts are kept this way. Those left first are dropped.
const MOST: usize = 3;
/// Members of a server that are kept. Names of more come again as they are needed.
const MEMBERS: usize = 5000;

pub struct Parked {
    key: Key,
    http: Http,
    d: Data,
    told: crate::mark::Told,
    place: Place,
    chan: Id,
    log: Option<Log>,
    pics: Store,
    side: f32,
    rail: f32,
}

#[derive(Default)]
pub struct Lot(Vec<Parked>);

impl Lot {
    /// Forgets those that were signed out or whose session ended.
    pub fn only(&mut self, known: &[Known]) {
        self.0.retain(|p| known.iter().any(|a| a.key == p.key && !a.ended));
    }

    pub fn take(&mut self, key: &Key) -> Option<Parked> {
        let i = self.0.iter().position(|p| p.key == *key)?;
        Some(self.0.remove(i))
    }
}

impl Parked {
    /// A handle for a new connection to the same server.
    pub fn http(&self) -> Http {
        self.http.again()
    }
}

impl App {
    /// Puts aside what is on show. Only for an account that is on its way out.
    pub fn park(&mut self) {
        let Some(key) = self.cfg.accounts.active.clone() else { return };
        if self.screen != Screen::Main || self.d.me.id != key.user {
            return;
        }
        let mut d = std::mem::take(&mut self.d);
        let me = d.me.id;
        d.voices.retain(|_, v| v.user_id != me);
        d.audience = None;
        for g in d.guilds.iter_mut().filter(|g| g.members.len() > MEMBERS) {
            g.members.retain(|u, _| *u == me);
        }
        let mut log = self.logs.remove(&self.chan);
        log = log.take_if(|l| l.doubt());
        let p = Parked {
            key,
            http: self.net.http.again(),
            d,
            told: std::mem::take(&mut self.told),
            place: self.place,
            chan: self.chan,
            log,
            pics: self.imgs.stills(&self.band.faces),
            side: self.side_scroll,
            rail: self.rail_scroll,
        };
        let lot = &mut self.parked.0;
        lot.retain(|o| o.key != p.key);
        lot.push(p);
        if lot.len() > MOST {
            lot.remove(0);
        }
    }

    /// Shows an account the way it was left, with what its other connection heard since.
    pub fn unpark(&mut self, p: Parked) {
        self.d = p.d;
        self.beside.freshen(&p.key, &mut self.d);
        self.d.streamer = self.cfg.streamer;
        (self.told, self.place) = (p.told, p.place);
        (self.side_scroll, self.rail_scroll) = (p.side, p.rail);
        self.imgs.adopt(p.pics);
        self.screen = Screen::Main;
        self.load_drafts();
        if self.d.channels.contains_key(&p.chan) {
            self.logs.extend(p.log.map(|l| (p.chan, l)));
            self.open(p.chan);
        }
        self.all();
    }
}
