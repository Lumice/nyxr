//! An instance is the origin the person chose, never a name from discovery.

use crate::accounts::{Accounts, Do, Key, Next};
use crate::app::{Act, App, Config, KeyIn, Screen, K};
use crate::net::{Http, Net, Tx};
use ring::digest::{digest, SHA256};
use std::io;
use std::net::IpAddr;
use std::path::{Path, PathBuf};

pub const HOME: &str = "https://fluxer.com";
const BAD: &str = "Enter a server name and optional port.";
const PRIVATE: &str = "Use HTTPS outside a private network.";

/// Accept only unambiguous addresses that the browser, REST and socket clients
/// will all read the same way. In particular, no userinfo or short IPv4.
pub fn origin(input: &str) -> Result<String, &'static str> {
    let input = input.trim().trim_end_matches('/').to_ascii_lowercase();
    let (scheme, addr) = input.split_once("://").unwrap_or(("https", &input));
    if !matches!(scheme, "http" | "https") || addr.is_empty() || addr.len() > 260 {
        return Err(BAD);
    }
    let (name, suffix) = if addr.starts_with('[') {
        addr.split_at(addr.find(']').ok_or(BAD)? + 1)
    } else {
        addr.split_at(addr.find(':').unwrap_or(addr.len()))
    };
    let (host, private) = match name.trim_matches(['[', ']']).parse::<IpAddr>() {
        Ok(IpAddr::V6(ip))
            if name.starts_with('[') && name.ends_with(']') && !name[1..name.len() - 1].contains(['[', ']']) =>
        {
            (format!("[{ip}]"), ip.is_loopback() || ip.is_unique_local())
        }
        Ok(IpAddr::V4(ip)) if !name.contains(['[', ']']) => (ip.to_string(), ip.is_loopback() || ip.is_private()),
        _ => {
            let last = name.rsplit('.').next().unwrap_or_default();
            if name.len() > 253
                || last.bytes().all(|b| b.is_ascii_digit())
                || last.strip_prefix("0x").is_some_and(|s| s.bytes().all(|b| b.is_ascii_hexdigit()))
                || name.split('.').any(|p| {
                    p.is_empty()
                        || p.len() > 63
                        || p.starts_with('-')
                        || p.ends_with('-')
                        || !p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err(BAD);
            }
            (name.to_owned(), name == "localhost")
        }
    };
    if scheme == "http" && !private {
        return Err(PRIVATE);
    }
    let mut url = format!("{scheme}://{host}");
    if !suffix.is_empty() {
        let port = suffix
            .strip_prefix(':')
            .filter(|p| p.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|p| p.parse::<u16>().ok())
            .filter(|p| *p != 0)
            .ok_or(BAD)?;
        if port != if scheme == "https" { 443 } else { 80 } {
            url.push_str(&format!(":{port}"));
        }
    }
    Ok(url)
}

pub fn base(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next()?;
    if host.is_empty() || host.trim() != host || !matches!(scheme, "https" | "http") || url.contains('\\') {
        return None;
    }
    origin(&format!("{scheme}://{host}")).ok()
}

/// Unsigned media and presigned uploads can live on a separate HTTPS host.
/// The warning for HTTP covers just the origin it named.
pub fn transfer(api: &str, url: &str) -> bool {
    base(url).is_some_and(|to| to.starts_with("https://") || base(api).as_ref() == Some(&to))
}

pub fn official(url: &str) -> bool {
    crate::links::host(url).is_some_and(|host| {
        ["fluxer.com", "fluxer.app", "fluxer.gg", "fluxer.gift"]
            .iter()
            .any(|&name| host == name || host.strip_suffix(name).is_some_and(|s| s.ends_with('.')))
    })
}

fn key(origin: &str) -> String {
    use std::fmt::Write;
    let mut name = String::with_capacity(64);
    for byte in digest(&SHA256, origin.as_bytes()).as_ref() {
        let _ = write!(name, "{byte:02x}");
    }
    name
}

/// Leave the original instance's drafts and pictures where they are.
pub fn dir(root: PathBuf, origin: &str) -> PathBuf {
    if origin == HOME {
        root
    } else {
        root.join("servers").join(key(origin))
    }
}

/// Tells servers apart in notifications.
pub fn mark(origin: &str) -> u128 {
    u128::from_be_bytes(digest(&SHA256, origin.as_bytes()).as_ref()[..16].try_into().unwrap())
}

pub fn pictures(origin: &str) -> PathBuf {
    dir(crate::cache_dir(), origin).join("img")
}

pub fn write(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    crate::os::own_dir(path.parent().unwrap())?;
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let mut file = crate::os::private_file(&tmp)?;
    let saved = (|| {
        file.write_all(data)?;
        if path.file_name().is_some_and(|s| s == "session" || s == "places.toml" || s == "accounts.toml") {
            file.sync_all()?;
        }
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if saved.is_err() {
        let _ = std::fs::remove_file(tmp);
    }
    saved
}

#[derive(serde::Deserialize)]
struct Session<'a> {
    origin: &'a str,
    token: &'a str,
}

/// The session that a version without accounts left for a server.
pub fn saved(path: &Path, server: &str) -> Option<String> {
    let raw = std::fs::read_to_string(path).ok()?;
    let text = raw.trim();
    if text.starts_with('{') {
        let session: Session<'_> = serde_json::from_str(text).ok()?;
        return (session.origin == server && !session.token.is_empty()).then(|| session.token.to_owned());
    }
    // The oldest file had no server field. Never infer one from config.toml.
    (server == HOME && !text.is_empty() && text.bytes().all(|b| b.is_ascii_graphic())).then(|| text.to_owned())
}

/// A hand-edited installation may once have put a different server's token
/// in the old file. Keep that file, but don't try it against either server.
fn set_aside(root: &Path) -> std::io::Result<()> {
    use std::fs;
    let path = root.join("session");
    let text = match fs::read_to_string(&path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        result => result?,
    };
    if !text.trim_start().starts_with('{') {
        // Move the marker last so an interrupted run can finish the job.
        for name in ["drafts", "searches", "session"] {
            let from = root.join(name);
            if from.try_exists()? {
                let old = from.with_extension("unbound");
                if old.try_exists()? {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                fs::rename(from, old)?;
            }
        }
    }
    Ok(())
}

/// These settings refer to IDs or moderation history on one instance.
fn take_places(t: &mut toml::Table) -> toml::Table {
    [
        "follow_zone",
        "last_channel",
        "been",
        "collapsed",
        "mod_hidden",
        "volumes",
        "local_mutes",
        "reasons",
        "reacted",
        "folders",
        "tab_account",
        "channel_tabs",
        "closed",
        "strips_closed",
        "translate_to",
        "translate_channels",
        "translate_consent",
    ]
    .into_iter()
    .filter_map(|k| Some((k.to_owned(), t.remove(k)?)))
    .collect()
}

fn settings(path: &Path) -> io::Result<Option<toml::Table>> {
    match std::fs::read_to_string(path) {
        Ok(text) => text.parse().map(Some).map_err(|_| io::ErrorKind::InvalidData.into()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn places(root: &Path, server: &str) -> PathBuf {
    dir(root.to_owned(), server).join("places.toml")
}

fn read_places(root: &Path, server: &str) -> io::Result<Option<toml::Table>> {
    let Some(mut t) = settings(&places(root, server))? else { return Ok(None) };
    if t.get("state_for").and_then(|v| v.as_str()) != Some(server) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    // A server's preferences can never change the selected instance or HTTP consent.
    Ok(Some(take_places(&mut t)))
}

fn save_places(root: &Path, server: &str, mut t: toml::Table) -> io::Result<()> {
    t.insert("state_for".into(), server.into());
    write(&places(root, server), t.to_string().as_bytes())
}

impl Accounts {
    /// The settings that belong to the account in use, or to a server without one.
    fn read_places(&self, server: &str) -> io::Result<Option<toml::Table>> {
        match &self.active {
            Some(k) => Ok(settings(&self.dir(k).join("state.toml"))?.map(|mut t| take_places(&mut t))),
            // What is there belongs to an account that is known by now.
            None if self.known(server) => Ok(Some(toml::Table::new())),
            None => read_places(self.root(), server),
        }
    }

    fn save_places(&self, server: &str, t: toml::Table) -> io::Result<()> {
        match &self.active {
            Some(k) => write(&self.dir(k).join("state.toml"), t.to_string().as_bytes()),
            None if self.known(server) => Ok(()),
            None => save_places(self.root(), server, t),
        }
    }
}

impl Config {
    pub fn load() -> Self {
        Self::load_in(&crate::config_dir())
    }

    pub(crate) fn load_in(root: &Path) -> Self {
        let file = settings(&root.join("config.toml"));
        let mut failed = file.is_err();
        let mut t = file.ok().flatten().unwrap_or_default();
        let mut legacy = take_places(&mut t);
        let accounts = Accounts::load(root.to_owned());
        if !accounts.list.is_empty() {
            // Each has its own by now, also the one that these were from.
            legacy.clear();
        }
        if let Some(k) = &accounts.active {
            t.insert("instance".into(), k.instance.clone().into());
            if k.instance.starts_with("http://") {
                // Agreed to before signing in there.
                t.insert("allow_http".into(), k.instance.clone().into());
            }
        }
        let owner = t.get("state_for").and_then(|v| v.as_str()).unwrap_or(HOME);
        let raw = t.get("instance").and_then(|v| v.as_str()).unwrap_or(HOME);
        let server = origin(raw).unwrap_or_else(|_| raw.into());
        // A hand-edited instance may differ from the owner of the old settings.
        // Preserve those before any future save replaces the shared file.
        if owner != server && !legacy.is_empty() {
            failed |= match read_places(root, owner) {
                Ok(None) => save_places(root, owner, legacy.clone()).is_err(),
                Ok(Some(_)) => false,
                Err(_) => true,
            };
        }
        let local = match accounts.read_places(&server) {
            Ok(Some(saved)) => saved,
            Ok(None) if owner == server => legacy,
            Ok(None) => toml::Table::new(),
            Err(_) => {
                failed = true;
                toml::Table::new()
            }
        };
        t.extend(local);
        let mut cfg = Self::from_table(t);
        if failed {
            cfg.translate_channels.clear();
        }
        cfg.settings_unreadable = failed;
        cfg.accounts = accounts;
        cfg
    }

    /// Keep the previous config intact until its local settings are safe.
    fn split_settings(&self) -> io::Result<toml::Table> {
        if self.settings_unreadable {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut t = self.table();
        self.accounts.save_places(&self.instance, take_places(&mut t))?;
        Ok(t)
    }

    /// Writes what is the same for every account.
    fn write_shared(&self, root: &Path, mut t: toml::Table) -> io::Result<()> {
        let path = root.join("config.toml");
        if self.accounts.unbound() {
            // The oldest versions send their session to whichever server this names.
            let was = settings(&path).ok().flatten().and_then(|t| t.get("instance").cloned());
            t.insert("instance".into(), was.unwrap_or_else(|| HOME.into()));
        }
        write(&path, t.to_string().as_bytes())
    }

    fn save_in(&self, root: &Path) -> io::Result<()> {
        self.write_shared(root, self.split_settings()?)
    }

    pub fn save(&self) {
        let _ = self.save_in(self.accounts.root());
    }

    /// Revoke every older consent with one shared write.
    pub(crate) fn save_translation_switch(&self) -> io::Result<()> {
        let path = self.accounts.root().join("config.toml");
        let mut t = settings(&path)?.unwrap_or_default();
        t.insert("hide_translate".into(), (!self.display.translate).into());
        t.insert("translate_revision".into(), self.translate_revision.into());
        write(&path, t.to_string().as_bytes())
    }

    /// Everything but the accounts comes from here.
    fn renew(&mut self, t: toml::Table) {
        let (accounts, failed) = (std::mem::take(&mut self.accounts), self.settings_unreadable);
        *self = Self::from_table(t);
        if failed {
            self.translate_channels.clear();
        }
        (self.accounts, self.settings_unreadable) = (accounts, failed);
    }

    /// Takes over what belongs to an account.
    pub fn settle(&mut self, places: toml::Table) {
        let mut t = self.table();
        take_places(&mut t);
        t.extend(places);
        self.renew(t);
    }

    /// An account has signed in and is in use now. The `first` one at a server goes on
    /// with what was there.
    pub fn arrive(&mut self, first: bool) {
        match self.accounts.read_places(&self.instance) {
            Ok(Some(t)) => self.settle(t),
            Ok(None) if first => {
                // A channel choice needs a known owner, even on a first sign-in.
                self.translate_channels.clear();
                self.translate_to = "en".into();
            }
            Ok(None) => self.settle(Default::default()),
            Err(_) => {
                self.settings_unreadable = true;
                self.translate_channels.clear();
                self.translate_to = "en".into();
            }
        }
    }

    /// Goes on with an account, or with a sign-in at a server. If anything can't be
    /// saved or read, all stays as it was.
    pub fn enter(&mut self, server: &str, key: Option<Key>) -> io::Result<()> {
        let root = self.accounts.root().to_owned();
        let mut t = self.split_settings()?;
        t.insert("instance".into(), server.into());
        if server.starts_with("http://") {
            t.insert("allow_http".into(), server.into());
        } else {
            t.remove("allow_http");
        }
        let was = std::mem::replace(&mut self.accounts.active, key);
        let read = self.accounts.read_places(server);
        match read.and_then(|local| self.write_shared(&root, t.clone()).map(|()| local)) {
            Ok(local) => {
                t.extend(local.unwrap_or_default());
                self.renew(t);
                Ok(())
            }
            Err(e) => {
                self.accounts.active = was;
                Err(e)
            }
        }
    }

    fn select(&mut self, server: &str) -> io::Result<()> {
        if self.instance == server && self.allow_http == server.starts_with("http://") {
            return Ok(());
        }
        let key = self.accounts.active.clone().filter(|k| k.instance == server);
        self.enter(server, key)
    }
}

fn first_install(root: &Path) -> bool {
    let saved =
        ["config.toml", "session", "session.unbound", "servers", "themes", "places.toml", "accounts.toml", "accounts"];
    if !saved.iter().all(|p| matches!(root.join(p).try_exists(), Ok(false))) {
        return false;
    }
    // A session can be saved before the gateway says whose it is.
    match std::fs::read_dir(root) {
        Ok(mut files) => files.all(|p| p.is_ok_and(|p| !p.file_name().to_string_lossy().starts_with("session-"))),
        Err(e) => e.kind() == io::ErrorKind::NotFound,
    }
}

impl App {
    pub fn startup(cfg: Config, tx: Tx) -> App {
        let fresh = first_install(cfg.accounts.root());
        let mut a = App::new(Net::opening(tx), cfg, 1.0);
        if fresh {
            a.first_look = Some(Box::default());
        }
        a.try_server(a.cfg.instance.clone(), a.cfg.allow_http);
        a
    }

    /// Asks for another server. Where an account is signed in, it goes on with that.
    pub fn change_server(&mut self) {
        if !matches!(self.screen, Screen::Server { .. }) {
            return self.accounts_act(Do::Add(false));
        }
        // Cancels a lookup.
        self.net = Net::opening(self.net.desktop.clone());
        self.ask_server();
    }

    pub fn ask_server(&mut self) {
        self.line = Default::default();
        self.screen = Screen::Server { address: String::new(), error: None, warn: false, busy: false };
        self.all();
    }

    /// Goes back from choosing a server to where that began.
    pub fn leave_server(&mut self) {
        let list = &self.cfg.accounts.list;
        match self.back.as_ref().and_then(|k| list.iter().position(|a| a.key == *k)) {
            Some(i) => self.next = Some(Next::Known(i)),
            None => self.try_server(self.cfg.instance.clone(), self.cfg.allow_http),
        }
    }

    pub fn server_key(&mut self, e: KeyIn) {
        match e.k {
            K::Esc => self.act(Act::BackServer),
            K::Enter => self.check_server(false),
            K::Char if e.ctrl && e.text.eq_ignore_ascii_case("v") => self.paste(),
            _ => {
                if let Screen::Server { address, error, warn, busy: false } = &mut self.screen {
                    if self.line.edit(address, &e) {
                        *error = None;
                        *warn = false;
                        self.all();
                    }
                }
            }
        }
    }

    pub fn check_server(&mut self, allow: bool) {
        if let Screen::Server { address, busy: false, warn, .. } = &self.screen {
            if !*warn || allow {
                self.try_server(address.clone(), *warn);
            }
        }
    }

    pub fn try_server(&mut self, address: String, confirmed: bool) {
        self.keyboard_end();
        self.line = Default::default();
        self.hits.clear();
        // Cancel a previous lookup, including its answer already in the queue.
        if !matches!(self.screen, Screen::Connecting) || !self.net.http.api.is_empty() {
            self.net = Net::opening(self.net.desktop.clone());
        }
        self.screen = match origin(&address) {
            Err(e) => Screen::Server { address, error: Some(e.into()), warn: false, busy: false },
            Ok(address) if address.starts_with("http://") && !confirmed => {
                Screen::Server { address, error: None, warn: true, busy: false }
            }
            Ok(server) => {
                self.net.probe(server.clone(), matches!(self.screen, Screen::Connecting));
                if matches!(self.screen, Screen::Server { .. }) {
                    Screen::Server { address: server, error: None, warn: false, busy: true }
                } else {
                    Screen::Connecting
                }
            }
        };
        self.all();
    }

    pub fn discovered(&mut self, address: String, result: Result<Box<Http>, String>) {
        match result {
            Err(e) => self.screen = Screen::Server { address, error: Some(e), warn: false, busy: false },
            Ok(http) => {
                let a = &self.cfg.accounts;
                if a.active.is_none() && !self.adding {
                    let there = |k: &Key| k.instance == address;
                    let known = |k: &Key| a.list.iter().position(|a| a.key == *k && !a.ended);
                    let back = self.back.as_ref().filter(|k| there(k)).and_then(known);
                    if let Some(i) = back.or_else(|| a.list.iter().position(|a| there(&a.key) && !a.ended)) {
                        self.next = Some(Next::Known(i));
                        return;
                    }
                }
                // With accounts, it is known whose the old session is.
                let unsure = address == HOME && self.cfg.instance != HOME && a.list.is_empty();
                if unsure && set_aside(a.root()).is_err() {
                    let error = Some("Couldn't keep the old session safe.".into());
                    self.screen = Screen::Server { address, error, warn: false, busy: false };
                    return self.all();
                }
                if self.cfg.select(&address).is_err() {
                    let error = Some("Couldn't save or load server settings.".into());
                    self.screen = Screen::Server { address, error, warn: false, busy: false };
                    return self.all();
                }
                self.net.discovered(*http);
                self.net.want_live(self.cfg.mod_view);
                self.sign_in();
            }
        }
        self.all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_config_session_or_theme_skips_the_first_choice() {
        let root = std::env::temp_dir().join(format!("nyxr-first-look-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        assert!(first_install(&root));
        for file in [
            "config.toml",
            "session",
            "session.unbound",
            "session-chat.example.org",
            "servers",
            "themes",
            "places.toml",
            "accounts.toml",
            "accounts",
        ] {
            let path = root.join(file);
            std::fs::write(&path, "").unwrap();
            assert!(!first_install(&root));
            std::fs::remove_file(path).unwrap();
        }
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn addresses_have_one_spelling_per_origin() {
        for (input, expected) in [
            (" Chat.EXAMPLE.org/ ", "https://chat.example.org"),
            ("HTTPS://CHAT.example.org:443/", "https://chat.example.org"),
            ("chat.example.org:8080", "https://chat.example.org:8080"),
            ("http://127.0.0.1:80/", "http://127.0.0.1"),
            ("http://localhost:3000", "http://localhost:3000"),
            ("http://[0:0:0:0:0:0:0:1]:80", "http://[::1]"),
            ("http://[fd00::1]", "http://[fd00::1]"),
            ("http://172.31.0.5", "http://172.31.0.5"),
        ] {
            assert_eq!(origin(input).as_deref(), Ok(expected));
        }
        for bad in [
            "",
            "http://fluxer.com",
            "http://172.32.0.1",
            "http://10.example.com",
            "http://127.1",
            "http://2130706433",
            "http://127.0.0.1.evil",
            "https://127.0.0.01",
            "https://0x7f000001",
            "ftp://example.org",
            "user@example.org",
            "https://example.org/path",
            "example.org?x",
            "example.org#x",
            "https://a\\@b",
            "example.org:",
            "example.org:0",
            "example.org:65536",
            "https://[::1]x",
            ".example",
            "a..b",
            "a%2fb",
            "https://a\nb",
            "wss://chat.example.org",
        ] {
            assert!(origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn matching_ids_have_separate_storage() {
        let root = PathBuf::from("nyxr");
        let a = "https://chat.example.org";
        let b = "https://chat.example.org:8443";
        assert_eq!(dir(root.clone(), HOME), root);
        for name in ["drafts", "searches", "session", "img/42"] {
            let at = |s| dir(root.clone(), s).join(name);
            assert_ne!(at(a), at(b));
            assert_ne!(at(a), at(HOME));
            assert_eq!(at(a), at(&origin("Chat.example.org:443/").unwrap()));
        }
        assert_ne!(pictures(a), pictures(b));
    }

    #[test]
    fn places_survive_an_upgrade_a_restart_elsewhere_and_failed_writes() {
        use std::fs;
        let root = std::env::temp_dir().join(format!("nyxr-places-{}", std::process::id()));
        crate::os::own_dir(&root).unwrap();
        let global = root.join("config.toml");
        let other = "https://other.example";
        let legacy = br#"
            instance = "https://fluxer.com"
            last_channel = "20"
            been = {"1" = "20"}
            collapsed = ["3"]
            volumes = {"5" = 85}
            local_mutes = ["6"]
            mod_hidden = {"1" = ["7"]}
            folders = [-1]
            reasons = ["my reason"]
            tab_account = "8"
            channel_tabs = ["20", "21"]
            follow_zone = "home zone"
            strips_closed = ["invites:20"]
        "#;
        write(&global, legacy).unwrap();
        let mut cfg = Config::load_in(&root);
        let expected = take_places(&mut cfg.table());
        assert_eq!(cfg.last, 20);
        assert_eq!(cfg.volumes.get(&5), Some(&85));
        assert_eq!(expected.len(), 17);
        // Block the temporary file first for the private copy and then for
        // the shared settings. Neither failure should commit the switch.
        for path in [places(&root, HOME), global.clone()] {
            let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
            fs::create_dir(&tmp).unwrap();
            assert!(cfg.select(other).is_err());
            assert_eq!(cfg.instance, HOME);
            assert_eq!(fs::read(&global).unwrap(), legacy);
            assert_eq!(take_places(&mut Config::load_in(&root).table()), expected);
            fs::remove_dir(tmp).unwrap();
        }
        cfg.select(other).unwrap();
        assert_eq!(cfg.last, 0);
        assert!(cfg.volumes.is_empty() && cfg.tabs.is_none() && cfg.reasons.is_empty());
        cfg.last = 42;
        cfg.volumes.insert(5, 120);
        cfg.save_in(&root).unwrap();
        assert!(take_places(&mut settings(&global).unwrap().unwrap()).is_empty());
        let mut restored = Config::load_in(&root);
        assert_eq!(restored.instance, other);
        assert_eq!(restored.last, 42);
        restored.select(HOME).unwrap();
        assert_eq!(take_places(&mut restored.table()), expected);
        assert_eq!(take_places(&mut Config::load_in(&root).table()), expected);
        restored.select(other).unwrap();
        assert_eq!(restored.volumes.get(&5), Some(&120));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_saved_session_only_goes_to_its_own_server() {
        let root = std::env::temp_dir().join(format!("nyxr-saved-{}", std::process::id()));
        crate::os::own_dir(&root).unwrap();
        let path = root.join("session");
        let other = "https://chat.example.org";
        assert_eq!(saved(&path, HOME), None);
        write(&path, b"legacy\n").unwrap();
        assert_eq!((saved(&path, HOME).as_deref(), saved(&path, other)), (Some("legacy"), None));
        // Files written during development also contained the endpoints.
        let made = serde_json::json!({"origin": other, "token": "custom", "api": "https://chat.example.org/api"});
        write(&path, &serde_json::to_vec_pretty(&made).unwrap()).unwrap();
        assert_eq!((saved(&path, HOME), saved(&path, other).as_deref()), (None, Some("custom")));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unbound_files_are_preserved_on_a_custom_installation() {
        let root = std::env::temp_dir().join(format!("nyxr-unbound-{}", std::process::id()));
        crate::os::own_dir(&root).unwrap();
        let path = root.join("session");
        write(&path, b"old").unwrap();
        write(&root.join("drafts"), b"private").unwrap();
        set_aside(&root).unwrap();
        assert!(!path.exists());
        assert_eq!(std::fs::read(root.join("drafts.unbound")).unwrap(), b"private");
        write(&path, b"another").unwrap();
        assert!(set_aside(&root).is_err());
        assert_eq!(std::fs::read(root.join("session.unbound")).unwrap(), b"old");
        assert_eq!(std::fs::read(path).unwrap(), b"another");
        std::fs::remove_dir_all(root).unwrap();
    }
}
