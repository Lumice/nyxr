//! Only the fields the interface uses are deserialised; everything else in a
//! payload is skipped without being stored.

use serde::{de, Deserialize, Deserializer};
use std::collections::HashMap;

pub type Id = u64;

struct IdVisitor;
impl de::Visitor<'_> for IdVisitor {
    type Value = Id;
    fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("a snowflake")
    }
    fn visit_str<E: de::Error>(self, s: &str) -> Result<Id, E> {
        s.parse().map_err(E::custom)
    }
    fn visit_u64<E>(self, v: u64) -> Result<Id, E> {
        Ok(v)
    }
}
pub fn id<'de, D: Deserializer<'de>>(d: D) -> Result<Id, D::Error> {
    d.deserialize_any(IdVisitor)
}

#[derive(Deserialize, Clone, Copy)]
pub struct Snow(#[serde(deserialize_with = "id")] pub Id);

/// Missing, null and unparsable all become 0, which is never a real ID.
pub fn oid<'de, D: Deserializer<'de>>(d: D) -> Result<Id, D::Error> {
    Ok(Option::<Snow>::deserialize(d)?.map_or(0, |s| s.0))
}
pub fn ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Id>, D::Error> {
    Ok(Option::<Vec<Snow>>::deserialize(d)?.unwrap_or_default().into_iter().map(|s| s.0).collect())
}
pub fn nul<'de, D: Deserializer<'de>, T: Deserialize<'de> + Default>(d: D) -> Result<T, D::Error> {
    Ok(Option::<T>::deserialize(d)?.unwrap_or_default())
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct User {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    #[serde(deserialize_with = "nul")]
    pub username: String,
    #[serde(deserialize_with = "nul")]
    pub global_name: String,
    #[serde(deserialize_with = "nul")]
    pub avatar: String,
    pub bot: bool,
}
impl User {
    pub fn display(&self) -> &str {
        if self.global_name.is_empty() {
            &self.username
        } else {
            &self.global_name
        }
    }
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Member {
    pub user: User,
    #[serde(deserialize_with = "nul")]
    pub nick: String,
    #[serde(deserialize_with = "ids")]
    pub roles: Vec<Id>,
    /// A picture this person uses only in this guild.
    #[serde(deserialize_with = "nul")]
    pub avatar: String,
    #[serde(deserialize_with = "nul")]
    pub joined_at: String,
    /// Bit 0: show the default picture in this guild.
    #[serde(deserialize_with = "nul")]
    pub profile_flags: u32,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Role {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub color: u32,
    pub position: i32,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Channel {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: u16,
    #[serde(deserialize_with = "oid")]
    pub guild_id: Id,
    #[serde(deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub topic: String,
    #[serde(deserialize_with = "nul")]
    pub icon: String,
    pub position: i32,
    #[serde(deserialize_with = "oid")]
    pub parent_id: Id,
    #[serde(deserialize_with = "oid")]
    pub last_message_id: Id,
    pub recipients: Vec<User>,
}
impl Channel {
    pub fn is_dm(&self) -> bool {
        matches!(self.kind, 1 | 3 | 999)
    }
    /// Channels that hold messages and that this client can open.
    pub fn has_text(&self) -> bool {
        matches!(self.kind, 0 | 1 | 2 | 3 | 5 | 999)
    }
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Emoji {
    #[serde(deserialize_with = "oid")]
    pub id: Id,
    #[serde(deserialize_with = "nul")]
    pub name: String,
    pub animated: bool,
}
impl PartialEq for Emoji {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
            && (self.id != 0 || self.name.trim_end_matches('\u{fe0f}') == o.name.trim_end_matches('\u{fe0f}'))
    }
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct GuildProps {
    #[serde(deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub icon: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct GuildIn {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub properties: GuildProps,
    pub roles: Vec<Role>,
    pub channels: Vec<Channel>,
    pub emojis: Vec<Emoji>,
    pub stickers: Vec<Emoji>,
    pub members: Vec<Member>,
    pub unavailable: bool,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Media {
    #[serde(deserialize_with = "nul")]
    pub url: String,
    #[serde(deserialize_with = "nul")]
    pub proxy_url: String,
    #[serde(deserialize_with = "nul")]
    pub width: u32,
    #[serde(deserialize_with = "nul")]
    pub height: u32,
    #[serde(deserialize_with = "nul")]
    pub content_type: String,
    #[serde(deserialize_with = "nul")]
    pub flags: u32,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Attachment {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub filename: String,
    pub size: u64,
    #[serde(flatten)]
    pub media: Media,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Named {
    #[serde(alias = "text", deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub proxy_icon_url: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Field {
    pub name: String,
    pub value: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Embed {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(deserialize_with = "nul")]
    pub title: String,
    #[serde(deserialize_with = "nul")]
    pub description: String,
    #[serde(deserialize_with = "nul")]
    pub url: String,
    pub color: Option<u32>,
    #[serde(deserialize_with = "nul")]
    pub timestamp: String,
    pub author: Option<Named>,
    pub provider: Option<Named>,
    pub footer: Option<Named>,
    pub image: Option<Media>,
    pub thumbnail: Option<Media>,
    pub video: Option<Media>,
    #[serde(deserialize_with = "nul")]
    pub fields: Vec<Field>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Reaction {
    pub emoji: Emoji,
    pub count: u32,
    pub me: bool,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Snapshot {
    #[serde(deserialize_with = "nul")]
    pub content: String,
    #[serde(deserialize_with = "nul")]
    pub embeds: Vec<Embed>,
    #[serde(deserialize_with = "nul")]
    pub attachments: Vec<Attachment>,
    #[serde(deserialize_with = "nul")]
    pub stickers: Vec<Emoji>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Message {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    #[serde(deserialize_with = "id")]
    pub channel_id: Id,
    #[serde(deserialize_with = "oid")]
    pub guild_id: Id,
    pub author: User,
    pub member: Option<Member>,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(deserialize_with = "nul")]
    pub flags: u32,
    #[serde(deserialize_with = "nul")]
    pub content: String,
    pub edited_timestamp: Option<String>,
    #[serde(deserialize_with = "oid")]
    pub webhook_id: Id,
    pub mention_everyone: bool,
    pub mention_here: bool,
    pub mentions: Vec<User>,
    #[serde(deserialize_with = "ids")]
    pub mention_roles: Vec<Id>,
    pub embeds: Vec<Embed>,
    pub attachments: Vec<Attachment>,
    pub stickers: Vec<Emoji>,
    pub reactions: Vec<Reaction>,
    pub referenced_message: Option<Box<Message>>,
    pub message_snapshots: Vec<Snapshot>,
    #[serde(deserialize_with = "nul")]
    pub nonce: serde_json::Value,
}

/// Message Update may leave fields out, so it is applied over the old message.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct MessagePatch {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    #[serde(deserialize_with = "id")]
    pub channel_id: Id,
    pub content: Option<String>,
    pub edited_timestamp: Option<String>,
    pub embeds: Option<Vec<Embed>>,
    pub attachments: Option<Vec<Attachment>>,
    pub mentions: Option<Vec<User>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ReadState {
    #[serde(alias = "channel_id", deserialize_with = "id")]
    pub id: Id,
    #[serde(deserialize_with = "nul")]
    pub mention_count: u32,
    #[serde(alias = "message_id", deserialize_with = "oid")]
    pub last_message_id: Id,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Folder {
    #[serde(deserialize_with = "ids")]
    pub guild_ids: Vec<Id>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub status: String,
    pub guild_folders: Vec<Folder>,
    #[serde(deserialize_with = "nul")]
    pub synced_preferences: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Override {
    pub muted: bool,
    #[serde(deserialize_with = "nul")]
    pub message_notifications: Option<i32>,
}

/// Notification levels: 0 all messages, 1 only mentions, 2 nothing, 3 inherit.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct GuildSettings {
    #[serde(deserialize_with = "oid")]
    pub guild_id: Id,
    pub message_notifications: i32,
    pub muted: bool,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    #[serde(deserialize_with = "nul")]
    pub channel_overrides: HashMap<String, Override>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Relationship {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(deserialize_with = "nul")]
    pub nickname: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Ready {
    pub session_id: String,
    pub user: User,
    pub guilds: Vec<GuildIn>,
    pub private_channels: Vec<Channel>,
    pub relationships: Vec<Relationship>,
    pub users: Vec<User>,
    pub read_states: Vec<ReadState>,
    #[serde(deserialize_with = "nul")]
    pub user_settings: Settings,
    pub user_guild_settings: Vec<GuildSettings>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ReactionEv {
    #[serde(deserialize_with = "id")]
    pub user_id: Id,
    #[serde(deserialize_with = "id")]
    pub channel_id: Id,
    #[serde(deserialize_with = "id")]
    pub message_id: Id,
    pub emoji: Emoji,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Gif {
    pub id: String,
    pub provider: String,
    #[serde(deserialize_with = "nul")]
    pub title: String,
    pub url: String,
    pub width: u32,
    pub height: u32,
    pub media: HashMap<String, GifFormat>,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct GifFormat {
    #[serde(deserialize_with = "nul")]
    pub proxy_src: String,
    pub width: u32,
    pub height: u32,
}

pub fn gif_preview(m: &HashMap<String, GifFormat>) -> Option<&GifFormat> {
    ["tinywebp", "tinygif", "mediumwebp", "mediumgif", "webp", "gif", "nanowebp", "nanogif"]
        .iter()
        .find_map(|k| m.get(*k))
        .filter(|f| !f.proxy_src.is_empty())
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct ProfileData {
    #[serde(deserialize_with = "nul")]
    pub bio: String,
    #[serde(deserialize_with = "nul")]
    pub pronouns: String,
    #[serde(deserialize_with = "nul")]
    pub banner: String,
    pub accent_color: Option<u32>,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Badge {
    #[serde(deserialize_with = "nul")]
    pub label: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct MutualGuild {
    #[serde(deserialize_with = "id")]
    pub id: Id,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Profile {
    pub user: User,
    pub user_profile: ProfileData,
    pub guild_member: Option<Member>,
    pub guild_member_profile: Option<ProfileData>,
    #[serde(deserialize_with = "nul")]
    pub profile_badges: Vec<Badge>,
    #[serde(deserialize_with = "nul")]
    pub mutual_friends: Vec<User>,
    #[serde(deserialize_with = "nul")]
    pub mutual_guilds: Vec<MutualGuild>,
    pub timezone_offset: Option<i32>,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct FavSource {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(deserialize_with = "nul")]
    pub url: String,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Favorite {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub kind: String,
    #[serde(deserialize_with = "nul")]
    pub name: String,
    pub url: String,
    #[serde(deserialize_with = "nul")]
    pub proxy_url: String,
    #[serde(deserialize_with = "nul")]
    pub width: u32,
    #[serde(deserialize_with = "nul")]
    pub height: u32,
    #[serde(deserialize_with = "nul")]
    pub content_type: String,
    #[serde(deserialize_with = "nul")]
    pub media: HashMap<String, GifFormat>,
    pub source: FavSource,
    pub is_gifv: bool,
}

/// What is kept of a guild member; the rest of them is in the user list.
pub struct Mem {
    pub nick: String,
    pub roles: Vec<Id>,
    pub avatar: String,
    pub no_avatar: bool,
}
impl From<Member> for Mem {
    fn from(m: Member) -> Mem {
        Mem { nick: m.nick, roles: m.roles, avatar: m.avatar, no_avatar: m.profile_flags & 1 != 0 }
    }
}

pub struct Guild {
    pub id: Id,
    pub name: String,
    pub icon: String,
    pub roles: HashMap<Id, Role>,
    pub emojis: Vec<Emoji>,
    pub stickers: Vec<Emoji>,
    pub members: HashMap<Id, Mem>,
}
impl Guild {
    pub fn color_of(&self, user: Id) -> Option<u32> {
        let m = self.members.get(&user)?;
        m.roles
            .iter()
            .filter_map(|r| self.roles.get(r))
            .filter(|r| r.color != 0)
            .max_by_key(|r| r.position)
            .map(|r| 0xff00_0000 | r.color)
    }
}

/// Fluxer's snowflake epoch, in Unix milliseconds.
pub const EPOCH: u64 = 1_420_070_400_000;
pub fn unix_secs(id: Id) -> i64 {
    (((id >> 22) + EPOCH) / 1000) as i64
}

/// Unix seconds of an ISO 8601 UTC time such as 2026-12-24T13:47:00.000Z.
pub fn iso_secs(s: &str) -> Option<i64> {
    let n = |a: usize, b: usize| s.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    // Days since 1970, counting years from March so leap days come last.
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = 365 * y + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + doy - 719_468;
    Some(days * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nulls_and_missing_fields_are_fine() {
        let m: Message = serde_json::from_str(
            r#"{"id":"5","channel_id":"6","author":{"id":"7","username":"a","global_name":null,"avatar":null},
            "type":19,"content":null,"referenced_message":null,"edited_timestamp":null,"flags":null,
            "attachments":[{"id":"1","filename":"a.png","size":3,"url":null,"width":10}]}"#,
        )
        .unwrap();
        assert_eq!((m.id, m.author.display()), (5, "a"));
        assert_eq!(m.attachments[0].media.width, 10);
        assert!(m.referenced_message.is_none());
    }

    #[test]
    fn iso_times() {
        assert_eq!(iso_secs("1970-01-01T00:00:00.000Z"), Some(0));
        assert_eq!(iso_secs("2024-02-29T12:00:01Z"), Some(1_709_208_001));
        assert_eq!(iso_secs("2015-01-01T00:00:00+00:00"), Some(EPOCH as i64 / 1000));
        assert_eq!(iso_secs("soon"), None);
    }

    #[test]
    fn unicode_emoji_match_with_or_without_variation_selector() {
        let e = |n: &str, id| Emoji { id, name: n.into(), animated: false };
        assert!(e("❤️", 0) == e("❤", 0));
        assert!(e("a", 1) == e("renamed", 1));
        assert!(e("a", 1) != e("a", 2));
    }
}
