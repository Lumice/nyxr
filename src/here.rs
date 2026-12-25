//! The own profile in one server: a nickname and, where the account may have
//! them, its own picture, banner, pronouns, colour and about text there.

use crate::admin::OWN_NICK;
use crate::app::*;
use crate::me::Page;
use crate::model::*;
use crate::net::Ev;
use serde_json::{json, Value};

/// Who the instance lets set a banner, colour and about text per server: the
/// traits an account needs, in any of these sets. None where it doesn't say.
pub fn gate(limits: &Value) -> Option<Vec<Vec<String>>> {
    let rules = limits["rules"].as_array()?;
    let allows = |r: &&Value| {
        let guilds = r["filters"]["guildFeatures"].as_array().is_some_and(|f| !f.is_empty());
        !guilds && r["overrides"]["feature_per_guild_profiles"].as_u64().is_some_and(|n| n > 0)
    };
    let traits = |r: &Value| {
        let all = r["filters"]["traits"].as_array();
        all.into_iter().flatten().filter_map(|t| t.as_str()).map(str::to_lowercase).collect()
    };
    Some(rules.iter().filter(allows).map(traits).collect())
}

pub fn passes(gate: &Option<Vec<Vec<String>>>, traits: &[String]) -> bool {
    let has = |want: &String| traits.iter().any(|t| t.eq_ignore_ascii_case(want));
    gate.as_ref().is_none_or(|sets| sets.iter().any(|set| set.iter().all(has)))
}

/// What Fluxer has of the own profile, everywhere and in one server.
pub struct Mine {
    pub account: Account,
    pub there: Profile,
}

impl App {
    pub fn fetch_here(&self, guild: Id, say: &'static str) {
        let me = self.d.me.id;
        self.net.side(move |h| {
            let mine = h.get::<Account>("/users/@me").and_then(|account| {
                let there = h.get::<Profile>(&format!("/users/{me}/profile?guild_id={guild}"))?;
                Ok(Box::new(Mine { account, there }))
            });
            Some(Ev::MineHere(guild, mine, say))
        });
    }

    /// The menu entry that leads to the form.
    pub fn here_items(&self, guild: Id) -> Vec<(String, Act)> {
        vec![("Edit my profile here".into(), Act::Settings(Page::Here(guild)))]
    }

    /// Changes something of the own profile in a server, then reads it anew.
    pub fn patch_here(&self, guild: Id, body: Value, say: &'static str) {
        self.net.side(move |h| {
            let path = format!("/guilds/{guild}/members/@me");
            Some(Ev::HereSaved(guild, h.call("PATCH", &path, Some(body)).map(|_| say)))
        });
    }

    pub fn may_nick(&self, guild: Id) -> bool {
        self.d.can(guild, OWN_NICK)
    }

    pub fn here_picture(&mut self, which: &'static str, guild: Id, v: Value) {
        self.say("Changing your profile");
        let mut b = json!({});
        b[which] = v;
        self.patch_here(guild, b, "Profile changed.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_instance_says_who_may() {
        let limits = json!({"rules": [
            {"id": "default", "overrides": {"max_guilds": 100}},
            {"id": "plus", "filters": {"traits": ["premium"]}, "overrides": {"feature_per_guild_profiles": 1}},
            {"id": "big", "filters": {"guildFeatures": ["X"]}, "overrides": {"feature_per_guild_profiles": 1}},
        ]});
        let g = gate(&limits);
        assert!(!passes(&g, &[]));
        assert!(passes(&g, &["PREMIUM".into()]));
        let all = gate(&json!({"rules": [{"id": "default", "overrides": {"feature_per_guild_profiles": 1}}]}));
        assert!(passes(&all, &[]));
        assert!(passes(&gate(&Value::Null), &[]));
    }
}
