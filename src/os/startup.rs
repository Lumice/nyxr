//! Change login startup only from an explicit settings click. A manual launch
//! always opens the window, even for someone who starts hidden at login.

use std::io;
#[cfg(unix)]
use std::path::Path;

pub fn set(on: bool) -> io::Result<()> {
    if cfg!(test) {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let path = std::env::current_exe()?;
    let exe = path.to_str().filter(|s| !s.contains(['\n', '\r', '\t', '\0'])).ok_or(io::ErrorKind::InvalidInput)?;
    #[cfg(windows)]
    {
        let cmd = windows(exe)?;
        super::registry::write(r"Software\Microsoft\Windows\CurrentVersion\Run", "nyxr", on.then_some(cmd.as_str()))
    }
    #[cfg(unix)]
    {
        #[cfg(target_os = "macos")]
        let (file, contents) = {
            let home = std::env::var_os("HOME")
                .map(std::path::PathBuf::from)
                .filter(|p| p.is_absolute())
                .ok_or(io::ErrorKind::NotFound)?;
            (home.join("Library/LaunchAgents/com.github.lumice.nyxr.login.plist"), agent(exe))
        };
        #[cfg(not(target_os = "macos"))]
        let (file, contents) = {
            let root = super::config_dir();
            let dir = root.parent().filter(|p| p.is_absolute()).ok_or(io::ErrorKind::NotFound)?;
            (dir.join("autostart/nyxr-login.desktop"), desktop(exe))
        };
        change(&file, on.then_some(contents.as_str()))
    }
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
