//! install.sh puts everything where PREFIX says.
#![cfg(all(unix, not(target_os = "macos")))]

use std::process::Command;

#[test]
fn a_relative_prefix_counts_from_where_you_are() {
    let dir = std::env::temp_dir().join(format!("nyxr-install-{}", std::process::id()));
    let (release, here) = (dir.join("release"), dir.join("here"));
    std::fs::create_dir_all(&release).unwrap();
    std::fs::create_dir_all(&here).unwrap();
    std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/install.sh"), release.join("install.sh")).unwrap();
    for f in ["nyxr", "nyxr.desktop", "nyxr.svg"] {
        std::fs::write(release.join(f), f).unwrap();
    }
    let run = |prefix: &str| {
        let out = Command::new("sh").arg("../release/install.sh").env("PREFIX", prefix).current_dir(&here).output();
        assert!(out.unwrap().status.success());
    };
    run("out");
    let whole = dir.join("whole");
    run(whole.to_str().unwrap());
    let there = [here.join("out/bin/nyxr").exists(), whole.join("bin/nyxr").exists(), release.join("out").exists()];
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(there, [true, true, false]);
}
