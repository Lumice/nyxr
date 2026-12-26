//! Fluxer's built-in composer commands. Commands that address another
//! person must never fall through and post their arguments in the channel.

use crate::admin;
use crate::app::{App, Complete, Popup, Tab};
use crate::compose::Pending;
use crate::judge::{Deed, Do};
use crate::model::{Channel, Id};
use crate::net::Ev;
use serde_json::{json, Value};

const SIMPLE: [(&str, &str); 3] =
    [("/shrug", r"¯\_(ツ)_/¯"), ("/tableflip", "(╯°□°)╯︵ ┻━┻"), ("/unflip", "┬─┬ ノ( ゜-゜ノ)")];

const COMMANDS: [(&str, &str); 10] = [
    ("/me", "Write in italics"),
    ("/spoiler", "Hide behind a spoiler"),
    ("/tts", "Send as text to speech"),
    ("/nick", "Change or clear your nickname"),
    ("/msg", "Send a direct message"),
    ("/favorites", "Search saved media"),
    ("/gif", "Search GIFs"),
    ("/sticker", "Search stickers"),
    ("/kick", "Kick a member"),
    ("/ban", "Ban a member"),
];

fn split(s: &str) -> (&str, &str) {
    s.split_once(char::is_whitespace).map_or((s, ""), |(word, rest)| (word, rest.trim()))
}

fn addressed(s: &str) -> Option<(Id, &str)> {
    let (word, rest) = split(s);
    let id = word.strip_prefix("<@")?.strip_suffix('>')?;
    let id = id.strip_prefix('!').unwrap_or(id).parse().ok()?;
    (id != 0).then_some((id, rest))
}

fn ban_args(s: &str) -> Option<(i64, &str)> {
    let (word, reason) = split(s);
    if word.is_empty() || !word.bytes().all(|c| c.is_ascii_digit()) {
        return Some((86400, s));
    }
    let seconds = word.parse().ok()?;
    crate::judge::WIPE.contains(&seconds).then_some((seconds, reason))
}

impl App {
    fn command_allowed(&self, name: &str) -> bool {
        let guild = self.guild_of(self.chan);
        match name {
            "/nick" => guild != 0 && self.may_nick(guild),
            "/kick" => guild != 0 && self.d.can(guild, admin::KICK),
            "/ban" => guild != 0 && self.d.can(guild, admin::BAN),
            "/tts" => self.d.can_in(self.chan, 12),
            "/msg" => !self.net.http.dms_disabled,
            _ => true,
        }
    }

    pub fn slash_complete(&self, before: &str) -> Option<Complete> {
        let word = before.trim_start();
        let query = word.strip_prefix('/')?.to_lowercase();
        if query.contains(char::is_whitespace) || self.editing.is_some() || self.in_forum() {
            return None;
        }
        let mut items = Vec::new();
        for (name, value) in SIMPLE {
            if name.contains(&query) {
                items.push((format!("{name}    {value}"), value.to_string(), None));
            }
        }
        for (name, description) in COMMANDS {
            if (name.contains(&query) || name == "/favorites" && "saved".starts_with(&query))
                && self.command_allowed(name)
            {
                items.push((format!("{name}    {description}"), format!("{name} "), None));
            }
        }
        items.sort_by_key(|i| crate::mention::rank(i.0[1..].split_whitespace().next().unwrap_or_default(), &query));
        items.truncate(8);
        (!items.is_empty()).then_some(Complete { start: before.len() - word.len(), items, sel: 0, stickers: false })
    }

    /// Returns the ordinary message body, or None when handled here.
    pub fn slash_body(&mut self, content: &str) -> Option<Value> {
        let (command, arg) = split(content);
        let lower = command.to_ascii_lowercase();
        let name = lower.as_str();
        if let Some((_, suffix)) = SIMPLE.iter().find(|i| i.0 == name) {
            let text = if arg.is_empty() { suffix.to_string() } else { format!("{arg} {suffix}") };
            return Some(json!({"content":text}));
        }
        if name != "/saved" && !COMMANDS.iter().any(|i| i.0 == name) {
            return Some(json!({"content":content}));
        }
        if !self.command_allowed(name) {
            self.say(format!("You can't use {name} here."));
            return None;
        }
        if matches!(name, "/me" | "/spoiler" | "/tts") {
            if arg.is_empty() {
                self.say(format!("Write a message after {name}."));
                return None;
            }
            return Some(match name {
                "/me" => json!({"content":format!("_{arg}_")}),
                "/spoiler" => json!({"content":format!("||{arg}||")}),
                _ => json!({"content":arg,"tts":true}),
            });
        }
        if !self.files.is_empty() || self.reply.is_some() {
            self.say("Finish your reply or remove the files before using this command.");
            return None;
        }
        let guild = self.guild_of(self.chan);
        match name {
            "/nick" => {
                let body = json!({"nick":(!arg.is_empty()).then_some(arg)});
                self.patch_here(guild, body, "Nickname changed.");
            }
            "/gif" | "/saved" | "/favorites" | "/sticker" => {
                let tab = match name {
                    "/gif" => Tab::Gifs,
                    "/sticker" => Tab::Stickers,
                    _ => Tab::Favs,
                };
                self.popup = Some(Popup::Picker { tab, q: arg.to_string(), react: None, scroll: 0.0 });
                self.fetch_grid(false);
            }
            "/msg" | "/kick" | "/ban" => {
                let Some((user, text)) = addressed(arg) else {
                    self.say(format!("Type @ and choose a person after {name}."));
                    return None;
                };
                if name == "/msg" {
                    if text.is_empty() {
                        self.say("Write a message after the person's name.");
                        return None;
                    }
                    if self.too_long(text) {
                        return None;
                    }
                    self.clear_editor();
                    self.save_drafts();
                    self.direct_command(user, text.to_string());
                    return None;
                } else {
                    let deed = if name == "/kick" { Deed::Kick } else { Deed::Ban };
                    if !self.d.deeds(guild, user).contains(&deed) {
                        self.say("You can't moderate this person.");
                        return None;
                    }
                    let (wipe, reason) = if deed == Deed::Ban {
                        let Some(args) = ban_args(text) else {
                            self.say("Leave out the number and choose how much to delete in the ban window.");
                            return None;
                        };
                        args
                    } else {
                        (0, text)
                    };
                    if reason.chars().count() > 512 {
                        self.say("Keep the reason to 512 characters.");
                        return None;
                    }
                    self.judge(Do::Open(guild, vec![user], deed));
                    self.judge(Do::Wipe(wipe));
                    self.judge(Do::Why(reason.into()));
                }
            }
            _ => unreachable!(),
        }
        self.clear_editor();
        self.save_drafts();
        self.all();
        None
    }

    fn direct_command(&mut self, user: Id, text: String) {
        let from = self.chan;
        let dm = self.d.channels.values().find(|c| c.kind == 1 && c.recipients.first().is_some_and(|u| u.id == user));
        if let Some(c) = dm {
            return self.send_direct(from, c.id, text);
        }
        self.net.job(move |h| {
            let raw = h.call("POST", "/users/@me/channels", Some(json!({"recipient_id":user.to_string()})));
            let dm = raw.and_then(|b| serde_json::from_slice::<Channel>(&b).map_err(|e| e.to_string()));
            Some(match dm {
                Ok(c) if c.kind == 1 && c.id != 0 && c.recipients.iter().any(|u| u.id == user) => {
                    Ev::CommandDm(from, Box::new(c), text)
                }
                _ => Ev::Failed("Couldn't open this conversation. Check that they accept direct messages.".into()),
            })
        });
    }

    /// Use the normal queue so a refusal can be retried in the DM.
    pub fn send_direct(&mut self, from: Id, channel: Id, text: String) {
        if self.chan == from {
            self.open(channel);
        }
        self.nonce += 1;
        let nonce = self.nonce.to_string();
        let body = json!({"content":text,"nonce":nonce,"flags":0});
        self.queue(Pending {
            nonce,
            channel,
            text,
            body,
            picked: vec![],
            reply: None,
            edit: None,
            files: Default::default(),
            cancel: None,
            gone: 0,
            error: None,
        });
        self.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_is_one_whole_person_not_a_role_or_a_partial_name() {
        assert_eq!(addressed("<@123>  a message"), Some((123, "a message")));
        assert_eq!(addressed("<@123>4 text"), None);
        assert_eq!(addressed("<@&123> text"), None);
        assert_eq!(addressed("@anyone text"), None);
        assert_eq!(ban_args("0 keep messages"), Some((0, "keep messages")));
        assert_eq!(ban_args("no number"), Some((86400, "no number")));
        assert_eq!(ban_args("20 invalid"), None);
    }
}
