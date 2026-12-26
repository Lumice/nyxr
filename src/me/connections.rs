//! Linked accounts and verified domains. These have their own visibility
//! rules, independent of which apps have permission to access the account.
use super::*;

const PATH: &str = "/users/@me/connections";
const AUDIENCES: [(u8, &str); 5] = [
    (0, "Hidden"),
    (2, "Friends"),
    (4, "People from shared servers"),
    (6, "Friends and shared servers"),
    (1, "Everyone who sees your profile"),
];

#[derive(Default, serde::Deserialize)]
#[serde(default)]
pub struct Link {
    #[serde(deserialize_with = "nul")]
    id: String,
    #[serde(rename = "type", deserialize_with = "nul")]
    kind: String,
    #[serde(deserialize_with = "nul")]
    name: String,
    #[serde(deserialize_with = "nul")]
    verified: bool,
    #[serde(deserialize_with = "crate::reply::flags")]
    visibility_flags: Option<u8>,
}

#[derive(Clone, Copy, Debug)]
pub enum Action {
    Who(usize),
    Set(usize, u8),
    Remove(usize, bool),
}

impl Link {
    fn path(&self) -> Option<String> {
        if !matches!(self.kind.as_str(), "bsky" | "domain" | "oauth") || matches!(self.id.as_str(), "" | "." | "..") {
            return None;
        }
        Some(format!("{PATH}/{}/{}", self.kind, crate::net::enc(&self.id)))
    }

    fn visibility(&self) -> &'static str {
        if !self.verified {
            return "Unverified";
        }
        let Some(flags) = self.visibility_flags else { return "Visibility unknown" };
        let rule = if flags & 1 != 0 { 1 } else { flags & 6 };
        AUDIENCES.iter().find(|(value, _)| *value == rule).map_or("Hidden", |a| a.1)
    }
}

impl App {
    pub(super) fn fetch_connections(&self) {
        self.net.job(|h| Some(Ev::Connections(h.get(PATH))));
    }

    pub(super) fn connections_listing(&self) -> Listing {
        if self.cfg.streamer || self.d.me.claimed == Some(false) {
            return ("Linked accounts are hidden.".into(), vec![], vec![]);
        }
        let mut rows = vec![];
        let mut buttons = vec![("Refresh", Act::Settings(Page::Connections))];
        let message = match &self.connections {
            None => "Loading",
            Some(Err(e)) => e,
            Some(Ok(list)) => {
                if list.len() < 20 {
                    buttons.push(("Add on Fluxer", Act::Url(self.net.http.web.clone())));
                }
                if list.is_empty() {
                    rows.push(crate::admin::heading("No linked accounts."));
                }
                for (i, l) in list.iter().enumerate() {
                    let mut row = Line {
                        text: if l.name.is_empty() { "Unknown account".into() } else { l.name.clone() },
                        sub: l.visibility().into(),
                        ..Default::default()
                    };
                    if l.path().is_some() {
                        if l.verified && l.visibility_flags.is_some() {
                            row.acts.push(("Visibility", Act::LinkAccount(Action::Who(i))));
                        }
                        row.acts.push(("Remove", Act::LinkAccount(Action::Remove(i, false))));
                    }
                    rows.push(row);
                }
                if list.len() < 20 {
                    rows.push(Line {
                        text: "In Fluxer, open Settings then Connections.".into(),
                        col: Some(self.theme.colors.muted),
                        ..Default::default()
                    });
                }
                ""
            }
        };
        if !message.is_empty() {
            rows.push(Line { text: message.into(), ..Default::default() });
        }
        ("Linked accounts".into(), buttons, rows)
    }

    pub fn link_account(&mut self, action: Action) {
        if self.cfg.streamer || self.d.me.claimed == Some(false) {
            return;
        }
        let Some(Ok(links)) = &self.connections else { return };
        let index = match action {
            Action::Who(i) | Action::Set(i, _) | Action::Remove(i, _) => i,
        };
        let Some(link) = links.get(index) else { return };
        let Some(path) = link.path() else { return };
        let (x, y) = self.mouse;
        let (method, body) = match action {
            Action::Who(i) => {
                let items = AUDIENCES
                    .into_iter()
                    .map(|(flags, label)| (label.into(), Act::LinkAccount(Action::Set(i, flags))))
                    .collect();
                return self.over(Popup::Menu { x, y, items });
            }
            Action::Set(_, flags) => ("PATCH", Some(json!({"visibility_flags":flags}))),
            Action::Remove(i, false) => {
                let items = vec![
                    (format!("Remove {}?", link.name), Act::LinkAccount(Action::Remove(i, true))),
                    ("Cancel".into(), Act::Close),
                ];
                return self.over(Popup::Menu { x, y, items });
            }
            Action::Remove(_, true) => ("DELETE", None),
        };
        self.connections = None;
        self.net.job(move |h| {
            let result = h.call(method, &path, body).and_then(|_| h.get(PATH));
            Some(Ev::Connections(result))
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn connection_ids_stay_in_one_path_segment() {
        let link: Link =
            serde_json::from_value(json!({"type":"oauth","id":"a:b/c?","visibility_flags":"7","verified":true}))
                .unwrap();
        assert_eq!(link.path().unwrap(), "/users/@me/connections/oauth/a%3Ab%2Fc%3F");
        assert_eq!(link.visibility(), "Everyone who sees your profile");
        assert!(Link { id: "..".into(), ..link }.path().is_none());
    }
}
