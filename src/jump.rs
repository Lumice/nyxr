//! Fluxer's own links: recognised in messages, shown by what they lead to,
//! and opened here instead of in a browser.

use crate::app::*;
use crate::model::*;
use crate::net::Ev;
use crate::text::{self, Span};
use serde_json::Value;

/// Where Fluxer serves its web app, apart from an instance's own address.
const OFFICIAL: [&str; 6] =
    ["fluxer.com", "canary.fluxer.com", "web.fluxer.app", "web.canary.fluxer.app", "fluxer.app", "canary.fluxer.app"];

/// The permission to see a channel.
const VIEW: u8 = 10;

#[derive(Debug, PartialEq)]
pub enum Target {
    Guild(Id),
    Dms,
    /// A channel, thread, post or direct message, and a message in it or 0.
    Chan {
        guild: Id,
        chan: Id,
        msg: Id,
    },
    User(Id),
}

/// `host` or `host:port` of an address, lower case, without the usual port.
/// None for anything that isn't a web address or that hides where it goes.
fn host_and_path(url: &str) -> Option<(String, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let usual = match scheme.to_ascii_lowercase().as_str() {
        "https" => ":443",
        "http" => ":80",
        _ => return None,
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    // A name before "@" is not the host, and browsers read "\" as "/".
    if host.contains('@') || url.contains('\\') {
        return None;
    }
    let host = host.to_ascii_lowercase();
    Some((host.strip_suffix(usual).unwrap_or(&host).to_string(), path))
}

/// The hosts whose links belong to the instance, from its discovery document.
pub fn hosts(discovery: &Value, instance: &str) -> Vec<String> {
    let own = |k: &str| discovery["endpoints"][k].as_str();
    let mine = [own("webapp"), own("marketing"), Some(instance)];
    let mut v: Vec<String> = mine.into_iter().flatten().filter_map(|u| Some(host_and_path(u)?.0)).collect();
    // Someone else's instance doesn't answer for the official one.
    if discovery["features"]["self_hosted"] == false {
        v.extend(OFFICIAL.map(String::from));
    }
    v.retain(|h| !h.is_empty());
    v
}

/// What a link leads to, if it is one of Fluxer's to a place or a person.
pub fn parse(url: &str, hosts: &[String]) -> Option<Target> {
    let path = match url.strip_prefix("fluxer:") {
        Some(p) => p.trim_start_matches('/').trim_start_matches("-/"),
        None => {
            let (host, path) = host_and_path(url)?;
            if !hosts.contains(&host) {
                return None;
            }
            path
        }
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let seg: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let id =
        |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<Id>().ok()).flatten().filter(|i| *i != 0);
    let chan = |guild, c: &str, m: Option<&&str>| {
        let msg = match m {
            Some(m) => id(m)?,
            None => 0,
        };
        Some(Target::Chan { guild, chan: id(c)?, msg })
    };
    match seg.as_slice() {
        ["users", u] => Some(Target::User(id(u)?)),
        ["channels", "@me"] => Some(Target::Dms),
        ["channels", "@me" | "@favorites", c] => chan(0, c, None),
        ["channels", "@me" | "@favorites", c, m] => chan(0, c, Some(m)),
        ["channels", g] => Some(Target::Guild(id(g)?)),
        ["channels", g, c] => chan(id(g)?, c, None),
        ["channels", g, c, m] => chan(id(g)?, c, Some(m)),
        // The address while a thread is open beside its channel.
        ["channels", g, c, "threads", t] => id(c).and(chan(id(g)?, t, None)),
        ["channels", g, c, "threads", t, m] => id(c).and(chan(id(g)?, t, Some(m))),
        _ => None,
    }
}

impl Data {
    /// Whether this account can look into a channel.
    pub(crate) fn sees(&self, chan: Id) -> bool {
        self.channels.contains_key(&chan) && self.can_in(chan, VIEW)
    }

    /// What stands in a message for a bare link to a channel or message, as
    /// Fluxer writes it. None leaves the address as it is.
    pub fn link_label(&self, url: &str) -> Option<String> {
        let Target::Chan { chan, msg, .. } = parse(url, &self.hosts)? else { return None };
        if !self.sees(chan) {
            return Some("No access".into());
        }
        let c = &self.channels[&chan];
        let guild = self.guild(c.guild_id).map(|g| g.name.as_str());
        let name = match guild {
            Some(_) => format!("{}{}", c.mark(), self.chan_name(chan)),
            None if c.kind == 999 => self.chan_name(chan),
            None => format!("@{}", self.chan_name(chan)),
        };
        Some(match (guild, msg) {
            (Some(g), 0) => format!("{g} \u{203a} {name}"),
            (Some(g), _) => format!("{g} \u{203a} message"),
            (None, 0) => name,
            (None, _) => format!("{name} \u{203a} message"),
        })
    }
}

impl App {
    /// The address Fluxer gives for a channel, thread or post.
    pub fn channel_link(&self, chan: Id) -> String {
        let g = match self.guild_of(chan) {
            0 => "@me".into(),
            g => g.to_string(),
        };
        format!("{}/channels/{g}/{chan}", self.net.http.web)
    }

    /// Whether a click on this address is answered here and not by a browser.
    pub fn own_link(&self, url: &str) -> bool {
        match parse(url, &self.d.hosts) {
            // A link channel or a category can't be shown here.
            Some(Target::Chan { chan, .. }) => {
                !self.d.sees(chan) || self.d.channels.get(&chan).is_some_and(|c| c.has_text() || c.is_forum())
            }
            Some(_) => true,
            None => url.starts_with("fluxer:"),
        }
    }

    pub fn follow_link(&mut self, url: &str) {
        const NONE: &str = "You don't have access to that, or it is gone.";
        match parse(url, &self.d.hosts) {
            None => self.say("nyxr can't open that link yet."),
            Some(Target::Dms) => self.act(Act::View(Place::Dms)),
            Some(Target::User(u)) => self.act(Act::FullProfile(u)),
            Some(Target::Guild(g)) if self.d.guild(g).is_some() => {
                (self.popup, self.under) = (None, None);
                self.act(Act::View(Place::Guild(g)));
            }
            Some(Target::Guild(_)) => self.say(NONE),
            Some(Target::Chan { guild, chan, msg }) => {
                if self.d.sees(chan) {
                    if msg != 0 && self.d.channels.get(&chan).is_some_and(|c| c.has_text()) {
                        self.act(Act::Goto(chan, msg));
                    } else {
                        self.open(chan);
                    }
                } else if !self.d.channels.contains_key(&chan) && self.d.guild(guild).is_some_and(|g| g.threads) {
                    // Perhaps a thread that isn't followed.
                    self.fetch_thread(chan, msg, false);
                } else {
                    self.say(NONE);
                }
            }
        }
    }

    /// Whether a link leads to a place that is already in the lists.
    pub fn only_moves(&self, url: &str) -> bool {
        match parse(url, &self.d.hosts) {
            Some(Target::Dms) => true,
            Some(Target::Guild(g)) => self.d.guild(g).is_some(),
            Some(Target::Chan { chan, .. }) => {
                self.d.sees(chan) && self.d.channels.get(&chan).is_some_and(|c| c.has_text() || c.is_forum())
            }
            _ => false,
        }
    }

    /// Asks once for threads that messages link to, so their names can show.
    pub fn links_seen<'a>(&mut self, msgs: impl Iterator<Item = &'a str>) {
        for src in msgs.filter(|s| s.contains("/channels/")) {
            for url in text::parse(src).into_iter().flat_map(|b| b.runs).filter_map(|r| match r.span {
                Some(Span::Link(u)) => Some(u),
                _ => None,
            }) {
                let Some(Target::Chan { guild, chan, .. }) = parse(&url, &self.d.hosts) else { continue };
                let unknown = !self.d.channels.contains_key(&chan) && self.d.guild(guild).is_some_and(|g| g.threads);
                if unknown && self.linked.len() < 100 && self.linked.insert(chan) {
                    self.net.job(move |h| {
                        let c = h.get::<Channel>(&format!("/channels/{chan}")).ok()?;
                        c.is_thread().then(|| Ev::Linked(Box::new(c)))
                    });
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn official() -> Vec<String> {
        let d = json!({"endpoints": {"webapp": "https://web.fluxer.app", "marketing": "https://fluxer.com"},
            "features": {"self_hosted": false}});
        hosts(&d, "https://fluxer.com")
    }

    fn chan(guild: Id, chan: Id, msg: Id) -> Option<Target> {
        Some(Target::Chan { guild, chan, msg })
    }

    #[test]
    fn every_form_of_link() {
        let h = official();
        for host in OFFICIAL {
            assert_eq!(parse(&format!("https://{host}/channels/1/2/3"), &h), chan(1, 2, 3), "{host}");
        }
        let at = |p: &str| parse(&format!("https://fluxer.com{p}"), &h);
        assert_eq!(at("/channels/1"), Some(Target::Guild(1)));
        assert_eq!(at("/channels/1/2"), chan(1, 2, 0));
        assert_eq!(at("/channels/1/2/"), chan(1, 2, 0));
        assert_eq!(at("/channels/1/2/3?x=1#y"), chan(1, 2, 3));
        assert_eq!(at("/channels/1/2/threads/4"), chan(1, 4, 0));
        assert_eq!(at("/channels/1/2/threads/4/5"), chan(1, 4, 5));
        assert_eq!(at("/channels/@me"), Some(Target::Dms));
        assert_eq!(at("/channels/@me/2"), chan(0, 2, 0));
        assert_eq!(at("/channels/@me/2/3"), chan(0, 2, 3));
        assert_eq!(at("/channels/@favorites/2/3"), chan(0, 2, 3));
        assert_eq!(at("/users/7"), Some(Target::User(7)));
        assert_eq!(parse("HTTPS://Fluxer.COM:443/channels/1/2", &h), chan(1, 2, 0));
        assert_eq!(parse("fluxer://channels/1/2/3", &h), chan(1, 2, 3));
        assert_eq!(parse("fluxer://-/channels/@me/2", &h), chan(0, 2, 0));
        assert_eq!(parse("fluxer://users/7", &h), Some(Target::User(7)));
        for other in ["/invite/abc", "/theme/1", "/channels/@explore", "/channels/1/members", "/channels/1/2/3/4", "/"]
        {
            assert_eq!(at(other), None, "{other}");
        }
    }

    #[test]
    fn look_alikes_are_not_fluxer() {
        let h = official();
        for url in [
            "https://fluxer.com.example.org/channels/1/2",
            "https://evilfluxer.com/channels/1/2",
            "https://web.fluxer.com/channels/1/2",
            "https://fluxer.co/channels/1/2",
            "https://fluxer.com./channels/1/2",
            "https://fluxer.com:8443/channels/1/2",
            "https://fluxer.com@example.org/channels/1/2",
            "https://example.org/fluxer.com/channels/1/2",
            "https://example.org/?u=https://fluxer.com/channels/1/2",
            "https://example.org#@fluxer.com/channels/1/2",
            "https://example.org\\@fluxer.com/channels/1/2",
            "ftp://fluxer.com/channels/1/2",
            "fluxer.com/channels/1/2",
        ] {
            assert_eq!(parse(url, &h), None, "{url}");
        }
    }

    #[test]
    fn other_instances_keep_to_themselves() {
        let d = json!({"endpoints": {"webapp": "http://chat.example:8080"}, "features": {"self_hosted": true}});
        let h = hosts(&d, "http://chat.example:8080");
        assert_eq!(parse("http://chat.example:8080/channels/1/2", &h), chan(1, 2, 0));
        assert_eq!(parse("http://chat.example/channels/1/2", &h), None);
        assert_eq!(parse("https://fluxer.com/channels/1/2", &h), None);
    }

    #[test]
    fn labels_say_where_a_link_leads() {
        let mut d = Data { hosts: official(), me: User { id: 9, ..Default::default() }, ..Default::default() };
        let role = Role { id: 1, permissions: 1 << VIEW, ..Default::default() };
        d.guilds.push(Guild {
            id: 1,
            owner: 0,
            name: "Relay".into(),
            icon: String::new(),
            roles: [(1, role)].into(),
            emojis: vec![],
            stickers: vec![],
            members: [(9, Member::default().into())].into(),
            threads: true,
            joined: 0,
            ..Default::default()
        });
        d.channels.insert(2, Channel { id: 2, guild_id: 1, name: "general".into(), ..Default::default() });
        let mut hidden = Channel { id: 3, guild_id: 1, name: "staff".into(), ..Default::default() };
        hidden.permission_overwrites.push(Overwrite { id: 1, deny: 1 << VIEW, ..Default::default() });
        d.channels.insert(3, hidden);
        let mut dm = Channel { id: 4, kind: 1, ..Default::default() };
        dm.recipients.push(User { id: 5, username: "mira".into(), ..Default::default() });
        d.users.insert(5, dm.recipients[0].clone());
        d.channels.insert(4, dm);
        let l = |p: &str| d.link_label(&format!("https://fluxer.com{p}"));
        assert_eq!(l("/channels/1/2").as_deref(), Some("Relay \u{203a} #general"));
        assert_eq!(l("/channels/1/2/8").as_deref(), Some("Relay \u{203a} message"));
        assert_eq!(l("/channels/@me/4").as_deref(), Some("@mira"));
        assert_eq!(l("/channels/@me/4/8").as_deref(), Some("@mira \u{203a} message"));
        assert_eq!(l("/channels/1/3").as_deref(), Some("No access"));
        assert_eq!(l("/channels/1/99").as_deref(), Some("No access"));
        assert_eq!(l("/users/5"), None);
        assert_eq!(l("/channels/1"), None);
        assert_eq!(d.link_label("https://fluxer.com.example.org/channels/1/2"), None);
    }
}
