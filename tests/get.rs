//! get.sh finds, checks and installs the newest release. A pretend curl hands it one.
#![cfg(target_os = "linux")]

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Output};

const NAME: &str = "nyxr-v1.2.3-x86_64-linux";

fn script(at: &Path, text: &str) {
    std::fs::write(at, format!("#!/bin/sh\n{text}\n")).unwrap();
    std::fs::set_permissions(at, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[test]
fn installs_only_what_is_whole_and_runs() {
    let dir = std::env::temp_dir().join(format!("nyxr-get-{}", std::process::id()));
    let (release, bin, tmp) = (dir.join(NAME), dir.join("bin"), dir.join("tmp"));
    for d in [&release, &bin, &tmp] {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"), release.join("install.sh")).unwrap();
    std::fs::write(release.join("nyxr.desktop"), "").unwrap();
    std::fs::write(release.join("nyxr.svg"), "").unwrap();
    script(
        &bin.join("curl"),
        r#"for a; do url=$a; done
case $url in
    */releases/latest) printf %s "$LATEST" ;;
    */releases/download/v1.2.3/*) while [ "$1" != -o ]; do shift; done; cp "$FILES/${url##*/}" "$2" ;;
    *) exit 22 ;;
esac"#,
    );
    let pack = |program: &str| {
        script(&release.join("nyxr"), program);
        let made = Command::new("sh")
            .args(["-c", &format!("tar czf {NAME}.tar.gz {NAME} && sha256sum {NAME}.tar.gz > {NAME}.tar.gz.sha256")])
            .current_dir(&dir)
            .status();
        assert!(made.unwrap().success());
    };
    let run = |to: &str, latest: &str| -> Output {
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let mut c = Command::new("sh");
        c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/get.sh")).current_dir(&dir);
        c.env("PATH", path).env("PREFIX", to).env("FILES", &dir).env("TMPDIR", &tmp);
        c.env("LATEST", format!("https://github.com/Lumice/nyxr/releases{latest}")).output().unwrap()
    };
    let said = |o: &Output| String::from_utf8_lossy(&o.stderr).into_owned();

    pack("exit 0");
    let good = run("good", "/tag/v1.2.3");
    let none = run("none", "");
    pack("exit 1");
    let old = run("old", "/tag/v1.2.3");
    std::fs::write(dir.join(format!("{NAME}.tar.gz")), "half").unwrap();
    let damaged = run("damaged", "/tag/v1.2.3");
    let mut c = Command::new("sh");
    c.arg(concat!(env!("CARGO_MANIFEST_DIR"), "/get.sh")).env_remove("HOME").env_remove("PREFIX");
    let lost = c.env("PATH", format!("{}:{}", bin.display(), std::env::var("PATH").unwrap())).output().unwrap();
    let there = ["good", "none", "old", "damaged"].map(|d| dir.join(d).join("bin/nyxr").exists());
    let left = std::fs::read_dir(&tmp).unwrap().count();
    std::fs::remove_dir_all(&dir).unwrap();

    assert!(good.status.success(), "{}", said(&good));
    for (o, why) in [(&none, "found no release"), (&old, "doesn't run"), (&damaged, "is damaged"), (&lost, "no HOME")] {
        assert!(!o.status.success() && said(o).contains(why), "{why}: {}", said(o));
    }
    assert_eq!((there, left), ([true, false, false, false], 0));
}
