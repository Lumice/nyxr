//! Only the fields the interface uses are deserialised; everything else in a
//! payload is skipped without being stored.

use crate::mark::Mark;
use serde::{de, Deserialize, Deserializer, Serialize};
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

#[derive(Deserialize, Clone, Default, Debug, PartialEq)]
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
    #[serde(deserialize_with = "crate::reply::flags")]
    pub mention_reply_flags: Option<u8>,
    #[serde(deserialize_with = "crate::reply::flags")]
    pub mention_flags: Option<u8>,
    /// Only for yourself: whether you can sign in again.
    pub claimed: Option<bool>,
    pub nsfw_allowed: Option<bool>,
    /// The digits after the name, or 0 where there are none.
    #[serde(rename = "discriminator", deserialize_with = "oid")]
    pub tag: Id,
}
impl User {
    pub fn display(&self) -> &str {
        if self.global_name.is_empty() {
            &self.username
        } else {
            &self.global_name
        }
    }
    /// The name to add someone by.
    pub fn handle(&self) -> String {
        if self.tag == 0 {
            self.username.clone()
        } else {
            format!("{}#{:04}", self.username, self.tag)
        }
    }
}

#[derive(Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(default)]
pub struct Member {
    #[serde(deserialize_with = "crate::reply::flags")]
    pub mention_reply_flags: Option<u8>,
    #[serde(deserialize_with = "crate::reply::flags")]
    pub mention_flags: Option<u8>,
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
    #[serde(deserialize_with = "nul")]
    pub communication_disabled_until: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Role {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub color: u32,
    pub icon: Option<Box<str>>,
    pub unicode_emoji: Option<Box<str>>,
    pub position: i32,
    /// A bit field, sent as text. Bots' own roles are managed.
    #[serde(deserialize_with = "oid")]
    pub permissions: u64,
    pub hoist: bool,
    pub mentionable: bool,
    pub managed: bool,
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
    /// Where a link channel leads.
    #[serde(deserialize_with = "nul")]
    pub url: String,
    pub nsfw_override: Option<bool>,
    #[serde(deserialize_with = "oid")]
    pub content_warning_level: u64,
    #[serde(deserialize_with = "nul")]
    pub icon: String,
    pub position: i32,
    #[serde(deserialize_with = "oid")]
    pub parent_id: Id,
    #[serde(deserialize_with = "oid")]
    pub last_message_id: Id,
    pub recipients: Vec<User>,
    #[serde(deserialize_with = "nul")]
    pub permission_overwrites: Vec<Overwrite>,
    #[serde(deserialize_with = "oid")]
    pub owner_id: Id,
    /// Bit 1: a pinned post. Bit 4: a forum whose posts need a tag.
    #[serde(deserialize_with = "nul")]
    pub flags: u32,
    /// Slow mode, in seconds.
    #[serde(deserialize_with = "nul")]
    pub rate_limit_per_user: u32,
    /// Voice only: the most bits per second, and people (0 for any number).
    #[serde(deserialize_with = "nul")]
    pub bitrate: i32,
    #[serde(deserialize_with = "nul")]
    pub user_limit: u32,
    /// Threads only, from here on.
    #[serde(deserialize_with = "nul")]
    pub thread_metadata: Option<Box<ThreadMeta>>,
    #[serde(deserialize_with = "nul")]
    pub message_count: u32,
    #[serde(deserialize_with = "ids")]
    pub applied_tags: Vec<Id>,
    /// Present in a thread this account joined.
    #[serde(deserialize_with = "nul")]
    pub member: Option<ThreadMember>,
    /// Forums only, from here on.
    #[serde(deserialize_with = "nul")]
    pub available_tags: Vec<Tag>,
    /// 0 latest activity, 1 newest post.
    #[serde(deserialize_with = "nul")]
    pub default_sort_order: u32,
    #[serde(deserialize_with = "oid")]
    pub default_forum_layout: u64,
    #[serde(deserialize_with = "nul")]
    pub default_tag_setting: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct ThreadMeta {
    #[serde(deserialize_with = "oid")]
    pub auto_archive_duration: u64,
    pub archived: bool,
    pub locked: bool,
    #[serde(deserialize_with = "nul")]
    pub archive_timestamp: String,
}

/// How this account follows a thread.
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(default)]
pub struct ThreadMember {
    /// Bits 1, 2 and 3: notify for everything, mentions, nothing.
    #[serde(deserialize_with = "nul")]
    pub flags: u32,
    #[serde(deserialize_with = "nul")]
    pub muted: bool,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Tag {
    #[serde(deserialize_with = "oid")]
    pub id: Id,
    #[serde(deserialize_with = "nul")]
    pub name: String,
    pub moderated: bool,
    #[serde(deserialize_with = "oid")]
    pub emoji_id: Id,
    #[serde(deserialize_with = "nul")]
    pub emoji_name: String,
}

/// What a channel changes for one role or person.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Overwrite {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    #[serde(deserialize_with = "oid")]
    pub allow: u64,
    #[serde(deserialize_with = "oid")]
    pub deny: u64,
}

impl Channel {
    pub fn is_dm(&self) -> bool {
        matches!(self.kind, 1 | 3 | 999)
    }
    /// Channels that hold messages and that this client can open.
    pub fn has_text(&self) -> bool {
        matches!(self.kind, 0 | 1 | 2 | 3 | 5 | 13 | 999) || self.is_thread()
    }
    pub fn is_thread(&self) -> bool {
        matches!(self.kind, 10..=12)
    }
    /// Channels of a server where people talk: voice channels and stages.
    pub fn is_voice(&self) -> bool {
        matches!(self.kind, 2 | 13)
    }
    /// Channels that hold posts, each of them a thread.
    pub fn is_forum(&self) -> bool {
        matches!(self.kind, 15 | 16)
    }
    pub fn archived(&self) -> bool {
        self.thread_metadata.as_ref().is_some_and(|m| m.archived)
    }
    pub fn locked(&self) -> bool {
        self.thread_metadata.as_ref().is_some_and(|m| m.locked)
    }
    pub fn pinned(&self) -> bool {
        self.is_thread() && self.flags & 2 != 0
    }
    /// The last thing that happened in a thread, as an ID to sort by.
    pub fn latest(&self) -> Id {
        self.last_message_id.max(self.id)
    }
    /// What stands before its name.
    pub fn mark(&self) -> &'static str {
        match self.kind {
            1 | 3 | 999 => "@",
            2 => "~",
            4 => "",
            5 => "!",
            10..=12 => "/",
            13 => "^",
            15 | 16 => "=",
            998 => ">",
            _ => "#",
        }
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
impl Emoji {
    /// Whether a stored favourite, `unicode:<name>` or `custom:<server>:<id>`, means this one.
    pub fn is_key(&self, k: &str) -> bool {
        match k.strip_prefix("unicode:") {
            Some(n) => self.id == 0 && (n == self.name || crate::text::emoji_named(n) == Some(&self.name)),
            None => self.id != 0 && crate::prefs::last_id(k) == Some(self.id),
        }
    }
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
    #[serde(deserialize_with = "oid")]
    pub content_warning_level: u64,
    pub nsfw: Option<bool>,
    #[serde(deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub icon: String,
    pub banner: Option<Box<str>>,
    #[serde(deserialize_with = "oid")]
    pub owner_id: Id,
    /// 0 for all messages, 1 for only mentions.
    #[serde(deserialize_with = "crate::notify::level")]
    pub default_message_notifications: Option<i32>,
    pub features: Option<Vec<String>>,
    /// 1 where moderators need two-factor authentication.
    pub mfa_level: Option<u8>,
}
impl GuildProps {
    /// Servers that notify only for mentions, whatever they chose.
    pub fn large(&self) -> bool {
        self.features.iter().flatten().any(|f| f == "LARGE_GUILD_OVERRIDE" || f == "VERY_LARGE_GUILD")
    }
    pub fn member_dms_disabled(&self) -> Option<bool> {
        self.features.as_ref().map(|v| v.iter().any(|f| f == "MEMBER_DMS_DISABLED"))
    }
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
    pub stickers: Vec<crate::stickers::GuildSticker>,
    pub members: Vec<Member>,
    /// Missing where a server can't have threads.
    #[serde(deserialize_with = "nul")]
    pub threads: Option<Vec<Channel>>,
    /// Who is in its voice channels. Missing where that isn't part of the news.
    #[serde(deserialize_with = "nul")]
    pub voice_states: Option<Vec<VoiceState>>,
    #[serde(deserialize_with = "nul")]
    pub stage_instances: Vec<crate::stage::Live>,
    #[serde(deserialize_with = "nul")]
    pub stage_counts: Vec<crate::stage::Count>,
    /// Missing for a server that is only being looked at.
    #[serde(deserialize_with = "nul")]
    pub joined_at: String,
    #[serde(deserialize_with = "nul")]
    pub member_count: u32,
    pub online_count: Option<u32>,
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

#[derive(Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Attachment {
    #[serde(deserialize_with = "oid")]
    pub duration: u64,
    #[serde(deserialize_with = "nul")]
    pub waveform: String,
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub filename: String,
    pub size: u64,
    #[serde(deserialize_with = "nul")]
    pub description: String,
    /// When Fluxer deletes it, if ever.
    #[serde(deserialize_with = "nul")]
    pub expires_at: String,
    #[serde(flatten)]
    pub media: Media,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Named {
    #[serde(deserialize_with = "nul")]
    pub url: String,
    #[serde(alias = "text", deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub proxy_icon_url: String,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Field {
    #[serde(deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub value: String,
    #[serde(deserialize_with = "nul")]
    pub inline: bool,
}

#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Embed {
    #[serde(rename = "type", deserialize_with = "nul")]
    pub kind: String,
    #[serde(deserialize_with = "nul")]
    pub title: String,
    #[serde(deserialize_with = "nul")]
    pub description: String,
    #[serde(deserialize_with = "nul")]
    pub url: String,
    #[serde(deserialize_with = "optional_u32")]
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
    #[serde(deserialize_with = "message_flags")]
    pub flags: u32,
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
    #[serde(deserialize_with = "message_flags")]
    pub flags: u32,
    #[serde(deserialize_with = "nul")]
    pub content: String,
    pub edited_timestamp: Option<String>,
    pub pinned: bool,
    pub saved: Option<bool>,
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
    #[serde(deserialize_with = "reply")]
    pub referenced_message: Option<Box<Message>>,
    #[serde(deserialize_with = "nul")]
    pub message_reference: Option<Reference>,
    /// The thread started from it. Kept with the channels, not here.
    #[serde(deserialize_with = "nul")]
    pub thread: Option<Box<Channel>>,
    #[serde(deserialize_with = "nul")]
    pub message_snapshots: Vec<Snapshot>,
    pub call: Option<Call>,
    #[serde(deserialize_with = "nul")]
    pub nonce: serde_json::Value,
    pub poll: Option<Box<crate::polls::Poll>>,
}

fn optional_u32<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u32>, D::Error> {
    Ok(Option::<Snow>::deserialize(d)?.and_then(|s| s.0.try_into().ok()))
}

fn message_flags<'de, D: Deserializer<'de>>(d: D) -> Result<u32, D::Error> {
    Ok(optional_u32(d)?.unwrap_or_default())
}

pub const SUPPRESS_EMBEDS: u32 = 1 << 2;

impl Message {
    pub fn source_deleted(&self) -> bool {
        const COPY: u32 = 1 << 1;
        const DELETED: u32 = 1 << 3;
        self.flags & (COPY | DELETED) == (COPY | DELETED)
    }

    pub fn displayed(&self) -> &str {
        if self.source_deleted() {
            "[Original message deleted]"
        } else {
            &self.content
        }
    }

    pub fn editable(&self) -> bool {
        matches!(self.kind, 0 | 19)
            && self.poll.is_none()
            && self.message_snapshots.is_empty()
            && !self.source_deleted()
    }

    pub fn previews_hidden(&self) -> bool {
        self.flags & SUPPRESS_EMBEDS != 0
    }
}

/// What a message answers, but not what that one answered in turn: nothing shows it,
/// and a long chain would not fit on the stack.
fn reply<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Box<Message>>, D::Error> {
    thread_local! {
        static INSIDE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    if INSIDE.get() {
        return serde::de::IgnoredAny::deserialize(d).map(|_| None);
    }
    INSIDE.set(true);
    let m = Option::deserialize(d);
    INSIDE.set(false);
    m
}

#[derive(Deserialize, Clone, Copy, Default)]
#[serde(default)]
pub struct Reference {
    #[serde(deserialize_with = "oid")]
    pub channel_id: Id,
    #[serde(deserialize_with = "oid")]
    pub message_id: Id,
    /// 1 for a forwarded message, 0 for a reply.
    #[serde(rename = "type", deserialize_with = "nul")]
    pub kind: u8,
}

/// What a call message says about its call.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Call {
    #[serde(deserialize_with = "ids")]
    pub participants: Vec<Id>,
    pub ended_timestamp: Option<String>,
}

/// Message Update may leave fields out, so it is applied over the old message.
#[derive(Deserialize, Clone, Default)]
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
    pub pinned: Option<bool>,
    #[serde(deserialize_with = "optional_u32")]
    pub flags: Option<u32>,
    pub call: Option<Call>,
    pub thread: Option<Box<Channel>>,
    pub poll: Option<Box<crate::polls::Poll>>,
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
    /// Marked by hand, which may also go back.
    #[serde(deserialize_with = "nul")]
    pub manual: bool,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
pub struct Folder {
    #[serde(deserialize_with = "ids")]
    pub guild_ids: Vec<Id>,
    /// Its ID, name, colour and whatever else, kept as it came so that writing
    /// the order back loses nothing.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Settings {
    pub status: String,
    pub status_resets_at: Option<String>,
    pub status_resets_to: Option<String>,
    pub guild_folders: Vec<Folder>,
    #[serde(deserialize_with = "nul")]
    pub synced_preferences: String,
    #[serde(deserialize_with = "nul")]
    pub custom_status: CustomStatus,
    /// Who sees the full profile: 0 shared servers, 1 small ones, 2 friends.
    pub profile_privacy: u32,
    /// Who may send friend requests, as bits: friends of friends, people from
    /// shared servers, everyone.
    pub friend_source_flags: u32,
    pub default_guilds_restricted: bool,
    pub bot_default_guilds_restricted: bool,
    /// Servers whose members can't start a direct message.
    #[serde(deserialize_with = "ids")]
    pub restricted_guilds: Vec<Id>,
    #[serde(deserialize_with = "ids")]
    pub bot_restricted_guilds: Vec<Id>,
    #[serde(deserialize_with = "crate::reply::flags")]
    pub group_dm_add_permission_flags: Option<u8>,
    /// Sites that open without a question.
    #[serde(deserialize_with = "nul")]
    pub trusted_domains: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Override {
    pub muted: bool,
    /// Which messages light it up: 0 all, 1 mentions, 2 none, 3 inherit.
    #[serde(deserialize_with = "crate::notify::level")]
    pub unread_badges: Option<i32>,
    #[serde(deserialize_with = "nul")]
    pub mute_config: Muting,
    #[serde(deserialize_with = "crate::notify::level")]
    pub message_notifications: Option<i32>,
    /// What else Fluxer keeps here, to be sent back as it is.
    #[serde(flatten)]
    pub rest: serde_json::Map<String, serde_json::Value>,
}

/// When a mute ends. Empty for one without an end.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Muting {
    #[serde(deserialize_with = "nul")]
    pub end_time: String,
    /// The length that was chosen, in milliseconds.
    #[serde(deserialize_with = "crate::notify::duration")]
    pub selected_time_window: i64,
}
impl Muting {
    pub fn over(&self) -> bool {
        iso_secs(&self.end_time).is_some_and(|t| t <= crate::now())
    }
}

/// Notification levels: 0 all messages, 1 only mentions, 2 nothing, 3 inherit.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct GuildSettings {
    #[serde(deserialize_with = "oid")]
    pub guild_id: Id,
    #[serde(default = "crate::notify::inherit", deserialize_with = "crate::notify::guild_level")]
    pub message_notifications: i32,
    pub muted: bool,
    #[serde(deserialize_with = "nul")]
    pub mute_config: Muting,
    pub suppress_everyone: bool,
    pub suppress_roles: bool,
    pub mobile_push: Option<bool>,
    #[serde(deserialize_with = "nul")]
    pub hide_muted_channels: bool,
    #[serde(deserialize_with = "crate::notify::level")]
    pub unread_badges: Option<i32>,
    #[serde(deserialize_with = "nul")]
    pub channel_overrides: HashMap<String, Override>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Relationship {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    /// 1 friend, 2 blocked, 3 asked by them, 4 asked by me.
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(deserialize_with = "nul")]
    pub nickname: String,
    pub user: Option<Box<User>>,
}

/// Whether someone is here, outside of any member list.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Here {
    pub user: User,
    #[serde(flatten)]
    pub presence: Presence,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Ready {
    /// Taken from `user`, which other people's records don't have.
    #[serde(skip)]
    pub traits: Vec<String>,
    #[serde(skip)]
    pub own: crate::notices::Own,
    pub session_id: String,
    pub user: User,
    pub guilds: Vec<GuildIn>,
    pub private_channels: Vec<Channel>,
    pub pinned_dms: crate::direct::Pins,
    pub relationships: Vec<Relationship>,
    #[serde(deserialize_with = "nul")]
    pub presences: Vec<Here>,
    pub users: Vec<User>,
    pub read_states: Vec<ReadState>,
    #[serde(deserialize_with = "nul")]
    pub user_settings: Settings,
    pub user_guild_settings: Vec<GuildSettings>,
    #[serde(deserialize_with = "nul")]
    pub notes: HashMap<Id, String>,
}

/// Someone's place in a voice channel or call.
#[derive(Deserialize, Clone, Default, PartialEq, Debug)]
#[serde(default)]
pub struct VoiceState {
    #[serde(deserialize_with = "oid")]
    pub guild_id: Id,
    /// 0 when they left.
    #[serde(deserialize_with = "oid")]
    pub channel_id: Id,
    #[serde(deserialize_with = "oid")]
    pub user_id: Id,
    #[serde(deserialize_with = "nul")]
    pub connection_id: String,
    /// The app that is there with this connection. It gets another one when it comes back.
    #[serde(deserialize_with = "nul")]
    pub session_id: String,
    /// By a moderator, and by themselves.
    pub mute: bool,
    pub deaf: bool,
    pub self_mute: bool,
    pub self_deaf: bool,
    pub self_stream: bool,
    #[serde(deserialize_with = "nul")]
    pub viewer_stream_keys: Vec<String>,
    #[serde(deserialize_with = "nul")]
    pub self_video: bool,
    #[serde(deserialize_with = "nul")]
    pub is_mobile: bool,
    /// These two together say what someone does in a stage, see `part`.
    pub suppress: bool,
    #[serde(deserialize_with = "nul")]
    pub request_to_speak_timestamp: String,
    #[serde(deserialize_with = "nul")]
    pub version: u64,
    #[serde(deserialize_with = "nul")]
    pub member: Option<Box<Member>>,
}

#[derive(Deserialize, Clone, Default)]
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
    #[serde(deserialize_with = "nul")]
    pub src: String,
    #[serde(deserialize_with = "nul")]
    pub proxy_src: String,
    #[serde(deserialize_with = "nul")]
    pub content_type: String,
    #[serde(deserialize_with = "nul")]
    pub width: u32,
    #[serde(deserialize_with = "nul")]
    pub height: u32,
    #[serde(deserialize_with = "nul")]
    pub media: HashMap<String, GifFormat>,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct GifFormat {
    #[serde(deserialize_with = "nul")]
    pub src: String,
    #[serde(deserialize_with = "nul")]
    pub proxy_src: String,
    #[serde(deserialize_with = "nul")]
    pub width: u32,
    #[serde(deserialize_with = "nul")]
    pub height: u32,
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
    #[serde(deserialize_with = "nul")]
    pub nick: String,
}

/// An account elsewhere or a website someone proved to be theirs.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Connection {
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub url: String,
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
    #[serde(deserialize_with = "nul")]
    pub connected_accounts: Vec<Connection>,
    /// They only show the rest to people closer to them.
    pub profile_limited: bool,
    pub timezone_offset: Option<i32>,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct FavSource {
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(deserialize_with = "nul")]
    pub url: String,
    #[serde(deserialize_with = "oid")]
    pub channel_id: Id,
    #[serde(deserialize_with = "oid")]
    pub message_id: Id,
    #[serde(deserialize_with = "oid")]
    pub attachment_id: Id,
    pub embed_index: Option<u32>,
    #[serde(deserialize_with = "nul")]
    pub provider: String,
    #[serde(deserialize_with = "nul")]
    pub slug: String,
}

#[derive(Deserialize, Clone, Default, Debug)]
#[serde(default)]
pub struct Favorite {
    #[serde(deserialize_with = "id")]
    pub id: Id,
    pub kind: String,
    #[serde(deserialize_with = "nul")]
    pub name: String,
    #[serde(deserialize_with = "nul")]
    pub alt_text: String,
    #[serde(deserialize_with = "nul")]
    pub tags: Vec<String>,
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

impl Favorite {
    pub fn send_url(&self) -> &str {
        if self.source.kind == "provider" && !self.source.url.is_empty() {
            &self.source.url
        } else {
            &self.url
        }
    }
}

/// What is kept of a guild member; the rest of them is in the user list.
#[derive(Default, PartialEq)]
pub struct Mem {
    pub nick: String,
    pub roles: Vec<Id>,
    pub avatar: String,
    pub no_avatar: bool,
    pub reply_flags: u8,
    /// When a timeout ends, in Unix seconds.
    pub quiet: i64,
}
impl Member {
    pub fn reply_flags(&self) -> u8 {
        self.mention_reply_flags.or(self.mention_flags).unwrap_or_default()
    }
}
impl From<Member> for Mem {
    fn from(m: Member) -> Mem {
        let quiet = iso_secs(&m.communication_disabled_until).unwrap_or(0);
        Mem {
            reply_flags: m.reply_flags(),
            nick: m.nick,
            roles: m.roles,
            avatar: m.avatar,
            no_avatar: m.profile_flags & 1 != 0,
            quiet,
        }
    }
}

/// One line of the member list: a heading or a person.
#[derive(Clone, PartialEq, Debug)]
pub enum MemberRow {
    /// Label, count and the role ID, or zero for a presence group.
    Group(String, u32, Id),
    /// Who, whether they are here if that is known, and what they say they are doing.
    Person(Id, Option<Mark>, String),
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct MemberGroup {
    pub id: String,
    pub count: u32,
}

#[derive(Deserialize, Serialize, Default, Clone, PartialEq, Debug)]
#[serde(default)]
pub struct CustomStatus {
    #[serde(deserialize_with = "nul")]
    pub text: String,
    pub expires_at: Option<String>,
    pub emoji_id: Option<String>,
    pub emoji_name: Option<String>,
}
impl CustomStatus {
    /// How Fluxer wants it back; nothing at all clears it.
    pub fn wire(&self) -> serde_json::Value {
        if *self == CustomStatus::default() {
            return serde_json::Value::Null;
        }
        let mut v = serde_json::json!(self);
        if self.text.is_empty() {
            v["text"] = serde_json::Value::Null;
        }
        v
    }
}

/// The signed-in account, with what its profile says.
#[derive(Deserialize, Clone, Default)]
#[serde(default)]
pub struct Account {
    #[serde(flatten)]
    pub zone: crate::me::zone::Zone,
    #[serde(deserialize_with = "nul")]
    pub account_limited: bool,
    #[serde(deserialize_with = "nul")]
    pub account_tier: String,
    #[serde(flatten)]
    pub user: User,
    #[serde(flatten)]
    pub profile: ProfileData,
    /// Such as "premium"; instances grant some things by them.
    #[serde(deserialize_with = "nul")]
    pub traits: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Presence {
    #[serde(deserialize_with = "nul")]
    pub status: String,
    pub custom_status: Option<CustomStatus>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ListedMember {
    #[serde(flatten)]
    pub member: Member,
    pub presence: Option<Presence>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct MemberItem {
    pub member: Option<ListedMember>,
    pub group: Option<MemberGroup>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct MemberOp {
    pub op: String,
    pub range: (usize, usize),
    pub items: Vec<MemberItem>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct MemberListEv {
    #[serde(deserialize_with = "id")]
    pub guild_id: Id,
    #[serde(deserialize_with = "oid")]
    pub channel_id: Id,
    pub groups: Vec<MemberGroup>,
    pub ops: Vec<MemberOp>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Pin {
    pub pinned_at: Option<String>,
    pub message: Message,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Pins {
    pub has_more: bool,
    pub items: Vec<Pin>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Found {
    pub messages: Vec<Message>,
    pub total: u32,
    /// The server is still reading old messages.
    pub indexing: bool,
    /// The threads some of them are in.
    #[serde(deserialize_with = "nul")]
    pub threads: Vec<Channel>,
}

/// A membership, sent apart from its thread.
#[derive(Deserialize, Clone, Copy, Default)]
#[serde(default)]
pub struct Joined {
    #[serde(deserialize_with = "oid")]
    pub id: Id,
    #[serde(flatten)]
    pub member: ThreadMember,
}

/// Older threads of a channel, or found ones.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ThreadPage {
    pub threads: Vec<Channel>,
    #[serde(deserialize_with = "nul")]
    pub members: Vec<Joined>,
    pub has_more: bool,
    #[serde(deserialize_with = "nul")]
    pub first_messages: Vec<Message>,
    /// Set instead of everything else while the server is still indexing.
    #[serde(deserialize_with = "nul")]
    pub code: String,
}

/// The active threads of a server, or of some of its channels.
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ThreadSync {
    #[serde(deserialize_with = "id")]
    pub guild_id: Id,
    #[serde(deserialize_with = "nul")]
    pub channel_ids: Option<Vec<Snow>>,
    pub threads: Vec<Channel>,
    pub members: Vec<Joined>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ThreadPeople {
    #[serde(deserialize_with = "id")]
    pub thread_id: Id,
    #[serde(deserialize_with = "nul")]
    pub members: Vec<ThreadPerson>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct ThreadPerson {
    #[serde(deserialize_with = "oid")]
    pub user_id: Id,
    pub member: Option<Member>,
    pub presence: Option<Presence>,
}

#[derive(Default)]
pub struct Guild {
    /// Whether moderators need two-factor authentication.
    pub mfa: bool,
    pub member_dms_disabled: bool,
    pub features: Vec<String>,
    pub warning: u64,
    pub announcements_off: bool,
    pub nsfw: bool,
    pub id: Id,
    pub owner: Id,
    pub name: String,
    pub icon: String,
    pub banner: Option<Box<str>>,
    pub roles: HashMap<Id, Role>,
    pub emojis: Vec<Emoji>,
    pub stickers: Vec<crate::stickers::GuildSticker>,
    pub members: HashMap<Id, Mem>,
    /// Whether it can have threads and forums.
    pub threads: bool,
    /// Everything older than this ID was there before this account came.
    pub joined: Id,
    /// What the server wants people to be notified about.
    pub level: i32,
    pub large: bool,
    /// Who is online, and everyone.
    pub count: Option<(u32, u32)>,
}
impl Guild {
    /// Remembers someone. Says whether they look different from before.
    pub fn meet(&mut self, user: Id, m: Member) -> bool {
        let new = Mem::from(m);
        if self.members.get(&user) == Some(&new) {
            return false;
        }
        self.members.insert(user, new);
        true
    }

    pub fn icon_role(&self, user: Id) -> Option<&Role> {
        self.members
            .get(&user)?
            .roles
            .iter()
            .filter_map(|id| self.roles.get(id))
            .filter(|r| r.icon.is_some() || r.unicode_emoji.is_some())
            .max_by_key(|r| (r.position, std::cmp::Reverse(r.id)))
    }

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

/// The lowest ID something made at that time can have.
pub fn first_id(secs: i64) -> Id {
    ((secs.max(0) as u64 * 1000).saturating_sub(EPOCH)) << 22
}

/// The reverse of `iso_secs`.
pub fn iso(secs: i64) -> String {
    let (day, s) = (secs.div_euclid(86400) + 719_468, secs.rem_euclid(86400));
    let era = day.div_euclid(146_097);
    let doe = day.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.000Z", s / 3600, s / 60 % 60, s % 60)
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
        for t in [0, 951_782_400, 1_709_208_001, 1_798_761_599, 4_102_444_800] {
            assert_eq!(iso_secs(&iso(t)), Some(t));
        }
        assert_eq!(iso(1_709_208_001), "2024-02-29T12:00:01.000Z");
    }

    #[test]
    fn a_long_chain_of_replies_fits_on_the_stack() {
        let one = |id: u32| format!(r#"{{"id":"{id}","channel_id":"2","author":{{"id":"3"}},"referenced_message":"#);
        let deep: String = (1..5000).map(one).collect::<String>() + "null" + &"}".repeat(4999);
        let read = move || serde_json::from_str::<Message>(&deep);
        // As large as the threads that read them.
        let m = std::thread::Builder::new().stack_size(512 << 10).spawn(read).unwrap().join().unwrap().unwrap();
        let r = m.referenced_message.unwrap();
        assert_eq!((m.id, r.id), (1, 2));
        assert!(r.referenced_message.is_none());
        // The next message is read the same way.
        let m: Message = serde_json::from_str(&(one(1) + &one(2) + "null}}")).unwrap();
        assert!(m.referenced_message.is_some());
    }

    #[test]
    fn unicode_emoji_match_with_or_without_variation_selector() {
        let e = |n: &str, id| Emoji { id, name: n.into(), animated: false };
        assert!(e("❤️", 0) == e("❤", 0));
        assert!(e("a", 1) == e("renamed", 1));
        assert!(e("a", 1) != e("a", 2));
    }
}
