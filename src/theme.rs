//! Themes are TOML files. Some are built in; any file in ~/.config/nyxr/themes
//! adds one, or replaces a built-in theme of the same name.

use crate::canvas::Color;
use crate::tint;
use serde::{de::Error, Deserialize, Deserializer};
use std::path::PathBuf;

fn hex<'de, D: Deserializer<'de>>(d: D) -> Result<Color, D::Error> {
    let s = String::deserialize(d)?;
    parse_hex(&s).ok_or_else(|| D::Error::custom(format!("bad colour {s:?}, use #rrggbb or #rrggbbaa")))
}

pub fn parse_hex(s: &str) -> Option<Color> {
    let h = s.strip_prefix('#')?;
    if !h.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    match h.len() {
        6 => Some(0xff00_0000 | v),
        8 => Some(v.rotate_right(8)),
        _ => None,
    }
}

fn hexes<'de, D: Deserializer<'de>>(d: D) -> Result<[Color; 6], D::Error> {
    let v = Vec::<String>::deserialize(d)?;
    let v: Option<Vec<Color>> = v.iter().map(|s| parse_hex(s)).collect();
    v.and_then(|v| v.try_into().ok()).ok_or_else(|| D::Error::custom("avatars needs six colours, #rrggbb"))
}

/// A colour as theme files write it.
pub fn hex_of(c: Color) -> String {
    match c >> 24 {
        255 => format!("#{:06x}", c & 0xff_ffff),
        _ => format!("#{:08x}", c.rotate_left(8)),
    }
}

macro_rules! colors { ($($f:ident),* $(,)?) => {
    #[derive(Deserialize, Clone, Debug)]
    #[serde(deny_unknown_fields)]
    pub struct Colors {
        $(#[serde(deserialize_with = "hex")] pub $f: Color,)*
        /// Behind the letter of people without a picture.
        #[serde(deserialize_with = "hexes")]
        pub avatars: [Color; 6],
    }
    impl Colors {
        fn list(&self) -> Vec<(&'static str, Color)> {
            vec![$((stringify!($f), self.$f),)*]
        }
    }
} }
colors!(
    bg,
    sidebar,
    rail,
    raised,
    input,
    hover,
    selected,
    selected_text,
    border,
    bright,
    text,
    muted,
    faint,
    accent,
    on_accent,
    link,
    mention,
    mention_bg,
    highlight,
    code_bg,
    code_text,
    code_keyword,
    code_string,
    code_number,
    code_comment,
    danger,
    on_danger,
    online,
    idle,
    avatar_text,
);

/// Each font can be a list, such as "Inter, Noto Sans": the first one that is
/// installed is used.
#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Fonts {
    pub ui: String,
    pub names: String,
    pub code: String,
    pub size: f32,
    pub name_size: f32,
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Rule {
    None,
    Single,
    Double,
}

#[derive(Deserialize, Clone, Debug)]
#[serde(deny_unknown_fields)]
pub struct Shape {
    pub radius: i32,
    /// Percent of the avatar's size: 0 is square, 50 is a circle.
    pub avatar_radius: i32,
    pub border: i32,
    pub rule: Rule,
    /// Space above a new speaker, in logical pixels.
    pub message_gap: i32,
    pub author_prefix: String,
    pub author_suffix: String,
    pub lowercase_categories: bool,
    pub bold_names: bool,
    /// The least contrast of colours that others choose, such as those of roles.
    pub contrast: f32,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Theme {
    #[serde(skip)]
    pub name: String,
    pub colors: Colors,
    /// Original palette and the local percentage, only when changed.
    #[serde(skip)]
    pub(crate) saturation: Option<Box<(Colors, i32)>>,
    pub fonts: Fonts,
    pub shape: Shape,
}

macro_rules! builtin { ($($n:literal),*) => {
    const BUILTIN: &[(&str, &str)] = &[$(($n, include_str!(concat!("../themes/", $n, ".toml")))),*];
} }
builtin!(
    "wired",
    "dusk",
    "plain",
    "page",
    "pitch",
    "beacon",
    "carbon",
    "tram",
    "phosphor",
    "porcelain",
    "kiln",
    "orchard",
    "soundings",
    "gelato",
    "cabaret",
    "print",
    "familiar-dark",
    "familiar-light"
);

/// A theme file is far smaller than this.
pub const MOST: usize = 16 << 10;

pub fn dir() -> PathBuf {
    crate::config_dir().join("themes")
}

/// Where a theme of this name is kept. None for names that could lead elsewhere.
pub fn file(name: &str) -> Option<PathBuf> {
    let bad = name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', '\0']);
    (!bad).then(|| dir().join(format!("{name}.toml")))
}

/// The text of someone's own theme, if there is a file of that name.
pub fn read(name: &str) -> Option<String> {
    use std::io::Read;
    let mut s = String::new();
    std::fs::File::open(file(name)?).ok()?.take(4 * MOST as u64).read_to_string(&mut s).ok()?;
    Some(s)
}

/// Values a theme file leaves out come from the theme named in `base`
/// (Dusk when unset), so a custom theme can be just a few lines.
pub fn parse(name: &str, src: &str) -> Result<Theme, String> {
    let mut over: toml::Table = src.parse().map_err(|e| format!("{e}"))?;
    let base = match over.remove("base") {
        Some(v) => v.as_str().unwrap_or("").to_string(),
        None => "dusk".into(),
    };
    let base = BUILTIN.iter().find(|b| b.0 == base).ok_or(format!("unknown base theme {base:?}"))?.1;
    let mut full: toml::Table = base.parse().map_err(|e| format!("{e}"))?;
    for (k, v) in over {
        match (full.get_mut(&k).and_then(|t| t.as_table_mut()), v) {
            (Some(t), toml::Value::Table(v)) => {
                // Code in the colours of another theme may not be readable here.
                let other = ["bg", "code_bg", "code_text"].iter().any(|k| v.contains_key(*k));
                let gone =
                    ["code_keyword", "code_string", "code_number", "code_comment"].map(|k| (k, !v.contains_key(k)));
                t.extend(v);
                if let Some(plain) = t.get("code_text").cloned().filter(|_| other) {
                    gone.iter().filter(|g| g.1).for_each(|g| drop(t.insert(g.0.into(), plain.clone())));
                }
            }
            _ => return Err(format!("unknown section {k:?}")),
        }
    }
    newer(&mut full);
    let mut t: Theme = full.try_into().map_err(|e| format!("{e}"))?;
    t.name = name.into();
    // `nan` is a number in a theme file, and clamping keeps it.
    let sane = |v: f32, or: f32, lo: f32, hi: f32| if v.is_nan() { or } else { v.clamp(lo, hi) };
    t.fonts.size = sane(t.fonts.size, 14.0, 8.0, 40.0);
    t.fonts.name_size = sane(t.fonts.name_size, 14.0, 8.0, 40.0);
    t.shape.radius = t.shape.radius.clamp(0, 40);
    t.shape.avatar_radius = t.shape.avatar_radius.clamp(0, 50);
    t.shape.message_gap = t.shape.message_gap.clamp(4, 32);
    t.shape.border = t.shape.border.clamp(0, 6);
    t.shape.contrast = sane(t.shape.contrast, 3.0, 1.0, 7.0);
    Ok(t)
}

/// Fills in what was added after the first themes were written.
fn newer(full: &mut toml::Table) {
    if let Some(c) = full.get_mut("colors").and_then(|c| c.as_table_mut()) {
        if let Some(v) = c.get("on_accent").cloned() {
            c.entry("on_danger").or_insert(v);
        }
        if !c.contains_key("highlight") {
            // The line of a mention, unless its words have nearly that colour already.
            let hue = |k: &str| c.get(k).and_then(|v| v.as_str()).and_then(parse_hex).map(tint::hue);
            let near = hue("mention").flatten().is_some_and(|h| (h - 48.0).abs() < 25.0);
            let own = if near { c.get("accent").cloned() } else { None };
            c.insert("highlight".into(), own.unwrap_or("#eac532".into()));
        }
        c.entry("online").or_insert("#4aa86a".into());
        c.entry("idle").or_insert("#d9983a".into());
        c.entry("avatar_text").or_insert("#ffffff".into());
        let six = ["#4641d9", "#f0b100", "#00bba7", "#2b7fff", "#ad46ff", "#6a7282"];
        c.entry("avatars").or_insert(six.map(toml::Value::from).to_vec().into());
    }
    if let Some(s) = full.get_mut("shape").and_then(|s| s.as_table_mut()) {
        s.entry("message_gap").or_insert(12.into());
        s.entry("contrast").or_insert(3.0.into());
    }
}

impl Theme {
    pub fn original_colours(&self) -> &Colors {
        self.saturation.as_ref().map_or(&self.colors, |s| &s.0)
    }

    /// Resolve accents once, always from the colours the theme supplied.
    pub fn saturate(&mut self, percent: i32) {
        if percent == 100 {
            if let Some(original) = self.saturation.take() {
                self.colors = original.0;
            }
            return;
        }
        let original = self.saturation.get_or_insert_with(|| Box::new((self.colors.clone(), percent)));
        original.1 = percent;
        let c = &mut self.colors;
        let raw = &original.0;
        for (out, col) in [
            (&mut c.accent, raw.accent),
            (&mut c.on_accent, raw.on_accent),
            (&mut c.selected, raw.selected),
            (&mut c.selected_text, raw.selected_text),
            (&mut c.link, raw.link),
            (&mut c.mention, raw.mention),
            (&mut c.mention_bg, raw.mention_bg),
            (&mut c.highlight, raw.highlight),
            (&mut c.danger, raw.danger),
            (&mut c.on_danger, raw.on_danger),
            (&mut c.online, raw.online),
            (&mut c.idle, raw.idle),
        ] {
            *out = tint::saturate(col, percent);
        }
    }

    /// A colour someone else chose, made readable on this theme.
    pub fn readable(&self, c: Color) -> Color {
        let on = [self.colors.bg, self.colors.sidebar, self.colors.raised];
        let c = self.saturation.as_ref().map_or(c, |s| tint::saturate(c, s.1));
        tint::readable(c, &on, self.shape.contrast)
    }

    pub fn dark(&self) -> bool {
        tint::pole(self.colors.bg) == 0xffff_ffff
    }

    /// The whole theme as a file. Reading it gives the same theme.
    pub fn to_toml(&self) -> String {
        let text = |s: &str| toml::Value::from(s).to_string();
        let mut out = String::from("[colors]\n");
        for (k, c) in self.original_colours().list() {
            out += &format!("{k} = \"{}\"\n", hex_of(c));
        }
        let six = self.original_colours().avatars.map(|c| format!("\"{}\"", hex_of(c))).join(", ");
        out += &format!("avatars = [{six}]\n");
        let (f, s) = (&self.fonts, &self.shape);
        out += &format!("\n[fonts]\nui = {}\nnames = {}\ncode = {}\n", text(&f.ui), text(&f.names), text(&f.code));
        out += &format!("size = {:?}\nname_size = {:?}\n", f.size, f.name_size);
        out +=
            &format!("\n[shape]\nradius = {}\navatar_radius = {}\nborder = {}\n", s.radius, s.avatar_radius, s.border);
        let rule = match s.rule {
            Rule::None => "none",
            Rule::Single => "single",
            Rule::Double => "double",
        };
        out += &format!("rule = \"{rule}\"\nauthor_prefix = {}\n", text(&s.author_prefix));
        out += &format!("author_suffix = {}\n", text(&s.author_suffix));
        out += &format!("lowercase_categories = {}\nbold_names = {}\n", s.lowercase_categories, s.bold_names);
        if s.message_gap != 12 {
            out += &format!("message_gap = {}\n", s.message_gap);
        }
        out + &format!("contrast = {:?}\n", s.contrast)
    }
}

pub fn load(name: &str) -> Result<Theme, String> {
    if let Some(src) = read(name) {
        return parse(name, &src);
    }
    let b = BUILTIN.iter().find(|b| b.0 == name).ok_or(format!("no theme called {name:?}"))?;
    parse(name, b.1)
}

pub fn is_builtin(name: &str) -> bool {
    BUILTIN.iter().any(|b| b.0 == name)
}

/// The text to hand a theme on with.
pub fn source(name: &str) -> Option<String> {
    read(name).or_else(|| BUILTIN.iter().find(|b| b.0 == name).map(|b| b.1.into()))
}

/// The themes in the folder.
pub fn own() -> Vec<String> {
    let mut v = Vec::new();
    for p in std::fs::read_dir(dir()).into_iter().flatten().flatten().map(|e| e.path()) {
        if p.extension().is_some_and(|e| e == "toml") {
            v.extend(p.file_stem().and_then(|s| s.to_str()).filter(|s| file(s).is_some()).map(str::to_string));
        }
    }
    v.sort();
    v
}

pub(crate) fn builtin_names() -> impl Iterator<Item = &'static str> {
    BUILTIN.iter().map(|b| b.0)
}

/// Built-in themes that no own theme stands in for.
pub fn builtin() -> Vec<String> {
    builtin_names().map(str::to_string).filter(|n| file(n).is_none_or(|p| !p.exists())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_themes_parse() {
        for (n, s) in BUILTIN {
            parse(n, s).unwrap();
        }
    }

    #[test]
    fn partial_theme_inherits_from_its_base() {
        let t = parse("x", "base = \"wired\"\n[colors]\naccent = \"#ff000080\"").unwrap();
        assert_eq!(t.colors.accent, 0x80ff_0000);
        assert_eq!(t.fonts.names, "PxPlus IBM VGA 8x16");
    }

    #[test]
    fn older_themes_get_what_is_new() {
        let t = parse("x", "[colors]\non_accent = \"#123456\"").unwrap();
        assert_eq!((t.colors.on_danger, t.colors.avatar_text), (0xff12_3456, 0xffff_ffff));
        assert_eq!((t.colors.avatars[1], t.shape.contrast), (0xfff0_b100, 3.0));
        // Code stays in one colour on a theme that knows no others.
        let t = parse("x", "[colors]\nbg = \"#ffffff\"\ncode_text = \"#101010\"\ncode_string = \"#202020\"").unwrap();
        assert_eq!((t.colors.code_keyword, t.colors.code_string), (0xff10_1010, 0xff20_2020));
    }

    #[test]
    fn builtin_themes_can_be_read() {
        use crate::tint::tests::{behind, trouble};
        use crate::tint::{contrast, least};
        for (n, s) in BUILTIN {
            let t = parse(n, s).unwrap();
            let c = &t.colors;
            let body = if matches!(*n, "beacon" | "print") { 7.0 } else { 4.5 };
            // The first two stay as they are.
            let old = matches!(*n, "wired" | "dusk");
            let bad = trouble(c, body, if body == 7.0 { body } else { 3.0 });
            assert!(bad.is_empty(), "{n}: {bad:?}");
            let on = behind(c);
            if !old {
                assert!(least(c.faint, &on[..4]) >= 3.0, "{n}: faint {}", least(c.faint, &on[..4]));
                assert!(least(c.link, &on[..4]) >= 4.5, "{n}: link {}", least(c.link, &on[..4]));
                let at = [tint::over(c.bg, c.mention_bg), tint::over(c.raised, c.mention_bg)];
                assert!(least(c.mention, &at) >= 4.5, "{n}: mention {}", least(c.mention, &at));
                assert!(least(c.danger, &on[..4]) >= 4.5, "{n}: danger {}", least(c.danger, &on[..4]));
                assert!(contrast(c.on_danger, c.danger) >= 4.5, "{n}: badge");
                for a in c.avatars {
                    assert!(contrast(a, c.avatar_text) >= 4.5, "{n}: avatar {a:x} {}", contrast(a, c.avatar_text));
                }
            }
            // Colours of roles, from black to white.
            for r in [0xff00_0000, 0xffff_ffff, 0xffff_ff00, 0xff00_00ff, 0xff9c_bfae, 0xffe0_907c] {
                assert!(least(t.readable(r), &[c.bg, c.sidebar, c.raised]) >= t.shape.contrast, "{n}: role {r:x}");
            }
        }
    }

    #[test]
    fn new_palettes_hold_up_under_hover_and_mentions() {
        for (n, src) in BUILTIN {
            if matches!(*n, "wired" | "dusk" | "plain" | "page" | "pitch" | "beacon" | "carbon" | "tram") {
                continue;
            }
            let t = parse(n, src).unwrap();
            let c = t.colors;
            let on = tint::tests::behind(&c);
            for col in [c.accent, c.link, c.mention, c.danger] {
                assert!(tint::least(col, &on) >= 4.5, "{n}: {col:x}");
            }
            assert!(tint::least(c.faint, &on) >= 3.0, "{n}: hint");
            assert!(tint::contrast(c.code_comment, tint::over(c.code_bg, c.hover)) >= 4.5, "{n}: comment");
        }
    }

    #[test]
    fn a_theme_survives_its_file() {
        for (n, s) in BUILTIN {
            let t = parse(n, s).unwrap();
            let again = parse(n, &t.to_toml()).unwrap();
            assert_eq!(format!("{t:?}"), format!("{again:?}"));
        }
        let mut t = parse("x", "").unwrap();
        t.shape.author_prefix = "\"\\' \u{1f}\n[colors]".into();
        assert_eq!(parse("x", &t.to_toml()).unwrap().shape.author_prefix, t.shape.author_prefix);
    }

    #[test]
    fn names_never_leave_the_folder() {
        for bad in ["", ".", "..", "../x", "/etc/passwd", "a/b", "a\\b", ".hidden", "a\0b"] {
            assert!(file(bad).is_none(), "{bad:?}");
        }
        assert!(file("my own-theme_2").unwrap().ends_with("themes/my own-theme_2.toml"));
    }

    #[test]
    fn odd_numbers_do_no_harm() {
        let t = parse("x", "[fonts]\nsize = nan\nname_size = inf\n[shape]\nradius = -5\ncontrast = nan").unwrap();
        assert_eq!((t.fonts.size, t.fonts.name_size, t.shape.radius, t.shape.contrast), (14.0, 40.0, 0, 3.0));
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(parse("x", "[colors]\navatars = [\"#ffffff\"]").is_err());
        assert!(parse("x", "[colors]\naccnt = \"#ffffff\"").is_err());
        assert!(parse("x", "[colors]\naccent = \"red\"").is_err());
        assert!(parse("x", "base = \"nope\"").is_err());
    }

    #[test]
    fn muted_channels_and_hints_stay_readable() {
        for (n, src) in BUILTIN {
            let c = parse(n, src).unwrap().colors;
            let dim = tint::mix(c.muted, c.sidebar, 0.35);
            let ratio = tint::contrast(dim, c.sidebar);
            assert!(ratio >= 3.0 && ratio < tint::contrast(c.muted, c.sidebar), "{n}: muted channel {ratio}");
            assert!(tint::least(c.faint, &[c.bg, c.sidebar, c.raised, c.input]) >= 3.0, "{n}: hint");
        }
    }

    #[test]
    fn serif_themes_use_book_faces_before_heavy_or_narrow_fallbacks() {
        let fonts = crate::text::Fonts::new();
        if fonts.families(false).any(|name| name == "Source Serif Pro") {
            for name in ["porcelain", "orchard"] {
                let t = load(name).unwrap();
                assert_ne!(fonts.pick(&t.fonts.names), "DejaVu Serif", "{name}");
            }
            assert_ne!(fonts.pick(&load("kiln").unwrap().fonts.ui), "Liberation Serif");
        }
    }
}
