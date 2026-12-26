//! Replace the whole signed app, including its libraries and resources.
//! The zip and its checksum are the same ones a person can download.
use super::{checksum, runs, Hashed, ResultOf, DOWNLOAD, PROGRAM, VERSION};
use ring::digest::{Context, SHA256};
use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::{ffi::OsStrExt, fs::DirBuilderExt};
use std::path::Path;
use std::process::Command;

const EXE: &str = "Contents/MacOS/nyxr";
const PREVIOUS: &str = ".nyxr-previous.app";

pub(super) fn url(base: &str, version: &str) -> String {
    let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" };
    format!("{base}/v{version}/nyxr-v{version}-{arch}-macos.zip")
}

pub(super) fn download(input: impl Read, out: &mut dyn Write, sum: &str) -> ResultOf<()> {
    let mut stream = Hashed(input.take(DOWNLOAD + 1), Context::new(&SHA256));
    let bytes = io::copy(&mut stream, out)?;
    if !(1..=DOWNLOAD).contains(&bytes) {
        return Err("wrong size".into());
    }
    checksum(stream.1, sum)
}

fn valid(app: &Path) -> bool {
    // The signature is ad hoc. This checks completeness, not the publisher.
    Command::new("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict", "-R=identifier \"com.github.lumice.nyxr\""])
        .arg(app)
        .status()
        .is_ok_and(|s| s.success())
}

fn unpack(zip: &Path, dir: &Path) -> ResultOf<()> {
    // zipinfo -t prints "N files, M bytes uncompressed, ...".
    let info = Command::new("/usr/bin/unzip").args(["-Z", "-t"]).arg(zip).env("LC_ALL", "C").output()?;
    let report = std::str::from_utf8(&info.stdout)?;
    let bytes = report.split_whitespace().nth(2).and_then(|n| n.parse::<u64>().ok());
    if !info.status.success() || !bytes.is_some_and(|n| (1..=PROGRAM).contains(&n)) {
        return Err("wrong app size".into());
    }
    if !Command::new("/usr/bin/ditto").args(["-x", "-k"]).arg(zip).arg(dir).status()?.success() {
        return Err("could not unpack the app".into());
    }
    Ok(())
}

fn swap(old: &Path, new: &Path) -> io::Result<()> {
    let old = CString::new(old.as_os_str().as_bytes())?;
    let new = CString::new(new.as_os_str().as_bytes())?;
    // SAFETY: two live, terminated paths on the same volume. No interval
    // without an installed app, even if nyxr quits during the update.
    if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_SWAP) } == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(super) fn install(
    path: &Path,
    version: &str,
    fetch: impl FnOnce(&mut dyn Write) -> ResultOf<()>,
) -> ResultOf<bool> {
    let Some(app) = path.ancestors().nth(3) else { return Ok(false) };
    if !app.ends_with("nyxr.app") || path != app.join(EXE) || !valid(app) {
        return Ok(false);
    }
    let temp = app.with_file_name(format!(".nyxr-update-{}", std::process::id()));
    if fs::DirBuilder::new().mode(0o700).create(&temp).is_err() {
        return Ok(false);
    }
    let mut keep = false;
    let result = (|| {
        let zip = temp.join("update.zip");
        let mut file = File::create_new(&zip)?;
        fetch(&mut file)?;
        file.sync_all()?;
        drop(file);
        unpack(&zip, &temp)?;
        let new = temp.join("nyxr.app");
        if !valid(&new) || !runs(&new.join(EXE), version) {
            return Err("wrong app or version".into());
        }
        let current = File::open(path)?;
        current.try_lock()?;
        if !runs(path, VERSION) || !valid(app) {
            return Ok(false);
        }
        let previous = app.with_file_name(PREVIOUS);
        let rotate = previous.try_exists()?;
        if rotate && (previous.is_symlink() || !valid(&previous)) {
            return Ok(false);
        }
        if swap(app, &new).is_err() {
            return Ok(false);
        }
        // The staging directory now holds the last working bundle. If we
        // cannot move it to its usual place, leave it there for recovery.
        let saved = if rotate { swap(&new, &previous) } else { fs::rename(&new, &previous) };
        if saved.is_err() {
            keep = true;
            let _ = fs::remove_file(zip);
        }
        Ok(true)
    })();
    if !keep {
        let _ = fs::remove_dir_all(temp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn updates_use_the_mac_release_for_this_processor() {
        let arch = match std::env::consts::ARCH {
            "aarch64" => "arm64",
            "x86_64" => "x86_64",
            _ => panic!("no Mac release for this processor"),
        };
        assert_eq!(url("test", "1.2.3"), format!("test/v1.2.3/nyxr-v1.2.3-{arch}-macos.zip"));
        assert!(!install(Path::new("/tmp/nyxr"), "1.2.3", |_| panic!("unexpected download")).unwrap());
        assert!(download(&b"bad zip"[..], &mut io::sink(), &"0".repeat(64)).is_err());
    }

    #[test]
    #[ignore = "uses the zip and checksum made by the Mac release job"]
    fn replace_a_packed_mac_app() {
        let zip = std::env::var("NYXR_MAC_ZIP").unwrap();
        let sum = fs::read_to_string(format!("{zip}.sha256")).unwrap();
        let dir = std::env::temp_dir().join(format!("nyxr update {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        unpack(Path::new(&zip), &dir).unwrap();
        let app = dir.join("nyxr.app");
        let path = app.join(EXE);
        let original = fs::metadata(&app).unwrap().ino();
        let fetch = |out: &mut dyn Write| download(File::open(&zip)?, out, &sum);
        assert!(install(&path, "0.0.0", fetch).is_err());
        assert_eq!(fs::metadata(&app).unwrap().ino(), original);
        assert!(install(&path, VERSION, fetch).unwrap());
        assert_ne!(fs::metadata(&app).unwrap().ino(), original);
        assert!(valid(&app) && runs(&path, VERSION));
        let previous = dir.join(PREVIOUS);
        assert_eq!(fs::metadata(&previous).unwrap().ino(), original);
        assert!(valid(&previous) && runs(&previous.join(EXE), VERSION));
        let current = fs::metadata(&app).unwrap().ino();
        assert!(install(&path, VERSION, fetch).unwrap());
        assert_eq!(fs::metadata(&previous).unwrap().ino(), current);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 2);
        swap(&app, &previous).unwrap();
        assert_eq!(fs::metadata(&app).unwrap().ino(), current);
        assert!(valid(&app) && runs(&path, VERSION));
        fs::remove_dir_all(&dir).unwrap();
    }
}
