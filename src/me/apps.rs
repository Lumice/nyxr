//! Apps that have permission to use this account.
use super::*;

const LIST: &str = "/oauth2/@me/authorizations";

#[derive(serde::Deserialize, Default)]
#[serde(default)]
pub struct Grant {
    #[serde(deserialize_with = "nul")]
    application: Application,
    #[serde(deserialize_with = "nul")]
    scopes: Vec<String>,
    #[serde(deserialize_with = "nul")]
    authorized_at: String,
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct Application {
    #[serde(deserialize_with = "oid")]
    id: Id,
    #[serde(deserialize_with = "nul")]
    name: String,
}

impl Application {
    fn label(&self) -> &str {
        if self.name.is_empty() {
            "Unknown app"
        } else {
            &self.name
        }
    }
}

fn permission(scope: &str) -> &str {
    match scope {
        "identify" => "See your basic profile",
        "email" => "See your email address",
        "guilds" => "See which servers you belong to",
        "connections" => "See your linked accounts",
        "bot" => "Add a bot to a server",
        other => other,
    }
}

impl App {
    pub(super) fn apps_listing(&self) -> Listing {
        let mut rows = Vec::new();
        let mut buttons = vec![];
        let message = if self.cfg.streamer {
            "Apps are hidden in streamer mode"
        } else {
            buttons.push(("Refresh", Act::Settings(Page::Apps)));
            match &self.grants {
                None => "Loading",
                Some(Err(e)) => e.as_str(),
                Some(Ok(list)) if list.is_empty() => "No apps have access to your account.",
                Some(Ok(list)) => {
                    for grant in list {
                        let app = &grant.application;
                        let mut row = Line {
                            text: app.label().into(),
                            sub: iso_secs(&grant.authorized_at)
                                .map(|t| format!("Since {}", crate::date(t)))
                                .unwrap_or_default(),
                            ..Default::default()
                        };
                        if app.id != 0 {
                            row.acts.push(("Revoke access", Act::RevokeApp(app.id, false)));
                        }
                        rows.push(row);
                        for scope in &grant.scopes {
                            rows.push(Line {
                                text: format!("    {}", permission(scope)),
                                col: Some(self.theme.colors.muted),
                                ..Default::default()
                            });
                        }
                    }
                    ""
                }
            }
        };
        if !message.is_empty() {
            rows.push(Line { text: message.into(), ..Default::default() });
        }
        ("Authorized apps".into(), buttons, rows)
    }

    pub(super) fn fetch_apps(&self) {
        self.net.job(|h| Some(Ev::Apps(h.get(LIST))));
    }

    pub fn revoke_app(&mut self, id: Id, confirmed: bool) {
        let Some(Ok(list)) = &self.grants else { return };
        let Some(grant) = list.iter().find(|g| g.application.id == id) else { return };
        if self.cfg.streamer || id == 0 {
            return;
        }
        if !confirmed {
            let (x, y) = self.mouse;
            let question = format!("Revoke access for {}?", grant.application.label());
            let items = vec![(question, Act::RevokeApp(id, true)), ("Cancel".into(), Act::Close)];
            return self.over(Popup::Menu { x, y, items });
        }
        self.grants = None;
        self.net.job(move |h| {
            let body = json!({"application_ids": [id.to_string()]});
            let result = h.call("POST", "/oauth2/@me/authorizations/revoke", Some(body));
            Some(match result {
                Ok(_) => Ev::Apps(h.get(LIST)),
                Err(e) => Ev::Apps(Err(format!("Could not revoke access. Refresh to try again. {e}"))),
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grants_keep_unfamiliar_permissions_and_tolerate_missing_details() {
        let grant: Grant = serde_json::from_value(json!({
            "application": {"id": "41", "name": null}, "scopes": ["guilds", "new.scope"], "authorized_at": null
        }))
        .unwrap();
        assert_eq!(grant.application.id, 41);
        assert_eq!(grant.application.label(), "Unknown app");
        assert_eq!(permission(&grant.scopes[0]), "See which servers you belong to");
        assert_eq!(permission(&grant.scopes[1]), "new.scope");
        let blank: Grant = serde_json::from_value(json!({"application": null, "scopes": null})).unwrap();
        assert_eq!(blank.application.id, 0);
    }
}
