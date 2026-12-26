//! Fluxer returns the owner's badges even when nobody else can see them.
use super::*;
use serde::Deserialize;

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Badge {
    #[serde(deserialize_with = "nul")]
    key: String,
    #[serde(deserialize_with = "nul")]
    label: String,
    hidden: Option<bool>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Preview {
    #[serde(deserialize_with = "nul")]
    own_badges: Vec<Badge>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Saved {
    hidden_profile_badges: Option<Vec<String>>,
    #[serde(deserialize_with = "nul")]
    premium_badge_masked: bool,
}

impl Saved {
    fn locked(&self, key: &str) -> bool {
        self.hidden_profile_badges.as_ref().is_none_or(|hidden| {
            key == "visionary_number" && (self.premium_badge_masked || hidden.iter().any(|k| k == "visionary"))
        })
    }

    fn patch(self, key: String, hide: bool) -> Result<Value, String> {
        if self.locked(&key) {
            return Err("Refresh to see your current badges.".into());
        }
        let mut hidden = self.hidden_profile_badges.unwrap_or_default();
        hidden.retain(|k| *k != key);
        if hide {
            hidden.push(key);
        }
        if hidden.len() > 1008 {
            return Err("Show another badge before hiding this one.".into());
        }
        Ok(json!({"hidden_profile_badges": hidden}))
    }
}

pub struct List {
    badges: Vec<Badge>,
    saved: Saved,
}

fn load(h: &crate::net::Http, change: Option<(String, bool)>) -> Result<List, String> {
    // The full hidden list replaces the old one. Keep keys that aren't in the
    // preview, including other badges hidden from another client.
    #[derive(Deserialize)]
    struct Owner {
        #[serde(flatten)]
        account: Account,
        #[serde(flatten)]
        saved: Saved,
    }
    let Owner { account, mut saved } = h.get("/users/@me")?;
    if !account.may_customize(h) {
        return Err("Badges are unavailable for this account.".into());
    }
    if let Some((key, hide)) = change {
        let bytes = h.call("PATCH", "/users/@me", Some(saved.patch(key, hide)?))?;
        saved = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    }
    let bytes = h.call("POST", "/users/@me/profile-badges/preview", Some(json!({})))?;
    let preview: Preview = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    Ok(List { badges: preview.own_badges, saved })
}

impl App {
    pub fn profile_badges(&mut self, index: Option<usize>) {
        if self.cfg.streamer {
            return;
        }
        let change = if let Some(i) = index {
            let Some(Ok(list)) = &self.profile_badges else { return };
            let Some(b) = list.badges.get(i) else { return };
            if b.key.is_empty() || list.saved.locked(&b.key) {
                return;
            }
            b.hidden.map(|hidden| (b.key.clone(), !hidden))
        } else {
            None
        };
        self.profile_badges = None;
        self.net.job(move |h| Some(Ev::ProfileBadges(load(h, change))));
    }

    pub(super) fn badge_listing(&self) -> Listing {
        if self.cfg.streamer {
            return ("Badges are hidden in streamer mode.".into(), vec![], vec![]);
        }
        let mut rows = Vec::new();
        let message = match &self.profile_badges {
            None => "Loading",
            Some(Err(e)) => e,
            Some(Ok(list)) if list.badges.is_empty() => "No badges yet.",
            Some(Ok(list)) => {
                for (i, b) in list.badges.iter().enumerate() {
                    let locked = list.saved.locked(&b.key);
                    let can_change = !locked && !b.key.is_empty() && b.hidden.is_some();
                    rows.push(Line {
                        text: if b.label.is_empty() { b.key.clone() } else { b.label.clone() },
                        sub: if locked { "Unavailable".into() } else { String::new() },
                        on: b.hidden.map(|hidden| !hidden && !locked),
                        main: can_change.then_some(Act::ShowBadge(i)),
                        ..Default::default()
                    });
                }
                ""
            }
        };
        if !message.is_empty() {
            rows.push(Line { text: message.into(), ..Default::default() });
        }
        ("Show on my profile".into(), vec![("Refresh", Act::Settings(Page::ProfileBadges))], rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hiding_a_badge_preserves_unlisted_keys() {
        let saved =
            Saved { hidden_profile_badges: Some(vec!["custom:8".into(), "visionary".into()]), ..Default::default() };
        assert!(saved.locked("visionary_number"));
        assert_eq!(
            saved.patch("partner".into(), true).unwrap(),
            json!({"hidden_profile_badges":["custom:8","visionary","partner"]})
        );
        assert!(Saved::default().patch("partner".into(), false).is_err());
    }
}
