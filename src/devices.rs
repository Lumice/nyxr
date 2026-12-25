//! Where the account is signed in. Signing a device out needs the password,
//! which nyxr never asks for, so that is left to the website.

use crate::admin::Line;
use crate::app::*;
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
    location: Location,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Location {
    #[serde(deserialize_with = "nul")]
    city: String,
    #[serde(deserialize_with = "nul")]
    country: String,
}

impl Device {
    /// Such as "nyxr on Linux".
    fn name(&self) -> String {
        let i = &self.client_info;
        let os = if i.os.is_empty() { &i.platform } else { &i.os };
        match (i.browser.as_str(), os.as_str()) {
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
                [&l.city, &l.country].into_iter().map(String::as_str).filter(|s| !s.is_empty()).collect();
            v.push(place.join(", "));
            v.push(self.masked_ip.clone());
        }
        match iso_secs(&self.approx_last_used_at) {
            _ if self.current => v.push("this device".into()),
            Some(t) => v.push(format!("last used {}", crate::day_name(t))),
            None => {}
        }
        v.retain(|s| !s.is_empty());
        v.join(", ")
    }
}

impl App {
    pub fn fetch_devices(&self) {
        self.net.side(|h| Some(Ev::SignedIn(h.get("/auth/sessions"))));
    }

    /// The rows of the account page that list them.
    pub fn device_lines(&self) -> Vec<Line> {
        let note = |text: &str| Line { text: text.into(), col: Some(self.theme.colors.muted), ..Default::default() };
        let mut v = vec![Line { text: "Signed-in devices".into(), head: true, ..Default::default() }];
        match &self.devices {
            None => v.push(note("Loading")),
            Some(Err(e)) => v.push(note(e)),
            Some(Ok(list)) => {
                let mut list: Vec<&Device> = list.iter().collect();
                list.sort_by_key(|d| (!d.current, std::cmp::Reverse(iso_secs(&d.approx_last_used_at))));
                let private = self.cfg.streamer;
                v.extend(list.iter().map(|d| Line { text: d.name(), sub: d.about(private), ..Default::default() }));
                let web = self.net.http.web.clone();
                let mut out = note("Signing one out takes your password, so it is done on the website.");
                out.acts = vec![("Open Fluxer", Act::Url(web))];
                v.push(out);
            }
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
