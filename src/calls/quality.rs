//! Saved preferences are independent of what a particular call allows.

use super::{Act, App};
use crate::app::Popup;
use crate::voice::Quality;
use serde_json::Value;

const HEIGHTS: [u32; 6] = [240, 480, 720, 1080, 1440, 2160];
const RATES: [u32; 3] = [15, 30, 60];

pub fn load(t: &toml::Table) -> Quality {
    let get = |k: &str, values: &[u32], fallback| {
        t.get(k)
            .and_then(|v| v.as_integer())
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| values.contains(n))
            .unwrap_or(fallback)
    };
    Quality { height: get("share_height", &HEIGHTS, 1080), fps: get("share_fps", &RATES, 30), ..Default::default() }
}

/// Fluxer's unfiltered rules set the baseline. Matching trait and guild
/// rules can raise it. Missing fields never cancel an earlier override.
fn caps(limits: &Value, traits: &[String], features: &[String]) -> Quality {
    let mut base = [720, 30, 9_000_000, 0];
    let mut extra = [0; 4];
    let keys = [
        "max_screen_share_resolution",
        "max_screen_share_frame_rate",
        "max_screen_share_bitrate",
        "feature_higher_video_quality",
    ];
    for rule in limits["rules"].as_array().into_iter().flatten() {
        let f = &rule["filters"];
        let required = |key: &str| f[key].as_array().map_or(&[][..], Vec::as_slice);
        let (people, guild) = (required("traits"), required("guildFeatures"));
        if !people.iter().all(|v| v.as_str().is_some_and(|s| traits.iter().any(|t| t.eq_ignore_ascii_case(s))))
            || !guild.iter().all(|v| v.as_str().is_some_and(|s| features.iter().any(|t| t == s)))
        {
            continue;
        }
        let values = rule.get("overrides").unwrap_or(&rule["limits"]);
        for (i, key) in keys.iter().enumerate() {
            let v = &values[*key];
            let Some(n) = v.as_u64().or_else(|| v.as_str()?.parse().ok()) else { continue };
            let n = n.min(u32::MAX as u64) as u32;
            if people.is_empty() && guild.is_empty() {
                base[i] = n;
            } else {
                extra[i] = extra[i].max(n);
            }
        }
    }
    let [height, fps, bitrate, higher] = std::array::from_fn(|i| base[i].max(extra[i]));
    Quality { height: if higher > 0 { 2160 } else { height }, fps: if higher > 0 { 60 } else { fps }, bitrate }
}

fn effective(want: Quality, cap: Quality) -> Option<Quality> {
    let height = HEIGHTS.into_iter().rev().find(|&n| n <= cap.height && n <= want.height)?;
    let fps = RATES.into_iter().rev().find(|&n| n <= cap.fps && n <= want.fps)?;
    let bitrate = want.bitrate.min(cap.bitrate);
    (bitrate > 0).then_some(Quality { height, fps, bitrate })
}

fn label(height: bool, n: u32) -> String {
    if !height {
        format!("{n} fps")
    } else if n == 2160 {
        "Source (up to 2160p)".into()
    } else {
        format!("{n}p")
    }
}

impl super::InCall {
    pub(super) fn apply_quality(&mut self, q: Quality) {
        let size = if q.height == 2160 { "Source".into() } else { format!("{}p", q.height) };
        self.quality_label = format!("{size} · {} fps", q.fps);
        if let Some(call) = &self.sound {
            call.quality(q);
        }
    }
}

impl App {
    fn share_caps(&self) -> Quality {
        let guild = self.voice.call.as_ref().and_then(|c| self.d.guild(c.guild));
        let features = guild.map_or(&[][..], |g| g.features.as_slice());
        let mut cap = caps(&self.net.http.limits, &self.voice.traits, features);
        if self.touch.on {
            cap.height = cap.height.min(720);
            cap.fps = cap.fps.min(30);
        }
        cap
    }

    pub(super) fn share_quality(&self) -> Option<Quality> {
        effective(self.cfg.quality, self.share_caps())
    }

    pub fn refresh_quality(&mut self) {
        if self.voice.call.as_ref().is_some_and(|c| c.share.is_some()) {
            if let Some(q) = self.share_quality() {
                if let Some(c) = &mut self.voice.call {
                    c.apply_quality(q);
                }
            } else {
                self.stop_sharing();
                self.say("Screen sharing is no longer available here.");
            }
        }
    }

    pub(super) fn quality_rows(no: u64, q: Quality) -> [(String, Act); 2] {
        [
            (format!("Resolution    {}", label(true, q.height)), Act::ShareHeight(no, 0)),
            (format!("Frame rate    {}", label(false, q.fps)), Act::ShareRate(no, 0)),
        ]
    }

    pub fn share_setting(&mut self, no: u64, height: bool, value: u32) {
        if !self.voice.call.as_ref().is_some_and(|c| c.no == no && c.live) || !self.may_share() {
            return;
        }
        let cap = self.share_caps();
        let Some(now) = effective(self.cfg.quality, cap) else { return };
        let (options, limit, chosen) =
            if height { (&HEIGHTS[..], cap.height, now.height) } else { (&RATES[..], cap.fps, now.fps) };
        if value == 0 {
            let items = options
                .iter()
                .copied()
                .filter(|&n| n <= limit)
                .map(|n| {
                    let mut s = label(height, n);
                    if n == chosen {
                        s.push_str(" (selected)");
                    }
                    (s, if height { Act::ShareHeight(no, n) } else { Act::ShareRate(no, n) })
                })
                .collect();
            self.popup = Some(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
        } else if options.contains(&value) && value <= limit {
            if height {
                self.cfg.quality.height = value;
            } else {
                self.cfg.quality.fps = value;
            }
            self.cfg.save();
            self.refresh_quality();
            self.choose_share();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn account_and_guild_rules_only_raise_matching_limits() {
        let rules = json!({"rules":[
            {"filters":{"traits":["premium"]},"overrides":{"feature_higher_video_quality":1}},
            {"overrides":{"max_screen_share_resolution":"480","max_screen_share_bitrate":1000000}},
            {"filters":{"guildFeatures":["HD"]},"overrides":{"max_screen_share_resolution":1080}},
            {"filters":{"guildFeatures":["HD"],"traits":["member"]},"overrides":{"max_screen_share_frame_rate":60}}
        ]});
        let hd = ["HD".into()];
        let want = Quality { height: 2160, fps: 60, ..Default::default() };
        let get = |t: &[String], g: &[String]| effective(want, caps(&rules, t, g)).unwrap();
        assert_eq!(get(&[], &[]), Quality { height: 480, fps: 30, bitrate: 1000000 });
        assert_eq!(get(&[], &hd).height, 1080);
        assert_eq!(get(&[], &hd).fps, 30);
        assert_eq!(get(&["member".into()], &hd).fps, 60);
        assert_eq!(get(&["PREMIUM".into()], &[]).height, 2160);
        assert_eq!(effective(want, caps(&Value::Null, &[], &[])).unwrap().height, 720);
        assert_eq!(load(&toml::Table::new()), Quality::default());
        assert_eq!(load(&"share_height = 720\nshare_fps = 15".parse().unwrap()).fps, 15);
    }

    #[test]
    fn live_quality_never_restarts_a_share_or_resets_its_sound() {
        let (mut a, sent) = super::super::tests::sharing();
        let c = a.voice.call.as_ref().unwrap();
        let (no, share) = (c.no, c.share);
        a.share_setting(no, true, 480);
        a.share_setting(no, false, 15);
        a.share_setting(no, true, 2160);
        a.share_setting(no + 1, false, 30);
        assert_eq!((a.cfg.quality.height, a.cfg.quality.fps), (480, 15));
        let c = a.voice.call.as_ref().unwrap();
        assert!(c.sending && c.screen_sound && c.share == share);
        assert_eq!(c.quality_label, "480p · 15 fps");
        assert!(sent.try_recv().is_err());
    }
}
