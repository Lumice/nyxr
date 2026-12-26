//! Keyboard shortcuts: what they do, the keys for it, and changing them. Only
//! what differs from the keys as shipped is written to config.toml.

use crate::admin::{Line, Listing};
use crate::app::*;
use crate::me;
use std::fmt;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cmd {
    Find,
    Inbox,
    Search,
    People,
    Back,
    Forward,
    PrevChannel,
    NextChannel,
    PrevUnread,
    NextUnread,
    FirstUnread,
    MarkUnread,
    PrevServer,
    NextServer,
    Shortcuts,
    Settings,
    Themes,
    Emoji,
    Gifs,
    Saved,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Mute,
    Deafen,
    Streamer,
    Quit,
    Bold,
    Italic,
    Underline,
    Strike,
    Code,
    Spoiler,
}

const N: usize = 33;

/// On a Mac, "ctrl" stands for Command, and Option with an arrow moves by a word.
const MAC: bool = cfg!(target_os = "macos");

/// Each command: its name in config.toml, what it is called, and its keys as shipped.
const CMDS: [(Cmd, &str, &str, &str); N] = [
    (Cmd::Find, "find", "Find channels and commands", "ctrl+k"),
    (Cmd::Inbox, "inbox", "Inbox", "ctrl+shift+i"),
    (Cmd::Search, "search", "Search messages", "ctrl+f"),
    (Cmd::People, "members", "Member list", "ctrl+shift+u"),
    (Cmd::Back, "back", "Back to where you were", if MAC { "ctrl+[" } else { "alt+left" }),
    (Cmd::Forward, "forward", "Forward again", if MAC { "ctrl+]" } else { "alt+right" }),
    (Cmd::PrevChannel, "prev_channel", "Previous channel", "alt+up"),
    (Cmd::NextChannel, "next_channel", "Next channel", "alt+down"),
    (Cmd::PrevUnread, "prev_unread", "Previous unread channel", "shift+alt+up"),
    (Cmd::NextUnread, "next_unread", "Next unread channel", "shift+alt+down"),
    (Cmd::FirstUnread, "first_unread", "First unread message", "shift+pageup"),
    (Cmd::MarkUnread, "mark_unread", "Mark focused message unread", "alt+enter"),
    (Cmd::PrevServer, "prev_server", "Previous server", "ctrl+alt+up"),
    (Cmd::NextServer, "next_server", "Next server", "ctrl+alt+down"),
    (Cmd::Shortcuts, "shortcuts", "Keyboard shortcuts", "ctrl+/"),
    (Cmd::Settings, "settings", "Settings", "ctrl+,"),
    (Cmd::Themes, "themes", "Themes", "ctrl+t"),
    (Cmd::Emoji, "emoji", "Emoji", "ctrl+e"),
    (Cmd::Gifs, "gifs", "GIFs", "ctrl+g"),
    (Cmd::Saved, "saved", "Saved pictures and GIFs", "ctrl+s"),
    (Cmd::ZoomIn, "zoom_in", "Make everything larger", "ctrl+="),
    (Cmd::ZoomOut, "zoom_out", "Make everything smaller", "ctrl+-"),
    (Cmd::ZoomReset, "zoom_reset", "Normal size", "ctrl+0"),
    (Cmd::Mute, "mute", "Mute your microphone in a call", "ctrl+shift+m"),
    (Cmd::Deafen, "deafen", "Deafen in a call", "ctrl+shift+d"),
    (Cmd::Streamer, "streamer", "Streamer mode", ""),
    (Cmd::Quit, "quit", "Quit", "ctrl+q"),
    (Cmd::Bold, "bold", "Bold", "ctrl+b"),
    (Cmd::Italic, "italic", "Italic", "ctrl+i"),
    (Cmd::Underline, "underline", "Underline", "ctrl+u"),
    (Cmd::Strike, "strike", "Strikethrough", "ctrl+shift+s"),
    (Cmd::Code, "code", "Code", "ctrl+shift+e"),
    (Cmd::Spoiler, "spoiler", "Spoiler", "ctrl+shift+p"),
];

/// Keys with a name of their own.
const NAMED: [(&str, K); 13] = [
    ("enter", K::Enter),
    ("backspace", K::Back),
    ("delete", K::Del),
    ("left", K::Left),
    ("right", K::Right),
    ("up", K::Up),
    ("down", K::Down),
    ("home", K::Home),
    ("end", K::End),
    ("pageup", K::PgUp),
    ("pagedown", K::PgDn),
    ("tab", K::Tab),
    ("esc", K::Esc),
];

/// One key with what is held down with it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Combo {
    ctrl: bool,
    shift: bool,
    alt: bool,
    k: K,
    /// The character, where `k` is `Char`.
    ch: char,
}

impl Combo {
    fn new(ctrl: bool, shift: bool, alt: bool, k: K, ch: char) -> Combo {
        let ch = match ch.to_lowercase().next().unwrap_or(ch) {
            '+' => '=',
            '_' => '-',
            c => c,
        };
        // Shift is how most signs are typed, so it doesn't tell them apart.
        let shift = shift && (k != K::Char || ch.is_alphabetic() || ch == ' ');
        Combo { ctrl, shift, alt, k, ch: if k == K::Char { ch } else { '\0' } }
    }

    /// Shift+PageUp is the one shortcut without Ctrl or Alt.
    pub fn of(e: &KeyIn) -> Option<Combo> {
        let ch = e.text.chars().next();
        let ch = if e.k == K::Char { ch? } else { '\0' };
        let alt = e.alt && !(MAC && e.k == K::Char);
        (e.ctrl || alt || e.shift && e.k == K::PgUp).then(|| Combo::new(e.ctrl, e.shift, e.alt, e.k, ch))
    }

    /// Reads the form written to config.toml, such as `ctrl+shift+m`.
    fn parse(s: &str) -> Option<Combo> {
        let mut rest = s.trim().to_lowercase();
        let mut held = [false; 3];
        for (i, m) in ["ctrl+", "shift+", "alt+"].iter().enumerate() {
            if let Some(r) = rest.strip_prefix(m) {
                (held[i], rest) = (true, r.to_string());
            }
        }
        let (k, ch) = match NAMED.iter().find(|n| n.0 == rest) {
            Some(n) => (n.1, '\0'),
            None if rest == "space" => (K::Char, ' '),
            None => {
                let mut c = rest.chars();
                (K::Char, c.next().filter(|_| c.next().is_none())?)
            }
        };
        (held[0] || held[2] || held[1] && k == K::PgUp).then(|| Combo::new(held[0], held[1], held[2], k, ch))
    }

    fn name(&self) -> String {
        match self.k {
            K::Char if self.ch == ' ' => "space".into(),
            K::Char => self.ch.to_string(),
            k => NAMED.iter().find(|n| n.1 == k).map_or(String::new(), |n| n.0.into()),
        }
    }

    fn saved(&self) -> String {
        let held = [(self.ctrl, "ctrl+"), (self.shift, "shift+"), (self.alt, "alt+")];
        held.iter().filter(|h| h.0).map(|h| h.1).collect::<String>() + &self.name()
    }
}

impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (ctrl, alt) = if MAC { ("Cmd+", "Option+") } else { ("Ctrl+", "Alt+") };
        for (on, name) in [(self.ctrl, ctrl), (self.shift, "Shift+"), (self.alt, alt)] {
            if on {
                f.write_str(name)?;
            }
        }
        let name = match self.name().as_str() {
            "=" => "Plus".into(),
            "-" => "Minus".into(),
            "pageup" => "PageUp".into(),
            "pagedown" => "PageDown".into(),
            s => {
                let mut c = s.chars();
                c.next().map(|a| a.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
            }
        };
        f.write_str(&name)
    }
}

/// Keys that already work on the text being written.
fn reserved(c: Combo) -> Option<&'static str> {
    if MAC && c.ctrl != c.alt {
        match c.k {
            K::Left | K::Right => return Some("moving in the text"),
            K::Back | K::Del => return Some("deleting text"),
            _ => {}
        }
    }
    if !c.ctrl || c.alt {
        return None;
    }
    match (c.k, c.ch) {
        (K::Char, 'w') if MAC && !c.shift => Some("closing the window"),
        (K::Char, 'm') if MAC && !c.shift => Some("minimizing the window"),
        (K::Char, 'c') => Some("copying"),
        (K::Char, 'v') => Some("pasting"),
        (K::Char, 'x') => Some("cutting"),
        (K::Char, 'a') => Some("selecting everything"),
        (K::Char, 'z') => Some(if c.shift { "redoing typing" } else { "undoing typing" }),
        (K::Char, 'y') if !c.shift => Some("redoing typing"),
        (K::Tab, _) => Some("moving between tabs and controls"),
        (K::Left | K::Right, _) => Some("moving by a word"),
        (K::Back | K::Del, _) => Some("deleting a word"),
        (K::Enter, _) => Some("saving"),
        _ => None,
    }
}

/// The keys for each command, or none where it has been cleared.
#[derive(Clone, PartialEq, Debug)]
pub struct Keys([Option<Combo>; N]);

fn shipped() -> [Option<Combo>; N] {
    CMDS.map(|c| Combo::parse(c.3))
}

impl Default for Keys {
    fn default() -> Keys {
        Keys(shipped())
    }
}

impl Keys {
    /// From the `[keys]` table. What it doesn't name stays as shipped.
    pub fn load(t: Option<&toml::Table>) -> Keys {
        let mut keys = Keys::default();
        let Some(t) = t else { return keys };
        for (cmd, name, ..) in CMDS {
            match t.get(name).and_then(|v| v.as_str()) {
                Some("") => keys.set(cmd, None),
                Some(s) => match Combo::parse(s).filter(|c| reserved(*c).is_none()) {
                    Some(c) => keys.set(cmd, Some(c)),
                    None => eprintln!("nyxr: can't use \"{s}\" as the key for {name}"),
                },
                None => {}
            }
        }
        keys
    }

    pub fn save(&self) -> toml::Table {
        let was = shipped();
        let changed = CMDS.iter().zip(&self.0).zip(&was).filter(|((_, now), was)| now != was);
        changed.map(|((c, now), _)| (c.1.to_string(), now.map_or(String::new(), |k| k.saved()).into())).collect()
    }

    pub fn of(&self, cmd: Cmd) -> Option<Combo> {
        self.0[cmd as usize]
    }

    /// Gives a command these keys, and takes them from any other.
    fn set(&mut self, cmd: Cmd, c: Option<Combo>) {
        if c.is_some() {
            self.0.iter_mut().filter(|k| **k == c).for_each(|k| *k = None);
        }
        self.0[cmd as usize] = c;
    }

    fn taken(&self, c: Combo) -> Option<Cmd> {
        CMDS.iter().zip(&self.0).find(|(_, k)| **k == Some(c)).map(|x| x.0 .0)
    }

    /// What these keys ask for. Shift doesn't matter where nothing wants it.
    fn cmd(&self, c: Combo) -> Option<Cmd> {
        self.taken(c).or_else(|| self.taken(Combo { shift: false, ..c }).filter(|_| c.shift))
    }
}

pub(crate) fn label(cmd: Cmd) -> &'static str {
    CMDS[cmd as usize].2
}

impl App {
    /// Does what a shortcut asks for, and says whether the key was used up.
    pub fn shortcut(&mut self, e: &KeyIn) -> bool {
        let Some(cmd) = Combo::of(e).and_then(|c| self.cfg.keys.cmd(c)) else { return false };
        self.run_command(cmd)
    }

    pub fn run_command(&mut self, cmd: Cmd) -> bool {
        match cmd {
            // Where they mean nothing, the keys are left to whatever has the focus.
            Cmd::Mute | Cmd::Deafen if self.voice.call.is_none() => return false,
            Cmd::ZoomIn | Cmd::ZoomOut | Cmd::ZoomReset if self.zooming() => return false,
            // Leaving by accident would lose the colours.
            Cmd::Find
            | Cmd::Inbox
            | Cmd::Search
            | Cmd::People
            | Cmd::Shortcuts
            | Cmd::Settings
            | Cmd::Themes
            | Cmd::Emoji
            | Cmd::Gifs
            | Cmd::Saved
            | Cmd::Back
            | Cmd::Forward
                if matches!(self.popup, Some(Popup::Maker(_))) => {}
            Cmd::PrevChannel
            | Cmd::NextChannel
            | Cmd::PrevUnread
            | Cmd::NextUnread
            | Cmd::FirstUnread
            | Cmd::MarkUnread
            | Cmd::PrevServer
            | Cmd::NextServer
                if self.popup.is_some() => {}
            Cmd::FirstUnread => self.first_unread(),
            Cmd::MarkUnread => {
                if let Some(Act::MsgMenu(id)) = self.keyboard_hit().and_then(|h| h.alt.as_ref()) {
                    self.act(Act::MarkUnread(*id));
                }
            }
            Cmd::PrevChannel | Cmd::NextChannel => self.step_channel(cmd == Cmd::PrevChannel, false),
            Cmd::PrevUnread | Cmd::NextUnread => self.step_channel(cmd == Cmd::PrevUnread, true),
            Cmd::PrevServer | Cmd::NextServer => self.step_server(cmd == Cmd::PrevServer),
            Cmd::Mute => self.act(Act::Mute),
            Cmd::Deafen => self.act(Act::Deafen),
            Cmd::Find => self.act(Act::Switcher),
            Cmd::Inbox => self.act(Act::Inbox(crate::inbox::Do::Open)),
            Cmd::Search => self.act(Act::Search),
            Cmd::People => self.act(Act::People),
            Cmd::Back => self.travel(-1),
            Cmd::Forward => self.travel(1),
            Cmd::Shortcuts if matches!(self.popup, Some(Popup::Settings { page: me::Page::Keys, .. })) => {
                self.act(Act::Close)
            }
            Cmd::Shortcuts => self.act(Act::Settings(me::Page::Keys)),
            Cmd::Settings => self.act(Act::Settings(me::Page::Profile)),
            Cmd::Themes => self.act(Act::Settings(me::Page::Look)),
            Cmd::Emoji => self.act(Act::Picker(Tab::Emoji, None)),
            Cmd::Gifs => self.act(Act::Picker(Tab::Gifs, None)),
            Cmd::Saved => self.act(Act::Picker(Tab::Favs, None)),
            Cmd::ZoomIn => self.set_size(Sz::Zoom, 1),
            Cmd::ZoomOut => self.set_size(Sz::Zoom, -1),
            Cmd::ZoomReset => self.set_size(Sz::Zoom, 0),
            Cmd::Streamer => self.flip(me::Flip::Streamer),
            Cmd::Quit => self.quit = true,
            Cmd::Bold => self.wrap_text("**"),
            Cmd::Italic => self.wrap_text("*"),
            Cmd::Underline => self.wrap_text("__"),
            Cmd::Strike => self.wrap_text("~~"),
            Cmd::Code => self.wrap_text("`"),
            Cmd::Spoiler => self.wrap_text("||"),
        }
        true
    }

    /// While new keys are asked for, takes the press.
    pub fn capture_key(&mut self, e: &KeyIn) -> bool {
        let Some(cmd) = self.binding else { return false };
        if !matches!(self.popup, Some(Popup::Settings { page: me::Page::Keys, .. })) {
            self.binding = None;
            return false;
        }
        if e.k == K::Esc && !e.ctrl && !e.alt {
            self.binding = None;
        } else if let Some(c) = Combo::of(e) {
            match (reserved(c), self.cfg.keys.taken(c).filter(|o| *o != cmd)) {
                (Some(what), _) => self.say(format!("{c} is for {what}. Press other keys.")),
                (None, Some(other)) => {
                    self.binding = None;
                    self.say(format!("{c} is already used for \"{}\".", label(other)));
                    let items =
                        vec![("Use it here instead".into(), Act::Bind(cmd, Some(c))), ("Cancel".into(), Act::Close)];
                    self.over(Popup::Menu { x: self.mouse.0, y: self.mouse.1, items });
                }
                (None, None) => self.bind(cmd, Some(c)),
            }
        } else {
            let held = if MAC { "Command" } else { "Ctrl or Alt" };
            self.say(format!("Hold {held} with the key, or press Esc."));
        }
        self.all();
        true
    }

    pub fn bind(&mut self, cmd: Cmd, c: Option<Combo>) {
        self.popup = self.under.take().map(|p| *p).or(self.popup.take());
        self.binding = None;
        self.cfg.keys.set(cmd, c);
        self.cfg.save();
        self.all();
    }

    /// Back to the keys as shipped, for one command or all.
    pub fn reset_keys(&mut self, cmd: Option<Cmd>) {
        match cmd {
            Some(cmd) => self.bind(cmd, shipped()[cmd as usize]),
            None => {
                (self.cfg.keys, self.binding) = (Keys::default(), None);
                self.cfg.save();
                self.all();
            }
        }
    }

    pub fn key_lines(&self, q: &str) -> Listing {
        let was = shipped();
        let rows = CMDS.iter().map(|&(cmd, _, text, _)| {
            let now = self.cfg.keys.of(cmd);
            let sub = now.map_or_else(|| "no key".into(), |c| c.to_string());
            let mut acts = Vec::new();
            if now != was[cmd as usize] {
                acts.push(("Reset", Act::ResetKeys(Some(cmd))));
            }
            if now.is_some() {
                acts.push(("Clear", Act::Bind(cmd, None)));
            }
            acts.push(("Change", Act::Rebind(cmd)));
            Line { text: text.into(), sub, acts, ..Default::default() }
        });
        let mut rows: Vec<_> = rows.collect();
        let mut fixed = |text: &str, sub: String| rows.push(Line { text: text.into(), sub, ..Default::default() });
        fixed("Push to talk", crate::talk::key_name(&self.cfg.talk_key));
        for (text, key) in [
            ("Move between controls", "Tab, Shift+Tab"),
            ("Focus messages from the composer", "Shift+Tab"),
            ("Move in a list", "Arrow keys"),
            ("Open the selected item", "Enter"),
            ("Open its menu", "Shift+Enter"),
            ("Scroll a page", "PageUp, PageDown"),
            ("Next channel tab", "Ctrl+Tab"),
            ("Previous channel tab", "Ctrl+Shift+Tab"),
            ("Leave form fields for buttons", "Ctrl+Tab"),
            ("Close or cancel", "Esc"),
            ("Edit your last message", "Up"),
            ("New line", "Shift+Enter"),
            ("Post a poll or forward messages", "Ctrl+Enter"),
            ("Undo typing", "Ctrl+Z"),
            ("Redo typing", "Ctrl+Shift+Z, Ctrl+Y"),
            ("Select all", "Ctrl+A"),
            ("Copy", "Ctrl+C"),
            ("Cut", "Ctrl+X"),
            ("Paste", "Ctrl+V"),
        ] {
            fixed(text, if MAC { key.replace("Ctrl+", "Cmd+") } else { key.into() });
        }
        let query = q.trim().to_lowercase();
        if !query.is_empty() {
            rows.retain(|row| {
                let both = format!("{} {}", row.text, row.sub).to_lowercase();
                query.split_whitespace().all(|word| both.contains(word))
            });
        }
        // Filter on the key before replacing it with the prompt.
        if let Some(cmd) = self.binding {
            if let Some(row) = rows.iter_mut().find(|row| row.text == label(cmd)) {
                row.sub = "Press the new keys, or Esc".into();
            }
        }
        let note = if rows.is_empty() { "No matches. Try a key or a shorter name." } else { "" };
        let changed = query.is_empty() && self.cfg.keys != Keys::default();
        let top = changed.then_some(("Reset all", Act::ResetKeys(None))).into_iter().collect();
        (note.into(), top, rows)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(k: K, text: &str, ctrl: bool, shift: bool, alt: bool) -> Option<Combo> {
        Combo::of(&KeyIn { k, text: text.into(), ctrl, shift, alt })
    }

    #[test]
    fn shipped_keys_do_what_they_did() {
        let keys = Keys::default();
        let ctrl = |t: &str, shift| keys.cmd(press(K::Char, t, true, shift, false).unwrap());
        for (i, c) in CMDS.iter().enumerate() {
            assert_eq!(c.0 as usize, i);
            assert_eq!(keys.of(c.0).map_or(String::new(), |k| k.saved()), c.3);
            if let Some(key) = keys.of(c.0) {
                assert_eq!(keys.cmd(key), Some(c.0));
                assert_eq!(reserved(key), None);
            }
        }
        assert_eq!(ctrl("/", false), Some(Cmd::Shortcuts));
        assert_eq!(ctrl("k", false), Some(Cmd::Find));
        assert_eq!(ctrl("K", true), Some(Cmd::Find));
        assert_eq!(ctrl("+", true), Some(Cmd::ZoomIn));
        assert_eq!(ctrl("_", true), Some(Cmd::ZoomOut));
        assert_eq!(ctrl("M", true), Some(Cmd::Mute));
        assert_eq!(ctrl("m", false), None);
        assert_eq!(press(K::Char, "k", false, false, false), None);
        let back = if MAC { press(K::Char, "[", true, false, false) } else { press(K::Left, "", false, false, true) };
        assert_eq!(keys.cmd(back.unwrap()), Some(Cmd::Back));
    }

    #[test]
    fn option_is_part_of_a_shortcut_but_types_letters_on_a_mac() {
        let mut keys = Keys::default();
        let both = press(K::PgUp, "", true, false, true).unwrap();
        assert_eq!(both.saved(), "ctrl+alt+pageup");
        keys.set(Cmd::Find, Some(both));
        assert_eq!(keys.cmd(both), Some(Cmd::Find));
        assert_eq!(keys.cmd(press(K::PgUp, "", true, false, false).unwrap()), None);
        assert_eq!(press(K::Char, "@", false, false, true).is_none(), MAC);
        for key in ["m", "w"] {
            assert_eq!(reserved(press(K::Char, key, true, false, false).unwrap()).is_some(), MAC);
            assert!(reserved(press(K::Char, key, true, true, false).unwrap()).is_none());
        }
        assert_eq!(reserved(press(K::Left, "", false, false, true).unwrap()).is_some(), MAC);
        assert!(reserved(press(K::Left, "", true, false, false).unwrap()).is_some());
    }

    #[test]
    fn only_changes_are_saved_and_no_key_is_used_twice() {
        let mut keys = Keys::default();
        assert!(keys.save().is_empty());
        let k = Combo::parse("ctrl+k").unwrap();
        keys.set(Cmd::Search, Some(k));
        assert_eq!((keys.of(Cmd::Find), keys.taken(k)), (None, Some(Cmd::Search)));
        keys.set(Cmd::Quit, Combo::parse("ctrl+shift+space"));
        let t = keys.save();
        assert_eq!(t.len(), 3);
        assert_eq!(t["find"].as_str(), Some(""));
        assert_eq!(Keys::load(Some(&t)), keys);
        // Keys that edit text stay what they are, and junk changes nothing.
        let mut bad = toml::Table::new();
        for key in ["ctrl+tab", "ctrl+shift+tab", "ctrl+z", "ctrl+shift+z", "ctrl+y", "ctrl+v"] {
            bad.insert("find".into(), key.into());
            assert_eq!(Keys::load(Some(&bad)), Keys::default());
        }
        bad.insert("quit".into(), "q".into());
        assert_eq!(Keys::load(Some(&bad)), Keys::default());
        let all = if MAC { "Cmd+Shift+Option+PageUp" } else { "Ctrl+Shift+Alt+PageUp" };
        assert_eq!(Combo::parse("ctrl+shift+alt+pageup").unwrap().to_string(), all);
    }
}
