//! Where the account is signed in. Fluxer handles verification for remote sign-out.

use crate::admin::Line;
use crate::app::*;
use crate::me::Page;
use crate::model::*;
use crate::net::Ev;
use serde::Deserialize;

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Device {
    #[serde(deserialize_with = "nul")]
    client_info: Info,
    #[serde(deserialize_with = "nul")]
    masked_ip: String,
    #[serde(deserialize_with = "nul")]
    approx_last_used_at: String,
    #[serde(deserialize_with = "nul")]
    current: bool,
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
    fn about(&self, private: bool) -> String {
        let mut v = Vec::new();
        if !private {
            let l = &self.client_info.location;
            let place: Vec<&str> =
                [&l.city, &l.region, &l.country].into_iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
            v.push(place.join(", "));
            v.push(self.masked_ip.clone());
        }
        match iso_secs(&self.approx_last_used_at) {
            _ if self.current => v.push("this device".into()),
            Some(t) => v.push(format!("last used around {}", crate::full_time(t))),
            None => {}
        }
        v.retain(|s| !s.is_empty());
        v.join(", ")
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
                let mut list: Vec<&Device> = list.iter().collect();
                list.sort_by_key(|d| (!d.current, std::cmp::Reverse(iso_secs(&d.approx_last_used_at))));
                let private = self.cfg.streamer;
                v.extend(list.iter().map(|d| Line { text: d.name(), sub: d.about(private), ..Default::default() }));
                let mut row = if list.is_empty() {
                    note("No devices listed.")
                } else if list.iter().any(|d| !d.current) {
                    let mut row = note("Sign out other devices in Fluxer's security settings.");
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
    fn similar_devices_can_be_told_apart_without_showing_places_while_streaming() {
        let d: Device = serde_json::from_str(
            r#"{"client_info":{"device":"mobile","location":{"city":null,"region":"Oslo","country":"Norway"}},
                "approx_last_used_at":"2026-03-19T13:02:00Z","current":null}"#,
        )
        .unwrap();
        assert_eq!(d.name(), "Mobile device");
        let time = crate::full_time(iso_secs(&d.approx_last_used_at).unwrap());
        assert_eq!(d.about(false), format!("Oslo, Norway, last used around {time}"));
        assert_eq!(d.about(true), format!("last used around {time}"));
    }

    #[test]
    fn a_device_is_named_and_placed() {
        let d: Device = serde_json::from_str(
            r#"{"client_info":{"os":"Linux","browser":"Firefox","location":{"city":"Oslo","country":null}},
                "masked_ip":"10.0.x.x","current":true}"#,
        )
        .unwrap();
        assert_eq!((d.name().as_str(), d.about(false).as_str()), ("Firefox on Linux", "Oslo, 10.0.x.x, this device"));
        assert_eq!(d.about(true), "this device");
        let bare: Device = serde_json::from_str(r#"{"client_info":null,"masked_ip":null}"#).unwrap();
        assert_eq!((bare.name().as_str(), bare.about(false).as_str()), ("Unknown device", ""));
    }
}
