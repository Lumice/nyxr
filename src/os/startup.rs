//! Only an explicit settings click enables login startup. When the program
//! moves, repair its existing entry on the next launch.
use std::io;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

// After a self-update current_exe can point at the old, deleted program.
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

#[cfg(target_os = "linux")]
pub(crate) use super::capture::Background;

#[cfg(target_os = "linux")]
pub(crate) fn request(autostart: bool, close: bool) -> Result<Background, String> {
    let reason = if close {
        c"Keep nyxr in the tray when the window closes."
    } else if autostart {
        c"Start nyxr when I sign in."
    } else {
        c"Change login startup."
    };
    super::capture::background(autostart, reason)
}

pub fn init(enabled: bool) {
    if super::flatpak() {
        return;
    }
    if let Ok(path) = std::env::current_exe() {
        let _ = PROGRAM.set(path);
        if enabled {
            let _ = write(Action::Repair);
        }
    }
}

pub fn set(on: bool) -> io::Result<()> {
    write(if on { Action::Enable } else { Action::Disable })
}

#[cfg(windows)]
const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

enum Action {
    Enable,
    Disable,
    Repair,
}

fn write(action: Action) -> io::Result<()> {
    if cfg!(any(test, target_os = "android")) || super::flatpak() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    #[cfg(unix)]
    let file = login_file()?;
    if matches!(action, Action::Disable) {
        #[cfg(windows)]
        return super::registry::write(RUN, "nyxr", None);
        #[cfg(unix)]
        return change(&file, None);
    }
    let repair = matches!(action, Action::Repair);
    let exe = PROGRAM
        .get()
        .and_then(|p| p.to_str())
        .filter(|s| !s.contains(['\n', '\r', '\t', '\0']))
        .ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(windows)]
    {
        let cmd = windows(exe)?;
        if repair {
            let Some(old) = super::registry::read(RUN, "nyxr") else { return Ok(()) };
            let path = old.strip_prefix('"').and_then(|s| s.strip_suffix("\" --login"));
            if old == cmd || !path.is_some_and(|p| !p.contains('"') && missing(p)) {
                return Ok(());
            }
        }
        super::registry::write(RUN, "nyxr", Some(&cmd))
    }
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        let entry = agent;
        #[cfg(not(target_os = "macos"))]
        let entry = desktop;
        let contents = entry(exe);
        if repair {
            let old = std::fs::read_to_string(&file)?;
            if old == contents || !moved(&old, entry) {
                return Ok(());
            }
        }
        change(&file, Some(&contents))
    }
}

fn missing(path: &str) -> bool {
    Path::new(path).is_absolute() && matches!(Path::new(path).try_exists(), Ok(false))
}

#[cfg(unix)]
fn login_file() -> io::Result<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        let home =
            std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute()).ok_or(io::ErrorKind::NotFound)?;
        Ok(home.join("Library/LaunchAgents/com.github.lumice.nyxr.login.plist"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        let root = super::config_dir();
        let dir = root.parent().filter(|p| p.is_absolute()).ok_or(io::ErrorKind::NotFound)?;
        Ok(dir.join("autostart/nyxr-login.desktop"))
    }
}

#[cfg(unix)]
fn moved(old: &str, entry: fn(&str) -> String) -> bool {
    // Match the entire generated file. Leave disabled or customized entries alone.
    let template = entry("@");
    let Some((before, after)) = template.split_once('@') else { return false };
    let Some(path) = old.strip_prefix(before).and_then(|s| s.strip_suffix(after)) else { return false };
    let path = if template.starts_with("<?xml") {
        path.replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&")
    } else {
        path.replace(r"\\\\", "\\").replace(r#"\\""#, "\"").replace(r"\\$", "$").replace(r"\\`", "`").replace("%%", "%")
    };
    entry(&path) == old && missing(&path)
}

#[cfg(unix)]
fn change(file: &Path, contents: Option<&str>) -> io::Result<()> {
    use std::{fs, io::Write};
    let Some(text) = contents else {
        return match fs::remove_file(file) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    };
    fs::create_dir_all(file.parent().ok_or(io::ErrorKind::InvalidInput)?)?;
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    let mut out = fs::OpenOptions::new().create_new(true).write(true).open(&tmp)?;
    let result = out.write_all(text.as_bytes()).and_then(|_| fs::rename(&tmp, file));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn desktop(path: &str) -> String {
    // Exec unescapes twice, first as a desktop string, then a quoted argument.
    let mut exe = String::new();
    for c in path.chars() {
        match c {
            '\\' => exe.push_str(r"\\\\"),
            '"' | '$' | '`' => {
                exe.push_str(r"\\");
                exe.push(c);
            }
            '%' => exe.push_str("%%"),
            _ => exe.push(c),
        }
    }
    format!("[Desktop Entry]\nType=Application\nName=nyxr\nExec=\"{exe}\" --login\nTerminal=false\n")
}

#[cfg(any(target_os = "macos", test))]
fn agent(path: &str) -> String {
    let exe = path.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>Label</key><string>com.github.lumice.nyxr.login</string>
<key>ProgramArguments</key><array><string>{exe}</string><string>--login</string></array>
<key>RunAtLoad</key><true/>
</dict></plist>
"#
    )
}

#[cfg(any(windows, test))]
fn windows(exe: &str) -> io::Result<String> {
    let cmd = format!("\"{exe}\" --login");
    if exe.contains('"') || cmd.encode_utf16().count() >= 260 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(cmd)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn startup_paths_are_single_arguments() {
        assert_eq!(windows(r"C:\Programs and files\nyxr.exe").unwrap(), r#""C:\Programs and files\nyxr.exe" --login"#);
        assert!(windows(&"x".repeat(260)).is_err());
        assert!(agent("/A & <B>/nyxr").contains("<string>/A &amp; &lt;B&gt;/nyxr</string><string>--login</string>"));
        assert!(desktop("/A $HOME %x/nyxr").contains(r#"Exec="/A \\$HOME %%x/nyxr" --login"#));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_moved_program_needs_a_new_login_path() {
        let dir = std::env::temp_dir().join(format!("nyxr-move-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let exe = dir.join(r#"A $% & <B> "nyxr""#);
        std::fs::write(&exe, "original").unwrap();
        for entry in [desktop, agent] {
            let old = entry(exe.to_str().unwrap());
            assert!(!moved(&old, entry));
            std::fs::rename(&exe, dir.join("new")).unwrap();
            assert!(moved(&old, entry));
            assert!(!moved(&format!("{old}Hidden=true\n"), entry));
            std::fs::rename(dir.join("new"), &exe).unwrap();
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn startup_can_be_enabled_replaced_and_removed_in_a_fake_home() {
        let home = std::env::temp_dir().join(format!("nyxr-login-{}", std::process::id()));
        std::fs::create_dir(&home).unwrap();
        for (file, entry) in [
            (".config/autostart/nyxr-login.desktop", desktop("/A B/nyxr")),
            ("Library/LaunchAgents/nyxr.plist", agent("/A B/nyxr")),
        ] {
            let path = home.join(file);
            change(&path, None).unwrap();
            change(&path, Some("old")).unwrap();
            change(&path, Some(&entry)).unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), entry);
            change(&path, None).unwrap();
            assert!(!path.exists());
        }
        std::fs::remove_dir_all(home).unwrap();
    }
}
