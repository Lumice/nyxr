//! Just enough protobuf to read favourites from the account's synced
//! preferences and to change favourite channels without touching the rest.

use crate::model::Id;

#[derive(Default, Clone)]
pub struct FavChannel {
    pub channel: Id,
    pub guild: Id,
    pub position: i64,
    pub nickname: String,
    /// The encoded message, kept so that rewriting never loses a field.
    raw: Vec<u8>,
}

#[derive(Default, Clone)]
pub struct Prefs {
    pub agreed: Vec<crate::age::Gate>,
    pub channels: Vec<FavChannel>,
    pub emoji: Vec<String>,
    pub tone: usize,
    pub frequent: Vec<String>,
    pub often_written: Vec<String>,
    pub stickers: Vec<Id>,
}

pub const EMOJI_PICKER: u64 = 20;
pub const STICKER_PICKER: u64 = 21;
const EMOJI: u64 = 23;
pub const TONES: [&str; 6] = ["", "\u{1f3fb}", "\u{1f3fc}", "\u{1f3fd}", "\u{1f3fe}", "\u{1f3ff}"];
const FAVORITES: u64 = 40;
const AGREEMENTS: u64 = 62;

fn varint(b: &mut &[u8]) -> Option<u64> {
    let mut v = 0u64;
    for i in 0..10 {
        let (&c, rest) = b.split_first()?;
        *b = rest;
        v |= ((c & 0x7f) as u64) << (7 * i);
        if c < 0x80 {
            return Some(v);
        }
    }
    None
}

fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push(v as u8 | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

struct FieldRef<'a> {
    no: u64,
    num: u64,
    data: &'a [u8],
    raw: &'a [u8],
}

/// Splits a message into fields. None means the bytes are not valid protobuf.
fn fields(mut b: &[u8]) -> Option<Vec<FieldRef<'_>>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let start = b;
        let tag = varint(&mut b)?;
        let (mut num, mut data) = (0, &b[..0]);
        match tag & 7 {
            0 => num = varint(&mut b)?,
            k @ (1 | 2 | 5) => {
                let n = match k {
                    1 => 8,
                    5 => 4,
                    _ => usize::try_from(varint(&mut b)?).ok()?,
                };
                data = b.get(..n)?;
                b = &b[n..];
            }
            _ => return None,
        }
        out.push(FieldRef { no: tag >> 3, num, data, raw: &start[..start.len() - b.len()] });
    }
    Some(out)
}

fn text(d: &[u8]) -> String {
    String::from_utf8_lossy(d).into_owned()
}

fn put_bytes(out: &mut Vec<u8>, no: u64, data: &[u8]) {
    put_varint(out, no << 3 | 2);
    put_varint(out, data.len() as u64);
    out.extend_from_slice(data);
}

/// Fluxer keeps separate use counts for reactions. Older accounts may have
/// only the general emoji counts. Break ties with the date of the last use.
fn frequent(picker: &[FieldRef<'_>], source: u64) -> Vec<String> {
    let mut ranked: Vec<_> = picker
        .iter()
        .filter(|f| f.no == source)
        .filter_map(|f| {
            let pair = fields(f.data)?;
            let key = pair.iter().find(|f| f.no == 1)?.data;
            let stats = fields(pair.iter().find(|f| f.no == 2)?.data)?;
            let number = |n| stats.iter().find(|f| f.no == n).map_or(0, |f| f.num);
            Some((number(1), number(2), key))
        })
        .collect();
    ranked.sort_unstable_by_key(|&(count, last, _)| std::cmp::Reverse((count, last)));
    ranked.into_iter().take(42).map(|(_, _, key)| text(key)).collect()
}

impl Prefs {
    pub fn parse(b64: &str) -> Option<Prefs> {
        let bytes = unbase64(b64)?;
        let mut p = Prefs::default();
        for f in fields(&bytes)? {
            match f.no {
                EMOJI => {
                    for tone in fields(f.data)?.iter().filter(|f| f.no == 1) {
                        p.tone = TONES.iter().position(|t| t.as_bytes() == tone.data).unwrap_or(0);
                    }
                }
                EMOJI_PICKER => {
                    let picker = fields(f.data)?;
                    p.emoji.extend(picker.iter().filter(|f| f.no == 2).map(|f| text(f.data)));
                    p.often_written = frequent(&picker, 1);
                    p.frequent =
                        if picker.iter().any(|f| f.no == 4) { frequent(&picker, 4) } else { p.often_written.clone() };
                }
                STICKER_PICKER => p
                    .stickers
                    .extend(fields(f.data)?.iter().filter(|f| f.no == 2).filter_map(|f| last_id(&text(f.data)))),
                AGREEMENTS => {
                    use crate::age::Gate;
                    for item in fields(f.data)? {
                        if let Ok(id) = text(item.data).parse() {
                            match item.no {
                                1 => p.agreed.push(Gate::Channel(id)),
                                2 => p.agreed.push(Gate::Guild(id)),
                                3 => p.agreed.push(Gate::Category(id)),
                                _ => {}
                            }
                        }
                    }
                }
                FAVORITES => {
                    for c in fields(f.data)?.iter().filter(|f| f.no == 1) {
                        let mut fc = FavChannel { raw: c.data.to_vec(), ..Default::default() };
                        for f in fields(c.data)? {
                            match f.no {
                                1 => fc.channel = text(f.data).parse().unwrap_or(0),
                                2 => fc.guild = text(f.data).parse().unwrap_or(0),
                                4 => fc.position = f.num as i64,
                                5 => fc.nickname = text(f.data),
                                _ => {}
                            }
                        }
                        p.channels.push(fc);
                    }
                }
                _ => {}
            }
        }
        p.channels.sort_by_key(|c| c.position);
        Some(p)
    }
}

/// Replace only the skin tone, retaining unknown preferences inside EmojiState.
pub fn set_tone(b64: &str, index: usize) -> Option<String> {
    let bytes = unbase64(b64)?;
    let (mut out, mut state) = (Vec::new(), Vec::new());
    for field in fields(&bytes)? {
        if field.no == EMOJI {
            for f in fields(field.data)?.iter().filter(|f| f.no != 1) {
                state.extend_from_slice(f.raw);
            }
        } else {
            out.extend_from_slice(field.raw);
        }
    }
    put_bytes(&mut state, 1, TONES.get(index)?.as_bytes());
    put_bytes(&mut out, EMOJI, &state);
    Some(base64(&out))
}

/// Add one scope without dropping another client's choices or unknown fields.
pub fn agree(b64: &str, scope: crate::age::Gate) -> Option<String> {
    use crate::age::Gate;
    let (kind, id) = match scope {
        Gate::Channel(id) => (1, id),
        Gate::Guild(id) => (2, id),
        Gate::Category(id) => (3, id),
        Gate::Closed => return None,
    };
    let bytes = unbase64(b64)?;
    let (mut out, mut agreed) = (Vec::new(), Vec::new());
    let id = id.to_string();
    for field in fields(&bytes)? {
        if field.no != AGREEMENTS {
            out.extend_from_slice(field.raw);
        } else {
            if fields(field.data)?.iter().any(|f| f.no == kind && f.data == id.as_bytes()) {
                return Some(b64.into());
            }
            agreed.extend_from_slice(field.data);
        }
    }
    put_bytes(&mut agreed, kind, id.as_bytes());
    put_bytes(&mut out, AGREEMENTS, &agreed);
    Some(base64(&out))
}

/// The id at the end of `custom:<server>:<id>` or `<server>:<id>`.
pub fn last_id(key: &str) -> Option<Id> {
    key.rsplit(':').next()?.parse().ok()
}

/// Returns the preferences with one favourite of a picker added or removed. `same`
/// says which of the stored keys mean it.
pub fn toggle_pick(b64: &str, picker: u64, key: &str, same: impl Fn(&str) -> bool) -> Option<String> {
    let bytes = unbase64(b64)?;
    let (mut own, mut out, mut had) = (Vec::new(), Vec::new(), false);
    for f in fields(&bytes)? {
        if f.no != picker {
            out.extend_from_slice(f.raw);
            continue;
        }
        for g in fields(f.data)? {
            if g.no == 2 && same(&text(g.data)) {
                had = true;
            } else {
                own.extend_from_slice(g.raw);
            }
        }
    }
    if !had {
        put_bytes(&mut own, 2, key.as_bytes());
    }
    put_bytes(&mut out, picker, &own);
    Some(base64(&out))
}

/// Returns the preferences with one favourite channel added or removed.
pub fn toggle_channel(b64: &str, channel: Id, guild: Id) -> Option<String> {
    let bytes = unbase64(b64)?;
    let cur = Prefs::parse(b64)?;
    let mut fav = Vec::new();
    let mut out = Vec::new();
    for f in fields(&bytes)? {
        if f.no != FAVORITES {
            out.extend_from_slice(f.raw);
            continue;
        }
        for g in fields(f.data)?.iter().filter(|g| g.no != 1) {
            fav.extend_from_slice(g.raw);
        }
    }
    for c in cur.channels.iter().filter(|c| c.channel != channel) {
        put_bytes(&mut fav, 1, &c.raw);
    }
    if !cur.channels.iter().any(|c| c.channel == channel) {
        let mut m = Vec::new();
        put_bytes(&mut m, 1, channel.to_string().as_bytes());
        let guild = if guild == 0 { "@me".to_string() } else { guild.to_string() };
        put_bytes(&mut m, 2, guild.as_bytes());
        let pos = cur.channels.iter().map(|c| c.position).max().map_or(0, |p| p + 1);
        put_varint(&mut m, 4 << 3);
        put_varint(&mut m, pos as u64);
        put_bytes(&mut fav, 1, &m);
    }
    put_bytes(&mut out, FAVORITES, &fav);
    Some(base64(&out))
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64(b: &[u8]) -> String {
    let mut s = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            s.push(if i <= c.len() { B64[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' });
        }
    }
    s
}

pub fn unbase64(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() / 4 * 3);
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let c = match c {
            b'-' => b'+',
            b'_' => b'/',
            c => c,
        };
        acc = acc << 6 | B64.iter().position(|&b| b == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<u8> {
        let mut out = Vec::new();
        // An unknown field, a varint field and a favourites message with a
        // category, which must all survive a rewrite.
        put_bytes(&mut out, 7, b"keep me");
        put_varint(&mut out, 99 << 3);
        put_varint(&mut out, 1234567);
        let mut ch = Vec::new();
        put_bytes(&mut ch, 1, b"11");
        put_bytes(&mut ch, 2, b"22");
        put_bytes(&mut ch, 5, b"nick");
        let mut fav = Vec::new();
        put_bytes(&mut fav, 1, &ch);
        put_bytes(&mut fav, 2, b"\x0a\x01c");
        put_bytes(&mut out, FAVORITES, &fav);
        out
    }

    #[test]
    fn consent_keeps_other_scopes_and_favourites() {
        use crate::age::Gate;
        let mut b = base64(&sample());
        let scopes = [Gate::Channel(1), Gate::Category(2), Gate::Guild(3)];
        for scope in scopes {
            b = agree(&b, scope).unwrap();
            assert_eq!(agree(&b, scope).unwrap(), b);
        }
        let p = Prefs::parse(&b).unwrap();
        assert_eq!(p.agreed, scopes);
        assert!(unbase64(&b).unwrap().starts_with(&sample()));
    }

    #[test]
    fn base64_round_trips() {
        for n in 0..20u8 {
            let v: Vec<u8> = (0..n).map(|x| x.wrapping_mul(97)).collect();
            assert_eq!(unbase64(&base64(&v)).unwrap(), v);
        }
        assert_eq!(base64(b"hi"), "aGk=");
    }

    #[test]
    fn toggling_twice_restores_the_same_bytes() {
        let orig = base64(&sample());
        let on = toggle_channel(&orig, 33, 0).unwrap();
        let p = Prefs::parse(&on).unwrap();
        assert_eq!(p.channels.iter().map(|c| c.channel).collect::<Vec<_>>(), [11, 33]);
        assert_eq!(p.channels[0].nickname, "nick");
        let off = unbase64(&toggle_channel(&on, 33, 0).unwrap()).unwrap();
        let mut a: Vec<_> = fields(&off).unwrap().iter().map(|f| (f.no, f.num, f.data.len())).collect();
        let s = sample();
        let mut b: Vec<_> = fields(&s).unwrap().iter().map(|f| (f.no, f.num, f.data.len())).collect();
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn a_favourite_of_a_picker_comes_and_goes() {
        let mut picker = Vec::new();
        put_bytes(&mut picker, 1, b"usage");
        put_bytes(&mut picker, 2, b"5:6");
        let mut all = sample();
        put_bytes(&mut all, STICKER_PICKER, &picker);
        let orig = base64(&all);
        let is = |id: Id| move |k: &str| last_id(k) == Some(id);
        let on = toggle_pick(&orig, STICKER_PICKER, "5:7", is(7)).unwrap();
        assert_eq!(Prefs::parse(&on).unwrap().stickers, [6, 7]);
        assert_eq!(toggle_pick(&on, STICKER_PICKER, "5:7", is(7)).unwrap(), orig);
        // The first one there is.
        let on = toggle_pick(&orig, EMOJI_PICKER, "unicode:wave", |_| false).unwrap();
        assert_eq!(Prefs::parse(&on).unwrap().emoji, ["unicode:wave"]);
        assert!(toggle_pick("####", EMOJI_PICKER, "x", |_| false).is_none());
    }

    #[test]
    fn reaction_counts_come_before_general_usage() {
        let mut picker = Vec::new();
        for (kind, key, count) in [(1, "wave", 20), (4, "heart", 2), (4, "tada", 4)] {
            let mut item = Vec::new();
            put_bytes(&mut item, 1, key.as_bytes());
            put_bytes(&mut item, 2, &[8, count]);
            put_bytes(&mut picker, kind, &item);
        }
        let mut bytes = Vec::new();
        put_bytes(&mut bytes, EMOJI_PICKER, &picker);
        let p = Prefs::parse(&base64(&bytes)).unwrap();
        assert_eq!(p.frequent, ["tada", "heart"]);
        assert_eq!(p.often_written, ["wave"]);
    }

    #[test]
    fn writing_skin_tone_round_trips_without_changing_other_preferences() {
        let mut bytes = sample();
        let mut future = Vec::new();
        put_bytes(&mut future, 9, b"keep");
        put_bytes(&mut bytes, EMOJI, &future);
        let b = set_tone(&base64(&bytes), 3).unwrap();
        let p = Prefs::parse(&b).unwrap();
        let wave = emojis::get_by_shortcode("wave").unwrap();
        assert_eq!(p.toned(wave.as_str()), wave.with_skin_tone(emojis::SkinTone::Medium).unwrap().as_str());
        assert_eq!(p.toned("plain"), "plain");
        let reset = set_tone(&b, 0).unwrap();
        assert_eq!(Prefs::parse(&reset).unwrap().tone, 0);
        let saved = unbase64(&reset).unwrap();
        assert!(saved.starts_with(&sample()));
        assert!(saved.windows(future.len()).any(|w| w == future));
    }

    #[test]
    fn damaged_preferences_are_never_rewritten() {
        assert!(toggle_channel(&base64(b"\x0a\xff\x01"), 1, 1).is_none());
        assert!(toggle_channel("***", 1, 1).is_none());
        assert!(toggle_channel("", 1, 1).is_some());
    }
}
