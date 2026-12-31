//! Saving a received file or picture to disk. It goes straight to the file,
//! however large it is, and takes the asked name only once all of it is there.

use crate::app::App;
use crate::net::{spawn, Ev, Http};
use std::io::Write;
use std::path::{Path, PathBuf};
#[cfg(not(any(windows, target_os = "macos")))]
use std::process::{Command, Stdio};

/// The file name at the end of an address.
pub fn name_in(url: &str) -> String {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit('/').next().unwrap_or_default();
    let decoded = crate::attach::uri_paths(&format!("file:///{last}")).pop();
    decoded.and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default()
}

/// A name that stays inside the folder it is put into.
fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last.chars().filter(|c| !c.is_control() && !"<>:\"|?*".contains(*c)).collect();
    let clean = clean.trim().trim_start_matches('.');
    if clean.is_empty() {
        "file".into()
    } else {
        // Most file systems take 255 bytes; this leaves room for a number.
        let mut end = clean.len().min(200);
        while !clean.is_char_boundary(end) {
            end -= 1;
        }
        clean[..end].into()
    }
}

/// `dir/name`, or `dir/name (2)` and so on, so that nothing is overwritten.
fn free_path(dir: &Path, name: &str) -> PathBuf {
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    let numbered = (2..).map(|n| dir.join(format!("{stem} ({n}){ext}")));
    std::iter::once(dir.join(name)).chain(numbered).find(|p| !p.exists()).unwrap_or_default()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn downloads() -> PathBuf {
    let asked = Command::new("xdg-user-dir").arg("DOWNLOAD").stderr(Stdio::null()).output().ok();
    let asked = asked.map(|o| PathBuf::from(String::from_utf8_lossy(&o.stdout).trim()));
    let home = PathBuf::from(std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).unwrap_or_default());
    asked.filter(|p| p.is_dir() && *p != home).unwrap_or_else(|| home.join("Downloads"))
}

/// Where the person wants it. `None` when they cancel.
#[cfg(target_os = "macos")]
fn ask(name: &str) -> Option<PathBuf> {
    crate::os::save_as(name)
}
#[cfg(not(any(windows, target_os = "macos")))]
fn ask(name: &str) -> Option<PathBuf> {
    let dir = downloads();
    let suggested = free_path(&dir, name).to_string_lossy().into_owned();
    let tries: [(&str, Vec<String>); 2] = [
        ("kdialog", vec!["--getsavefilename".into(), suggested.clone()]),
        ("zenity", vec!["--file-selection".into(), "--save".into(), format!("--filename={suggested}")]),
    ];
    for (program, args) in tries {
        let Ok(o) = Command::new(program).args(args).stderr(Stdio::null()).output() else { continue };
        let out = String::from_utf8_lossy(&o.stdout);
        let out = out.trim_end_matches('\n');
        return (o.status.success() && !out.is_empty()).then(|| PathBuf::from(out));
    }
    // No dialog to ask with: it goes to the downloads folder.
    Some(PathBuf::from(suggested))
}

fn fetch(http: &Http, url: &str, to: &Path) -> Result<(), String> {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = PathBuf::from(part);
    // Never over a file that happens to have that name already.
    let mut file = std::fs::File::options().write(true).create_new(true).open(&part).map_err(|e| e.to_string())?;
    let done = http
        .download(url, &mut file)
        .and_then(|()| file.flush().map_err(|e| e.to_string()))
        .and_then(|()| std::fs::rename(&part, to).map_err(|e| e.to_string()));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done
}

impl App {
    /// Asks where to put a file, then fetches it there.
    pub fn save_file(&mut self, url: String, name: String) {
        #[cfg(target_os = "android")]
        if self.save_to.is_none() {
            return self.export(url, safe_name(&name), crate::os::Export::Save);
        }
        let (http, tx) = (self.net.http.clone(), self.net.tx.clone());
        let fixed = self.save_to.clone();
        spawn("save", move || {
            let name = safe_name(&name);
            let to = if let Some(dir) = fixed {
                Some(free_path(&dir, &name))
            } else {
                #[cfg(windows)]
                match crate::os::save_as(&name) {
                    Ok(path) => path,
                    Err(e) => return tx(Ev::Failed(e)),
                }
                #[cfg(not(windows))]
                ask(&name)
            };
            let Some(to) = to else { return };
            tx(Ev::Failed(match fetch(&http, &url, &to) {
                Ok(()) => format!("Saved to {}", to.display()),
                Err(e) => format!("Couldn't save {name}: {e}"),
            }));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_from_outside_stays_in_its_folder() {
        assert_eq!(safe_name("../../.bashrc"), "bashrc");
        assert_eq!(safe_name("C:\\x\\a?b.png"), "ab.png");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name("photo 1.jpg"), "photo 1.jpg");
        assert!(safe_name(&"é".repeat(300)).len() <= 200);
        assert_eq!(name_in("https://x/a/My%20cat.png?size=600"), "My cat.png");
    }
}
