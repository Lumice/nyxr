//! Themes are TOML files. Two are built in; any file in ~/.config/nyxr/themes
//! adds one, or replaces a built-in theme of the same name.

use crate::canvas::Color;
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

macro_rules! colors { ($($f:ident),* $(,)?) => {
    #[derive(Deserialize, Clone, Debug)]
    #[serde(deny_unknown_fields)]
    pub struct Colors { $(#[serde(deserialize_with = "hex")] pub $f: Color,)* }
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
    code_bg,
    code_text,
    danger,
);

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
    pub author_prefix: String,
    pub author_suffix: String,
    pub lowercase_categories: bool,
    pub bold_names: bool,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Theme {
    #[serde(skip)]
    pub name: String,
    pub colors: Colors,
    pub fonts: Fonts,
    pub shape: Shape,
}

const BUILTIN: [(&str, &str); 2] =
    [("wired", include_str!("../themes/wired.toml")), ("dusk", include_str!("../themes/dusk.toml"))];

pub fn dir() -> PathBuf {
    crate::config_dir().join("themes")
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
            (Some(t), toml::Value::Table(v)) => t.extend(v),
            _ => return Err(format!("unknown section {k:?}")),
        }
    }
    let mut t: Theme = full.try_into().map_err(|e| format!("{e}"))?;
    t.name = name.into();
    t.fonts.size = t.fonts.size.clamp(8.0, 40.0);
    t.fonts.name_size = t.fonts.name_size.clamp(8.0, 40.0);
    t.shape.radius = t.shape.radius.clamp(0, 40);
    t.shape.avatar_radius = t.shape.avatar_radius.clamp(0, 50);
    t.shape.border = t.shape.border.clamp(0, 6);
    Ok(t)
}

pub fn load(name: &str) -> Result<Theme, String> {
    if !name.contains(['/', '.']) {
        if let Ok(src) = std::fs::read_to_string(dir().join(format!("{name}.toml"))) {
            return parse(name, &src);
        }
    }
    let b = BUILTIN.iter().find(|b| b.0 == name).ok_or(format!("no theme called {name:?}"))?;
    parse(name, b.1)
}

pub fn names() -> Vec<String> {
    let mut v: Vec<String> = BUILTIN.iter().map(|b| b.0.to_string()).collect();
    if let Ok(rd) = std::fs::read_dir(dir()) {
        for p in rd.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|e| e == "toml") {
                if let Some(s) = p.file_stem().and_then(|s| s.to_str()) {
                    v.push(s.to_string());
                }
            }
        }
    }
    v.sort();
    v.dedup();
    v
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
    fn mistakes_are_reported() {
        assert!(parse("x", "[colors]\naccnt = \"#ffffff\"").is_err());
        assert!(parse("x", "[colors]\naccent = \"red\"").is_err());
        assert!(parse("x", "base = \"nope\"").is_err());
    }
}
