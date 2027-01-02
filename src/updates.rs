//! Only the binaries we publish look for updates. No account or Fluxer connection
//! is involved, even when the check is started from Settings.

use crate::app::{Act, App};
use crate::canvas::{Canvas, Rect};
use crate::net::Ev;
use crate::text::{self, Kind, Span};
use crate::view::Face;
use flate2::bufread::GzDecoder;
use ring::digest::{Context, SHA256};
use std::fs::{self, File};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
#[path = "os/mac_update.rs"]
mod mac_update;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASE: bool = option_env!("NYXR_RELEASE").is_some();
/// Says which one a build that isn't an official release is. Whoever builds it may set it.
const BUILD: Option<&str> = option_env!("NYXR_BUILD");
const INTERVAL: Duration = Duration::from_secs(12 * 3600);
const NOTES: usize = 16 << 10;
const DOWNLOAD: u64 = 32 << 20;
const PROGRAM: u64 = 96 << 20;

/// The version, and whether it is an official one.
pub fn build() -> String {
    match BUILD.filter(|b| !b.is_empty()) {
        _ if RELEASE => format!("{VERSION}, official release"),
        Some(b) => format!("{VERSION}, NOT an official release ({b})"),
        None => format!("{VERSION}, NOT an official release"),
    }
}

fn number(s: &str) -> Option<[u32; 3]> {
    let mut parts = s.split('.');
    let mut result = [0; 3];
    for n in &mut result {
        let p = parts.next()?;
        if !p.bytes().all(|b| b.is_ascii_digit()) || p.len() > 1 && p.starts_with('0') {
            return None;
        }
        *n = p.parse().ok()?;
    }
    parts.next().is_none().then_some(result)
}

#[derive(serde::Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
}

impl Release {
    fn newer(&self, current: &str) -> Option<&str> {
        let v = self.tag_name.strip_prefix('v')?;
        (!self.draft && !self.prerelease && number(v)? > number(current)?).then_some(v)
    }
}

pub struct News {
    pub version: String,
    pub notes: String,
    // Keep the original path. On Linux current_exe now names a deleted file.
    pub installed: Option<PathBuf>,
}

#[derive(Clone, Copy)]
enum Source {
    GitHub,
    #[cfg(debug_assertions)]
    Tour(u16),
}

#[derive(Default)]
pub struct Updates {
    pub at: Option<Instant>,
    pub checking: bool,
    pub seen: bool,
    pub news: Option<News>,
    pub since: Option<String>,
    manual: bool,
    source: Option<Source>,
}

impl Updates {
    pub fn start(auto: bool) -> Self {
        Self::start_for(auto, RELEASE, crate::os::flatpak())
    }

    fn start_for(auto: bool, release: bool, sandboxed: bool) -> Self {
        let mut u = Self::default();
        if release && !sandboxed {
            u.source = Some(Source::GitHub);
            u.at = auto.then(|| Instant::now() + Duration::from_secs(90));
            let dir = crate::config_dir();
            let file = dir.join("version");
            // 0.1.0 saved its settings but no version.
            let previous =
                fs::read_to_string(&file).ok().or_else(|| dir.join("config.toml").exists().then(|| "0.1.0".into()));
            if previous.as_deref() != Some(VERSION) && crate::os::own_dir(&dir).is_ok() {
                let _ = fs::write(file, VERSION);
            }
            u.since = previous.filter(|v| matches!((number(v), number(VERSION)), (Some(old), Some(now)) if old < now));
        }
        u
    }

    pub fn enabled(&self) -> bool {
        self.source.is_some()
    }

    #[cfg(debug_assertions)]
    pub fn pretend(&mut self, port: u16, auto: bool) {
        if !RELEASE && !crate::os::flatpak() {
            self.source = Some(Source::Tour(port));
            self.at = auto.then(|| Instant::now() + Duration::from_millis(100));
        }
    }

    pub fn ready(&self) -> bool {
        self.news.as_ref().is_some_and(|n| n.installed.is_some())
    }
}

impl App {
    pub fn toggle_updates(&mut self) {
        self.cfg.auto_update = !self.cfg.auto_update;
        let u = &mut self.updates;
        u.at = (self.cfg.auto_update && u.enabled() && !u.checking && !u.ready()).then(Instant::now);
    }

    pub fn check_updates(&mut self, manual: bool) {
        let u = &mut self.updates;
        let Some(source) = u.source else { return };
        if u.checking || u.ready() {
            return;
        }
        u.at = None;
        u.checking = true;
        u.manual = manual;
        let tx = self.net.desktop.clone();
        crate::net::spawn("updates", move || {
            tx(Ev::Checked(check(source).map_err(|_| ())));
        });
        if manual {
            self.all();
        }
    }

    pub fn checked(&mut self, result: Result<Option<News>, ()>) {
        let u = &mut self.updates;
        u.checking = false;
        let message = match result {
            Ok(news) => {
                u.news = news;
                u.news.is_none().then_some("You're up to date")
            }
            Err(()) => Some("Couldn't check for updates"),
        };
        if self.cfg.auto_update && !u.ready() {
            u.at = Some(Instant::now() + INTERVAL);
        }
        if let Some(s) = message.filter(|_| u.manual) {
            self.say(s);
        }
        self.all();
    }

    pub fn restart(&mut self) {
        if self.voice.call.is_some() || !self.updates.ready() {
            return;
        }
        if !self.save_drafts() {
            return self.say("Couldn't save drafts. Please try again.");
        }
        let path = self.updates.news.as_ref().and_then(|n| n.installed.as_ref());
        if self.headless || path.is_some_and(|p| Command::new(p).spawn().is_ok()) {
            self.quit = true;
        } else {
            self.say("Couldn't restart nyxr");
        }
    }
}

type ResultOf<T> = Result<T, Box<dyn std::error::Error>>;

fn check(source: Source) -> ResultOf<Option<News>> {
    let (latest, downloads, target) = match source {
        Source::GitHub => (
            "https://api.github.com/repos/Lumice/nyxr/releases/latest".to_string(),
            "https://github.com/Lumice/nyxr/releases/download".to_string(),
            Some(std::env::current_exe()?),
        ),
        #[cfg(debug_assertions)]
        Source::Tour(port) => (
            format!("http://127.0.0.1:{port}/releases/latest"),
            format!("http://127.0.0.1:{port}/releases/download"),
            None,
        ),
    };
    let agent = ureq::Agent::config_builder()
        .user_agent("nyxr")
        .https_only(target.is_some())
        .timeout_connect(Some(Duration::from_secs(10)))
        .timeout_global(Some(Duration::from_secs(180)))
        .build()
        .new_agent();
    let get = |url: &str| agent.get(url).header("Accept-Encoding", "identity").call();
    let metadata = get(&latest)?.body_mut().with_config().limit(256 << 10).read_to_vec()?;
    let release: Release = serde_json::from_slice(&metadata)?;
    let Some(v) = release.newer(VERSION) else { return Ok(None) };
    let mut news = News {
        version: v.into(),
        notes: release
            .body
            .as_deref()
            .filter(|s| !s.trim().is_empty() && s.len() <= NOTES)
            .unwrap_or("No release notes available.")
            .replace("\r\n", "\n"),
        installed: None,
    };
    #[cfg(target_os = "macos")]
    if let Some(path) = &target {
        let url = mac_update::url(&downloads, v);
        let installed = mac_update::install(path, v, |out| {
            let sum = get(&format!("{url}.sha256"))?.body_mut().with_config().limit(256).read_to_string()?;
            let mut response = get(&url)?;
            mac_update::download(response.body_mut().as_reader(), out, &sum)
        })?;
        if installed {
            news.installed = Some(path.clone());
        }
        return Ok(Some(news));
    }
    let os = std::env::consts::OS;
    let url = format!("{downloads}/v{v}/nyxr-v{v}-x86_64-{os}.bin.gz");
    let download = |out: &mut dyn Write| -> ResultOf<()> {
        let sum = get(&format!("{url}.sha256"))?.body_mut().with_config().limit(256).read_to_string()?;
        let mut response = get(&url)?;
        unpack(response.body_mut().as_reader(), out, &sum, DOWNLOAD, PROGRAM)?;
        Ok(())
    };
    if let Some(path) = target {
        if install(&path, v, download)? {
            news.installed = Some(path);
        }
    } else {
        // A tour checks the same bytes but never saves or runs them.
        download(&mut io::sink())?;
        news.installed = Some(PathBuf::new());
    }
    Ok(Some(news))
}

// Hash the compressed bytes as they arrive. Neither file needs to fit in memory.
struct Hashed<R>(R, Context);

impl<R: Read> Read for Hashed<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.update(&buf[..n]);
        Ok(n)
    }
}

fn unpack(input: impl Read, out: &mut dyn Write, sum: &str, packed: u64, limit: u64) -> ResultOf<()> {
    let mut stream = Hashed(input.take(packed + 1), Context::new(&SHA256));
    let mut reader = BufReader::new(&mut stream);
    let len = io::copy(&mut GzDecoder::new(&mut reader).take(limit + 1), out)?;
    if len == 0 || len > limit || reader.read(&mut [0])? != 0 || stream.0.limit() == 0 {
        return Err("wrong size".into());
    }
    checksum(stream.1, sum)
}

fn checksum(hash: Context, sum: &str) -> ResultOf<()> {
    let mut hex = String::with_capacity(64);
    for b in hash.finish().as_ref() {
        use std::fmt::Write;
        write!(hex, "{b:02x}")?;
    }
    if sum.split_whitespace().next() != Some(hex.as_str()) {
        return Err("wrong checksum".into());
    }
    Ok(())
}

fn runs(path: &Path, version: &str) -> bool {
    Command::new(path)
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success() && String::from_utf8_lossy(&o.stdout).trim() == format!("nyxr {version}"))
}

/// False means the user needs to install it themselves.
fn install(path: &Path, version: &str, download: impl FnOnce(&mut dyn Write) -> ResultOf<()>) -> ResultOf<bool> {
    let tmp = path.with_added_extension(format!("nyxr-{}.exe", std::process::id()));
    let mut file = match File::create_new(&tmp) {
        Ok(f) => f,
        Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem) => {
            return Ok(false)
        }
        Err(e) => return Err(e.into()),
    };
    let result = (|| {
        download(&mut file)?;
        file.flush()?;
        file.set_permissions(fs::metadata(path)?.permissions())?;
        file.sync_all()?;
        drop(file);
        if !runs(&tmp, version) {
            return Err("wrong version".into());
        }
        // Two copies can finish downloading at the same time.
        #[cfg(unix)]
        let current = File::open(path)?;
        #[cfg(unix)]
        current.try_lock()?;
        if !runs(path, VERSION) {
            return Err("wrong version".into());
        }
        replace(&tmp, path)?;
        Ok(true)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(unix)]
fn replace(tmp: &Path, path: &Path) -> io::Result<()> {
    // Keep the installed name in place until the atomic rename. On file
    // systems without hard links, leave installation to the user.
    let old = tmp.with_added_extension("old");
    fs::hard_link(path, &old)?;
    let result = fs::rename(&old, backup(path)).and_then(|_| fs::rename(tmp, path));
    // rename is a no-op if a previous attempt left two links to the same file.
    let _ = fs::remove_file(old);
    result
}

fn backup(path: &Path) -> PathBuf {
    path.with_added_extension(if cfg!(windows) { "nyxr-old.exe" } else { "nyxr-old" })
}

// Don't exit the process between the two renames.
#[cfg(windows)]
static EXITING: std::sync::Mutex<bool> = std::sync::Mutex::new(false);

#[cfg(windows)]
pub fn exiting() {
    *EXITING.lock().unwrap() = true;
}

#[cfg(windows)]
fn replace(tmp: &Path, path: &Path) -> io::Result<()> {
    let closing = EXITING.lock().unwrap();
    if *closing {
        return Err(io::ErrorKind::Interrupted.into());
    }
    move_aside(tmp, path, crate::os::rename_new)
}

#[cfg(any(windows, test))]
fn move_aside(tmp: &Path, path: &Path, rename: fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    let old = tmp.with_added_extension("old.exe");
    rename(path, &old)?;
    if let Err(e) = rename(tmp, path) {
        if rename(&old, path).is_err() && !path.try_exists()? {
            fs::hard_link(old, path)?;
        }
        return Err(e);
    }
    // Rotate only after both renames succeed. If the previous backup is
    // still in use, the working copy remains beside the update instead.
    let _ = fs::rename(old, backup(path));
    Ok(())
}

fn history(changes: &str, since: Option<&str>) -> String {
    let mut notes = String::new();
    let mut keep = false;
    for line in changes.lines() {
        if let Some(v) = line.strip_prefix("## ") {
            let Some(n) = number(v) else { continue };
            if since.and_then(number).is_some_and(|old| n <= old) {
                break;
            }
            keep = true;
        }
        if keep {
            notes.push_str(line);
            notes.push('\n');
        }
    }
    notes
}

impl App {
    pub fn news_view(&mut self, cv: &mut Canvas, all: bool, scroll: f32) -> f32 {
        let u = &self.updates;
        let label = u
            .news
            .as_ref()
            .map(|n| format!("nyxr {}", n.version))
            .or_else(|| u.since.as_ref().map(|v| format!("Since {v}")));
        let mut tabs = vec![];
        if let Some(s) = &label {
            tabs.push((s.as_str(), Act::News(false), !all));
        }
        tabs.push(("All versions", Act::News(true), all || label.is_none()));
        let mut area = self.shell(cv, "What's new", tabs);
        let t = self.theme.clone();
        let c = &t.colors;
        let text = if let Some(n) = self.updates.news.as_ref().filter(|_| !all) {
            let body = n.notes.clone();
            let ready = n.installed.is_some();
            area.h -= self.px(50.0);
            let mut foot = Rect::new(area.x, area.bottom() + self.px(8.0), area.w, self.px(34.0));
            self.rule(cv, area.x, area.bottom(), area.w);
            let s = if !ready {
                "Install this version from GitHub."
            } else if self.voice.call.is_some() {
                "Restart after your call to use this version."
            } else {
                let w = self.tw("Restart now", Face::Ui) + self.px(32.0);
                let r = Rect::new(foot.right() - w, foot.y, w, foot.h);
                self.button(cv, r, "Restart now", Act::Restart, true);
                foot.w -= w + self.px(8.0);
                "Ready the next time you open nyxr."
            };
            self.txt(cv, s, foot.x, foot.y + foot.h / 2, foot.w, Face::Ui, c.muted);
            body
        } else {
            let since = self.updates.since.as_deref().filter(|_| !all);
            history(include_str!("../CHANGELOG.md"), since)
        };
        let mut lines = vec![];
        let mut y = 0;
        for mut b in text::parse_with(&self.cfg.display, &text) {
            // No mentions, remote emoji or direct jumps into Fluxer.
            for run in &mut b.runs {
                run.span = match run.span.take() {
                    Some(Span::Link(url)) if crate::web(&url) => Some(Span::External(url)),
                    s @ Some(Span::Code | Span::Tint(_) | Span::Time(..)) => s,
                    _ => None,
                };
            }
            let (scale, color) = match b.kind {
                Kind::Head(_) => (1.3, c.bright),
                Kind::Quote | Kind::Alert(_) | Kind::Small => (0.95, c.muted),
                Kind::Code => (0.95, c.code_text),
                Kind::Para | Kind::Item(_) | Kind::Table(_) => (1.0, c.text),
            };
            let block = self.rich(&b.runs, t.fonts.size * scale, color, area.w, 0, false);
            let h = block.h;
            lines.push((block, color, y));
            y += h + self.px(8.0);
        }
        let scroll = scroll.min((y - area.h).max(0) as f32);
        let clip = cv.push_clip(area);
        for (block, color, dy) in lines {
            let r = Rect::new(area.x, area.y + dy - scroll as i32, area.w, block.h);
            if !r.intersect(&area).empty() {
                self.block_view(cv, &block, color, r, (0, 0), area, &[]);
            }
        }
        cv.clip = clip;
        scroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::{write::GzEncoder, Compression};

    #[test]
    fn flatpak_leaves_updates_to_flatpak_even_for_a_release_build() {
        let flatpak = Updates::start_for(true, true, true);
        assert!(!flatpak.enabled());
        assert!(flatpak.at.is_none());

        let native = Updates::start_for(true, true, false);
        assert!(native.enabled());
        assert!(native.at.is_some());
    }

    #[test]
    fn only_a_newer_stable_release_counts() {
        let mut r = Release { tag_name: "v1.10.0".into(), draft: false, prerelease: false, body: None };
        assert_eq!(r.newer("1.9.9"), Some("1.10.0"));
        for v in ["1.10.0", "1.10.1", "2.0.0", "1.0", ""] {
            assert!(r.newer(v).is_none());
        }
        r.draft = true;
        assert!(r.newer("1.9.9").is_none());
        r.draft = false;
        r.prerelease = true;
        assert!(r.newer("1.9.9").is_none());
        r.prerelease = false;
        for tag in ["v2.1", "v2.0.1.2", "v2.0.0-rc1", "v2.0.0+build", "v02.0.0", "v+2.0.0", "v2.1.0/../", "2.1.0"] {
            r.tag_name = tag.into();
            assert!(r.newer("1.9.9").is_none());
        }
    }

    #[test]
    fn all_the_versions_skipped_are_included() {
        let changes = "# Log\n## Unreleased\nLater\n## 1.10.0\nA\n## 1.9.1\nB\n## 1.9.0\nC\n";
        assert_eq!(history(changes, Some("1.9.0")), "## 1.10.0\nA\n## 1.9.1\nB\n");
        assert!(history(changes, None).ends_with("## 1.9.0\nC\n"));
    }

    fn pack(bytes: &[u8]) -> (Vec<u8>, String) {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(bytes).unwrap();
        let data = enc.finish().unwrap();
        let hash = ring::digest::digest(&SHA256, &data);
        let mut sum = String::new();
        for b in hash.as_ref() {
            use std::fmt::Write;
            write!(sum, "{b:02x}").unwrap();
        }
        (data, format!("{sum}  nyxr.bin.gz\n"))
    }

    #[test]
    fn checksum_covers_the_download_and_both_sizes_are_limited() {
        let (mut data, sum) = pack(&[42; 1024]);
        let n = data.len() as u64;
        let mut out = vec![];
        unpack(&data[..], &mut out, &sum, n, 1024).unwrap();
        assert_eq!(out, [42; 1024]);
        let bad = |bytes: &[u8], checksum: &str, a, b| {
            assert!(unpack(bytes, &mut io::sink(), checksum, a, b).is_err());
        };
        bad(&data, &sum, n - 1, PROGRAM);
        bad(&data, &sum, DOWNLOAD, 1023);
        bad(&data, &"0".repeat(64), DOWNLOAD, PROGRAM);
        bad(&data, &sum[..63], DOWNLOAD, PROGRAM);
        bad(&data[1..], &sum, DOWNLOAD, PROGRAM);
        bad(&data[..data.len() - 1], &sum, DOWNLOAD, PROGRAM);
        data.push(0);
        bad(&data, &sum, DOWNLOAD, PROGRAM);
    }

    #[test]
    fn a_failed_second_rename_puts_the_old_program_back() {
        let dir = std::env::temp_dir().join(format!("nyxr-restore-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("nyxr.exe");
        fs::write(&path, b"old").unwrap();
        assert!(move_aside(&dir.join("missing"), &path, |a, b| fs::rename(a, b)).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"old");
        assert!(!backup(&path).exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn consecutive_updates_keep_the_last_working_program() {
        let dir = std::env::temp_dir().join(format!("nyxr-backup-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("nyxr.exe");
        let tmp = dir.join("download");
        fs::write(&path, "first").unwrap();
        for (old, new) in [("first", "second"), ("second", "third")] {
            fs::write(&tmp, new).unwrap();
            move_aside(&tmp, &path, |a, b| {
                if b.try_exists()? {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                fs::rename(a, b)
            })
            .unwrap();
            assert_eq!(fs::read_to_string(backup(&path)).unwrap(), old);
            assert_eq!(fs::read_to_string(&path).unwrap(), new);
        }
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_folder_never_starts_the_download() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nyxr-read-only-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
        let path = dir.join("nyxr");
        // Some test runners can write even in a read-only folder.
        if File::create_new(&path).is_ok() {
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
            fs::remove_dir_all(dir).unwrap();
            return;
        }
        let result = install(&path, "1.2.3", |_| panic!("unexpected download"));
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_dir(dir).unwrap();
        assert!(!result.unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn replaces_a_copy_and_starts_it_only_after_verification() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("nyxr-program-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let source = dir.join("original");
        let path = dir.join("nyxr");
        fs::write(&source, format!("#!/bin/sh\necho nyxr {VERSION}\n")).unwrap();
        fs::set_permissions(&source, fs::Permissions::from_mode(0o751)).unwrap();
        fs::copy(&source, &path).unwrap();
        let try_it = |program: &str| {
            let (data, sum) = pack(program.as_bytes());
            install(&path, "1.2.3", |out| unpack(&data[..], out, &sum, DOWNLOAD, PROGRAM))
        };
        for bad in ["not executable", "#!/bin/sh\necho nyxr 1.2.2", "#!/bin/sh\necho nyxr 1.2.3\nexit 1"] {
            assert!(try_it(bad).is_err());
            assert!(runs(&path, VERSION));
            assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        }
        assert!(try_it("#!/bin/sh\nif [ \"$1\" = --version ]; then echo nyxr 1.2.3; else echo running; fi").unwrap());
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o751);
        assert!(runs(&backup(&path), VERSION));
        let started = Command::new(&path).output().unwrap();
        fs::remove_dir_all(dir).unwrap();
        assert!(started.status.success());
        assert_eq!(started.stdout, b"running\n");
    }
}
