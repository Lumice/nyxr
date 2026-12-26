//! Where the account is signed in. Fluxer handles verification for remote sign-out.

use crate::admin::Line;
use crate::app::*;
use crate::me::Page;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;

mod confirm;
pub use confirm::{Action, Confirm};

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Device {
    #[serde(deserialize_with = "nul")]
    id_hash: String,
    #[serde(deserialize_with = "nul")]
    client_info: Info,
    #[serde(deserialize_with = "nul")]
    masked_ip: String,
    #[serde(deserialize_with = "nul")]
    approx_last_used_at: String,
    #[serde(deserialize_with = "nul")]
    current: Option<bool>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Info {
    #[serde(deserialize_with = "nul")]
    platform: String,
    #[serde(deserialize_with = "nul")]
    os: String,
    #[serde(deserialize_with = "nul")]
    browser: String,
    #[serde(deserialize_with = "nul")]
    device: String,
    #[serde(deserialize_with = "nul")]
    location: Location,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Location {
    #[serde(deserialize_with = "nul")]
    city: String,
    #[serde(deserialize_with = "nul")]
    region: String,
    #[serde(deserialize_with = "nul")]
    country: String,
}

impl Device {
    /// Such as "nyxr on Linux".
    fn name(&self) -> String {
        let i = &self.client_info;
        let os = if i.os.is_empty() { &i.platform } else { &i.os };
        match (i.browser.as_str(), os.as_str()) {
            ("", "") if i.device == "mobile" => "Mobile device".into(),
            ("", "") if i.device == "desktop" => "Desktop".into(),
            ("", "") => "Unknown device".into(),
            (what, "") | ("", what) => what.into(),
            (app, os) => format!("{app} on {os}"),
        }
    }

    /// Where and when it was last seen. The place is left out while streaming.
    fn about(&self, private: bool, display: &crate::view::display::Display) -> String {
        let mut v = Vec::new();
        if !private {
            let l = &self.client_info.location;
            let place: Vec<&str> =
                [&l.city, &l.region, &l.country].into_iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
            v.push(place.join(", "));
            v.push(self.masked_ip.clone());
        }
        match iso_secs(&self.approx_last_used_at) {
            _ if self.current == Some(true) => v.push("this device".into()),
            Some(t) => v.push(format!("last used around {}", display.full_time(t))),
            None => {}
        }
        v.retain(|s| !s.is_empty());
        v.join(", ")
    }
}

// Require one positively identified current session. A missing current flag
// or a duplicate hash must never turn this device into a target.
fn current_hash(list: &[Device]) -> Option<&str> {
    let mut current = list.iter().filter(|d| d.current == Some(true));
    let here = &current.next()?.id_hash;
    (!here.is_empty() && current.next().is_none()).then_some(here)
}

fn other(d: &Device, here: &str) -> bool {
    d.current == Some(false) && !d.id_hash.is_empty() && d.id_hash != here
}

fn targets(list: &[Device], action: Action) -> Option<Vec<String>> {
    let here = current_hash(list)?;
    match action {
        Action::One(i) => {
            let d = list.get(i)?;
            other(d, here).then(|| vec![d.id_hash.clone()])
        }
        Action::Others if (2..=101).contains(&list.len()) => {
            list.iter().filter(|d| d.current != Some(true)).map(|d| other(d, here).then(|| d.id_hash.clone())).collect()
        }
        _ => None,
    }
}

impl App {
    pub fn fetch_devices(&self) {
        self.net.job(|h| Some(Ev::SignedIn(h.get("/auth/sessions"))));
    }

    /// The rows of the account page that list them.
    pub fn device_lines(&self) -> Vec<Line> {
        let note = |text: &str| Line { text: text.into(), col: Some(self.theme.colors.muted), ..Default::default() };
        let mut v = vec![Line { text: "Signed-in devices".into(), head: true, ..Default::default() }];
        match &self.devices {
            None => v.push(note("Loading")),
            Some(Err(e)) => {
                let mut row = note(e);
                row.acts.push(("Try again", Act::Settings(Page::Account)));
                v.push(row);
            }
            Some(Ok(list)) => {
                let mut sorted: Vec<_> = list.iter().enumerate().collect();
                sorted.sort_by_key(|(_, d)| {
                    (d.current != Some(true), std::cmp::Reverse(iso_secs(&d.approx_last_used_at)))
                });
                let here = current_hash(list);
                let mut others = 0;
                for (i, d) in sorted {
                    let mut row = Line {
                        text: d.name(),
                        sub: d.about(self.cfg.streamer, &self.cfg.display),
                        ..Default::default()
                    };
                    if here.is_some_and(|id| other(d, id)) {
                        others += 1;
                        row.acts.push(("Sign out", Act::EndDevice(Action::One(i))));
                    }
                    v.push(row);
                }
                let mut row = if list.is_empty() {
                    note("No devices listed.")
                } else if others == list.len() - 1 && (1..=100).contains(&others) {
                    let mut row = note(&format!("Signed in on {} devices", list.len()));
                    if others > 1 {
                        row.acts.push(("Sign out all others", Act::EndDevice(Action::Others)));
                    }
                    row
                } else if list.iter().any(|d| d.current != Some(true)) {
                    let mut row = note("Manage other devices in Fluxer's security settings.");
                    row.acts.push(("Open Fluxer", Act::Url(self.net.http.web.clone())));
                    row
                } else {
                    note("No other devices signed in.")
                };
                row.acts.push(("Refresh", Act::Settings(Page::Account)));
                v.push(row);
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_known_other_devices_can_be_signed_out() {
        let device = |hash: &str, current| Device { id_hash: hash.into(), current, ..Default::default() };
        let mut list = vec![device("others", Some(false)), device("here", Some(true))];
        assert_eq!(targets(&list, Action::Others).unwrap(), ["others"]);
        assert!(targets(&list, Action::One(1)).is_none());
        assert!(targets(&list, Action::One(2)).is_none());
        for d in [device("here", Some(false)), device("", Some(false)), device("other", None), device("b", Some(true))]
        {
            list[0] = d;
            assert!(targets(&list, Action::One(0)).is_none());
            assert!(targets(&list, Action::Others).is_none());
        }
        list.clear();
        list.push(device("some", Some(false)));
        assert!(targets(&list, Action::One(0)).is_none());
        list.push(device("here", Some(true)));
        list.extend((1..=100).map(|id| device(&id.to_string(), Some(false))));
        assert!(targets(&list, Action::Others).is_none());
        list.pop();
        assert_eq!(targets(&list, Action::Others).unwrap().len(), 100);
    }

    #[test]
    fn similar_devices_can_be_told_apart_without_showing_places_while_streaming() {
        let d: Device = serde_json::from_str(
            r#"{"client_info":{"device":"mobile","location":{"city":null,"region":"Oslo","country":"Norway"}},
                "approx_last_used_at":"2026-03-19T13:02:00Z","current":null}"#,
        )
        .unwrap();
        assert_eq!(d.name(), "Mobile device");
        let display = crate::view::display::Display::default();
        let time = display.full_time(iso_secs(&d.approx_last_used_at).unwrap());
        assert_eq!(d.about(false, &display), format!("Oslo, Norway, last used around {time}"));
        assert_eq!(d.about(true, &display), format!("last used around {time}"));
    }

    #[test]
    fn a_device_is_named_and_placed() {
        let display = crate::view::display::Display::default();
        let d: Device = serde_json::from_str(
            r#"{"client_info":{"os":"Linux","browser":"Firefox","location":{"city":"Oslo","country":null}},
                "masked_ip":"10.0.x.x","current":true}"#,
        )
        .unwrap();
        assert_eq!(
            (d.name().as_str(), d.about(false, &display).as_str()),
            ("Firefox on Linux", "Oslo, 10.0.x.x, this device")
        );
        assert_eq!(d.about(true, &display), "this device");
        let bare: Device = serde_json::from_str(r#"{"client_info":null,"masked_ip":null}"#).unwrap();
        assert_eq!((bare.name().as_str(), bare.about(false, &display).as_str()), ("Unknown device", ""));
    }
}
