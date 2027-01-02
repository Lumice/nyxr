//! Linux: small programs that every desktop has.

use super::flatpak;
use super::unix::{detach, dlopen, mpv_from, xdg};
use crate::calls::Device;
use crate::net::{Clip, Ev, Tx};
use crate::notify::Notice;
use crate::text::EMOJI_FONT;
use std::ffi::c_void;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;

pub const NAME: &str = "Linux";

/// The distribution and desktop, such as `Fedora Linux 43, KDE on wayland`.
pub fn system() -> String {
    let release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let field = |k| release.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim_matches(['"', '\'']));
    let mut name = field("PRETTY_NAME=").unwrap_or(NAME).to_string();
    // Some leave the version out of it.
    if let Some(v) = field("VERSION_ID=").filter(|_| !name.contains(|c: char| c.is_ascii_digit())) {
        name = format!("{name} {v}");
    }
    let var = |k| std::env::var(k).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "unknown".into());
    format!("{name}, {} on {}", var("XDG_CURRENT_DESKTOP"), var("XDG_SESSION_TYPE"))
}

// ---- the program ----

/// Called first, before any other thread exists.
pub fn start() {
    // Few arenas and a fixed mmap threshold keep freed memory from lingering.
    // SAFETY: called before any other thread exists.
    unsafe {
        libc::mallopt(libc::M_ARENA_MAX, 2);
        libc::mallopt(libc::M_MMAP_THRESHOLD, 128 << 10);
        libc::mallopt(libc::M_TRIM_THRESHOLD, 256 << 10);
    }
}

/// Hands freed heap pages back to the system.
pub fn give_back_memory() {
    // SAFETY: malloc_trim has no preconditions.
    unsafe { libc::malloc_trim(0) };
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config")
}
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache")
}

// ---- the desktop ----

pub fn open_url(u: &str) {
    let mut c = Command::new("xdg-open");
    c.arg(u);
    detach(c);
}

/// Starts a program in a scope of its own where systemd runs the session. A browser that a
/// link opened would otherwise belong to nyxr, and system monitors would add up both.
pub(super) fn apart(c: Command) -> Command {
    scope(c, flatpak(), || {
        let running =
            std::env::var_os("XDG_RUNTIME_DIR").is_some_and(|d| Path::new(&d).join("systemd/private").exists());
        let path = std::env::var_os("PATH").unwrap_or_default();
        running && std::env::split_paths(&path).any(|d| d.join("systemd-run").is_file())
    })
}

fn scope(c: Command, sandboxed: bool, systemd: impl FnOnce() -> bool) -> Command {
    if sandboxed || !systemd() {
        return c;
    }
    let mut own = Command::new("systemd-run");
    // The description goes to the system's log, which otherwise gets the whole link.
    own.args(["--user", "--scope", "--quiet", "--collect", "--description=Opened by nyxr", "--"]);
    own.arg(c.get_program()).args(c.get_args());
    own
}

/// Plays a video in mpv. False when there is no mpv.
pub fn mpv(u: &str) -> bool {
    mpv_from(&[], u)
}

#[derive(Clone)]
pub enum Selection {
    Text(Arc<str>),
    Png(Arc<Vec<u8>>),
}

impl Selection {
    pub fn bytes(&self) -> &[u8] {
        match self {
            Self::Text(s) => s.as_bytes(),
            Self::Png(b) => b,
        }
    }

    fn mime(&self) -> &'static str {
        match self {
            Self::Text(_) => "text/plain;charset=utf-8",
            Self::Png(_) => "image/png",
        }
    }
}

pub fn copy(s: &str) {
    let _ = share(Selection::Text(s.into()));
}

pub fn copy_picture(png: Vec<u8>) -> Result<(), &'static str> {
    share(Selection::Png(Arc::new(png)))
}

fn share(data: Selection) -> Result<(), &'static str> {
    #[cfg(target_os = "linux")]
    if crate::dnd::copy(&data) {
        return Ok(());
    }
    let (child, why) = if std::env::var_os("DISPLAY").is_some() {
        let mut cmd = Command::new("xclip");
        let target = match data {
            Selection::Text(_) => "UTF8_STRING",
            _ => data.mime(),
        };
        cmd.args(["-selection", "clipboard", "-in", "-target", target]);
        (supply(cmd, &data), "Install xclip to copy on X11.")
    } else {
        (hand_over(&data), "Install wl-clipboard to copy here.")
    };
    let mut child = child.ok_or(why)?;
    if child.wait().is_ok_and(|s| s.success()) {
        Ok(())
    } else {
        Err("Couldn't copy. Try again.")
    }
}

fn supply(mut cmd: Command, data: &Selection) -> Option<std::process::Child> {
    let c = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok()?;
    feed(c, data)
}

fn feed(mut child: std::process::Child, data: &Selection) -> Option<std::process::Child> {
    if child.stdin.take().is_some_and(|mut pipe| pipe.write_all(data.bytes()).is_ok()) {
        return Some(child);
    }
    // A clipboard helper can exit before it has read an entire picture.
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Leaves the selection with wl-copy when the Wayland window closes.
pub fn hand_over(data: &Selection) -> Option<std::process::Child> {
    let mut cmd = Command::new("wl-copy");
    cmd.args(["--type", data.mime()]);
    supply(cmd, data)
}

pub fn private_text() -> Option<zeroize::Zeroizing<String>> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use zeroize::Zeroizing;

    // Read straight into a bounded buffer that is wiped even on error.
    fn read(mut pipe: impl Read + AsRawFd) -> Option<Zeroizing<String>> {
        let mut bytes = Zeroizing::new([0u8; 1025]);
        let mut len = 0;
        while len < bytes.len() {
            let mut p = libc::pollfd { fd: pipe.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            // SAFETY: one valid pollfd.
            if unsafe { libc::poll(&mut p, 1, 5000) } <= 0 {
                return None;
            }
            let n = pipe.read(&mut bytes[len..]).ok()?;
            if n == 0 {
                return Some(Zeroizing::new(std::str::from_utf8(&bytes[..len]).ok()?.to_owned()));
            }
            len += n;
        }
        None
    }

    #[cfg(target_os = "linux")]
    match crate::dnd::held() {
        Some(crate::dnd::Held::Ours(Selection::Text(t))) => return Some(Zeroizing::new(t.to_string())),
        Some(crate::dnd::Held::Ours(_)) => return None,
        Some(crate::dnd::Held::Theirs(types)) => return read(crate::dnd::text_pipe(&types)?),
        None => {}
    }
    let mut cmd = if std::env::var_os("DISPLAY").is_some() {
        let mut c = Command::new("xclip");
        c.args(["-selection", "clipboard", "-out", "-target", "UTF8_STRING"]);
        c
    } else {
        let mut c = Command::new("wl-paste");
        c.args(["-n", "-t", "text"]);
        c
    };
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let text = read(child.stdout.take()?);
    if text.is_none() {
        let _ = child.kill();
    }
    child.wait().ok()?.success().then_some(text)?
}

pub fn paste(tx: &Tx) {
    #[cfg(target_os = "linux")]
    match crate::dnd::held() {
        Some(crate::dnd::Held::Ours(Selection::Text(t))) => return tx(Ev::Clipboard(Clip::Text(t.to_string()))),
        Some(crate::dnd::Held::Ours(Selection::Png(b))) => {
            return tx(Ev::Clipboard(Clip::File { name: "image.png".into(), data: (*b).clone() }))
        }
        Some(crate::dnd::Held::Theirs(types)) => return paste_from(tx, &types, crate::dnd::read),
        None => {}
    }
    let x = std::env::var_os("DISPLAY").is_some();
    let run = |mime: Option<&str>| {
        let mut cmd = if x {
            let mut c = Command::new("xclip");
            c.args(["-selection", "clipboard", "-out", "-target", mime.unwrap_or("TARGETS")]);
            c
        } else {
            let mut c = Command::new("wl-paste");
            if let Some(t) = mime {
                c.args(["-n", "-t", t]);
            } else {
                c.arg("-l");
            }
            c
        };
        cmd.stderr(Stdio::null()).output().map(|o| o.stdout)
    };
    let Ok(types) = run(None) else {
        let name = if x { "xclip" } else { "wl-clipboard" };
        return tx(Ev::Failed(format!("Pasting needs {name} installed.")));
    };
    let types: Vec<String> = String::from_utf8_lossy(&types).lines().map(String::from).collect();
    paste_from(tx, &types, |t| run(Some(t)).ok());
}

/// Takes the best of the kinds that the clipboard comes in.
fn paste_from(tx: &Tx, types: &[String], read: impl Fn(&str) -> Option<Vec<u8>>) {
    let has = |t: &&str| types.iter().any(|l| l == t);
    // Files copied in a file manager come before their names as text.
    if has(&"text/uri-list") {
        let list = read("text/uri-list").unwrap_or_default();
        let paths = crate::attach::uri_paths(&String::from_utf8_lossy(&list));
        if !paths.is_empty() {
            return crate::attach::read_files(&paths, tx, crate::attach::attached);
        }
    }
    let text = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"].into_iter().find(has);
    let picture = [
        ("image/png", "image.png"),
        ("image/jpeg", "image.jpg"),
        ("image/gif", "image.gif"),
        ("image/webp", "image.webp"),
    ];
    let picture = picture.into_iter().find(|p| has(&p.0));
    let Some(mime) = text.or(picture.map(|p| p.0)) else { return };
    tx(match (read(mime), picture) {
        (None, _) => Ev::Failed("What was copied could not be read.".into()),
        (Some(data), Some((_, name))) if text.is_none() => Ev::Clipboard(Clip::File { name: name.into(), data }),
        (Some(data), _) => Ev::Clipboard(Clip::Text(String::from_utf8_lossy(&data).into_owned())),
    });
}

/// Uses whichever desktop file dialog is installed.
pub fn pick(many: bool) -> Result<Vec<PathBuf>, String> {
    let tries: [(&str, &[&str]); 2] = [
        ("kdialog", &["--getopenfilename", ".", "--multiple", "--separate-output"]),
        ("zenity", &["--file-selection", "--multiple", "--separator=\n"]),
    ];
    for (prog, args) in tries {
        let args = args.iter().filter(|a| many || **a != "--multiple");
        let Ok(o) = Command::new(prog).args(args).stderr(Stdio::null()).output() else { continue };
        let found = String::from_utf8_lossy(&o.stdout).into_owned();
        return Ok(found.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect());
    }
    Err("Attaching files needs kdialog or zenity installed.".into())
}

/// Let desktops that support stacking replace messages from the same chat.
fn banner(title: &str, body: &str, n: Notice, click: bool, modern: bool) -> Command {
    let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut cmd = Command::new("notify-send");
    cmd.args(["-a", "nyxr", "-t", "8000", "-h", "string:desktop-entry:nyxr"]);
    if modern {
        cmd.args(["-h", "boolean:suppress-sound:true"]);
    }
    if n.message != 0 {
        let group = format!("nyxr-{}-{}-{}", n.server, n.account, n.chan);
        for hint in ["x-dunst-stack-tag", "x-canonical-private-synchronous"] {
            cmd.args(["-h", &format!("string:{hint}:{group}")]);
        }
    }
    if modern && click && n.chan != 0 {
        cmd.args(["-A", "default=Open"]);
        if n.message != 0 {
            cmd.args(["-A", "read=Mark as read"]);
        }
    }
    cmd.args(["--", title, &body]);
    cmd
}

/// Run only on a notification worker. Plasma and some other servers
/// expose Inhibited. GNOME instead stores the banner preference in GSettings.
pub fn quiet() -> bool {
    if std::env::var("XDG_CURRENT_DESKTOP").is_ok_and(|s| s.split(':').any(|v| v.eq_ignore_ascii_case("gnome"))) {
        if let Ok(out) =
            Command::new("gsettings").args(["get", "org.gnome.desktop.notifications", "show-banners"]).output()
        {
            if out.status.success() && out.stdout.starts_with(b"false") {
                return true;
            }
        }
    }
    super::bus::Bus::open()
        .and_then(|b| b.boolean(c"org.freedesktop.Notifications", c"/org/freedesktop/Notifications", c"Inhibited"))
        .unwrap_or(false)
}

pub fn notify(title: &str, body: &str, n: Notice, click: bool, _: bool) -> Option<Ev> {
    if n.can_reply && click && !flatpak() {
        if let Ok(action) = super::inline::show(title, body, n) {
            return action;
        }
    }
    // libnotify 0.7 (Ubuntu 22.04) rejects both actions and boolean hints
    // before showing anything. Probe once, without sending a second banner.
    static MODERN: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let modern = MODERN.get_or_init(|| {
        Command::new("notify-send")
            .arg("--help")
            .output()
            .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).contains("--action"))
    });
    let out = banner(title, body, n, click, *modern).output().ok()?;
    match std::str::from_utf8(&out.stdout).ok()?.trim() {
        "default" => Some(Ev::Notice(n)),
        "read" => Some(Ev::Notice(Notice { read: true, ..n })),
        _ => None,
    }
}

/// Where late clicks go. Here `notify` waits for them.
pub fn hear_clicks(_: Tx) {}

pub fn clear_notifications() {
    super::inline::clear();
}

/// For what goes wrong before there is a window. Opened from a menu there is no
/// terminal to read this in.
pub fn complain(msg: &str) {
    eprintln!("nyxr: {msg}");
    let _ = Command::new("notify-send").args(["-a", "nyxr", "nyxr", msg]).status();
}

/// What only this system knows about a window.
pub fn dress(a: winit::window::WindowAttributes) -> winit::window::WindowAttributes {
    let id = if flatpak() { "io.github.lumice.nyxr" } else { "nyxr" };
    winit::platform::wayland::WindowAttributesExtWayland::with_name(a, id, "nyxr")
}
/// Brings the window to the front.
pub fn raise(w: &winit::window::Window) {
    if w.is_minimized().is_none() {
        // Wayland lets the compositor decide whether to switch focus.
        w.request_user_attention(Some(winit::window::UserAttentionType::Informational));
    } else {
        w.set_minimized(false);
        w.focus_window();
    }
}

// ---- fonts ----

/// Fonts to use in place of those the themes name. Linux has or can get all of them. But
/// some systems only have the emoji as shapes with gradients, which would stay blank.
pub fn stand_ins(db: &mut cosmic_text::fontdb::Database) {
    const OTHERS: [&str; 6] =
        ["Twemoji", "Twitter Color Emoji", "Blobmoji", "JoyPixels", "OpenMoji Color", "Apple Color Emoji"];
    let blanks = |db: &cosmic_text::fontdb::Database, names: &[&str]| -> Vec<_> {
        let named = db.faces().filter(|f| f.families.iter().any(|x| names.contains(&x.0.as_str())));
        named.filter(|f| db.with_face_data(f.id, blank) == Some(true)).map(|f| f.id).collect()
    };
    let bad = blanks(db, &[EMOJI_FONT]);
    // Without any other they are drawn by `colr`, which is slower.
    let others = db.faces().any(|f| f.families.iter().any(|x| OTHERS.contains(&x.0.as_str())));
    if bad.is_empty() || !others {
        return;
    }
    for id in bad.into_iter().chain(blanks(db, &OTHERS)) {
        db.remove_face(id);
    }
    super::replace(db, &[(EMOJI_FONT, &OTHERS)]);
}

/// Whether a font has its colours only in a form that can't be drawn: version 1 of COLR.
fn blank(data: &[u8], index: u32) -> bool {
    use cosmic_text::skrifa::{raw::TableProvider, FontRef};
    let Ok(font) = FontRef::from_index(data, index) else { return false };
    let layers = font.colr().map(|c| c.num_base_glyph_records());
    layers == Ok(0) && font.cbdt().is_err() && font.sbix().is_err()
}

/// What fonts for a region of Chinese, Japanese or Korean are called.
pub fn cjk(region: &str) -> Vec<String> {
    ["Noto Sans CJK", "Noto Sans", "Source Han Sans", "Noto Serif CJK"].map(|f| format!("{f} {region}")).into()
}

// ---- calls ----

/// Looks a library up. It is never closed again.
pub fn library(names: &[&str], what: &str) -> Result<*mut c_void, String> {
    dlopen(names, what)
}

/// The sound devices there are, as PulseAudio and PipeWire tell it.
pub fn devices() -> Vec<Device> {
    #[derive(serde::Deserialize)]
    struct Found {
        name: String,
        #[serde(default)]
        description: String,
    }
    let ask = |mic: bool| {
        let what = if mic { "sources" } else { "sinks" };
        let out = Command::new("pactl").args(["-f", "json", "list", what]).output();
        let found: Vec<Found> = out.ok().and_then(|o| serde_json::from_slice(&o.stdout).ok()).unwrap_or_default();
        // What the speakers play can be recorded too, but nobody means that.
        let real = found.into_iter().filter(|f| !f.name.ends_with(".monitor"));
        real.map(|f| Device {
            mic,
            name: if f.description.is_empty() { f.name.clone() } else { f.description },
            id: f.name,
        })
        .collect::<Vec<_>>()
    };
    let mut v = ask(true);
    v.extend(ask(false));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flatpak_opens_links_without_a_systemd_scope() {
        let link = "https://example.org";
        let opener = || {
            let mut c = Command::new("xdg-open");
            c.arg(link);
            c
        };
        let sandboxed = scope(opener(), true, || panic!("Flatpak must skip the systemd probe"));
        assert_eq!(sandboxed.get_program(), "xdg-open");
        assert!(sandboxed.get_args().eq([link]));
        assert_eq!(scope(opener(), false, || false).get_program(), "xdg-open");

        let native = scope(opener(), false, || true);
        assert_eq!(native.get_program(), "systemd-run");
        assert!(native.get_args().eq([
            "--user",
            "--scope",
            "--quiet",
            "--collect",
            "--description=Opened by nyxr",
            "--",
            "xdg-open",
            link
        ]));
    }

    /// A font file with nothing but these tables.
    fn font(tables: &[(&[u8; 4], Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
        let mut at = out.len() + 16 * tables.len();
        for (tag, data) in tables {
            out.extend(*tag);
            out.extend([0; 4]);
            out.extend((at as u32).to_be_bytes());
            out.extend((data.len() as u32).to_be_bytes());
            at += data.len();
        }
        out.extend(tables.iter().flat_map(|t| t.1.clone()));
        out
    }

    #[test]
    fn emoji_that_would_stay_blank_are_noticed() {
        let colr = |version: u8, layers: u8| {
            let mut v = vec![0; 34];
            (v[1], v[3]) = (version, layers);
            (b"COLR", v)
        };
        let bitmaps = || (b"CBDT", vec![0, 3, 0, 0]);
        assert!(blank(&font(&[colr(1, 0)]), 0));
        // Plain layers and pictures can be drawn, and so can letters.
        assert!(!blank(&font(&[colr(0, 1)]), 0));
        assert!(!blank(&font(&[colr(1, 1)]), 0));
        assert!(!blank(&font(&[bitmaps(), colr(1, 0)]), 0));
        assert!(!blank(&font(&[bitmaps()]), 0));
        assert!(!blank(b"no font", 0));
    }

    #[test]
    fn what_opens_a_link_gets_it_unchanged() {
        let mut c = Command::new("xdg-open");
        c.arg("https://example.org/?a=$HOME&b=%20x");
        let own = apart(c);
        let args: Vec<_> = own.get_args().map(|a| a.to_str().unwrap()).collect();
        assert_eq!(args.last(), Some(&"https://example.org/?a=$HOME&b=%20x"));
        if own.get_program() == "systemd-run" {
            assert_eq!(args[args.len() - 3..args.len() - 1], ["--", "xdg-open"]);
            assert!(args[..args.len() - 3].iter().all(|a| a.starts_with("--") && !a.contains("example")));
        }
    }

    #[test]
    fn a_failed_clipboard_transfer_reaps_the_helper() {
        let child = Command::new("false").stdin(Stdio::piped()).spawn().unwrap();
        let pid = child.id() as i32;
        assert!(feed(child, &Selection::Png(Arc::new(vec![0; 2 << 20]))).is_none());
        // SAFETY: check only this child's pid, without blocking.
        assert_eq!(unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) }, -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::ECHILD));
    }

    #[test]
    fn notice_actions_and_groups_are_for_messages_only() {
        let n = Notice { server: 7, account: 1, chan: 2, message: 3, read: false, can_reply: true };
        let args = |n, click| {
            banner("-title", "<text>", n, click, true)
                .get_args()
                .map(|s| s.to_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        let legacy = banner("title", "body", n, true, false);
        assert!(legacy.get_args().all(|arg| arg != "-A" && !arg.to_string_lossy().starts_with("boolean:")));
        let shown = args(n, true);
        assert!(shown.iter().any(|a| a == "boolean:suppress-sound:true"));
        assert!(shown.iter().any(|a| a == "read=Mark as read"));
        assert!(shown.iter().any(|a| a == "string:x-dunst-stack-tag:nyxr-7-1-2"));
        assert!(shown.ends_with(&["--".into(), "-title".into(), "&lt;text&gt;".into()]));
        assert!(!args(n, false).iter().any(|a| a == "-A"));
        let call = args(Notice { message: 0, ..n }, true);
        assert!(call.iter().any(|a| a == "default=Open"));
        assert!(!call.iter().any(|a| a.starts_with("read=") || a.contains("stack-tag")));
    }

    #[test]
    fn text_is_pasted_before_pictures() {
        let got = |types: &[&str]| {
            let (tx, rx) = std::sync::mpsc::channel();
            let tx: Tx = std::sync::Arc::new(move |e| drop(tx.send(e)));
            let types: Vec<String> = types.iter().map(|t| t.to_string()).collect();
            paste_from(&tx, &types, |t| (t != "image/gif").then(|| t.into()));
            match rx.try_recv() {
                Ok(Ev::Clipboard(Clip::Text(t))) => t,
                Ok(Ev::Clipboard(Clip::File { name, .. })) => name,
                Ok(Ev::Failed(_)) => "failed".into(),
                _ => "nothing".into(),
            }
        };
        assert_eq!(got(&["image/png", "text/plain", "UTF8_STRING"]), "UTF8_STRING");
        // No file is named in the list, so the picture counts.
        assert_eq!(got(&["text/uri-list", "image/jpeg"]), "image.jpg");
        assert_eq!(got(&["image/gif"]), "failed");
        assert_eq!(got(&["text/html"]), "nothing");
    }
}
