//! For Windows only: puts the icon, the version details and the manifest into the
//! program. It writes the resource file itself, so this needs no other crate and no
//! Windows SDK. For Linux it does nothing.

use std::path::Path;

const ICON: &str = "assets/nyxr.ico";
const MANIFEST: &str = "assets/windows.manifest";

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let var = |n: &str| std::env::var(n).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "windows" {
        return;
    }
    println!("cargo:rerun-if-changed={ICON}\ncargo:rerun-if-changed={MANIFEST}");
    let res = Path::new(&var("OUT_DIR")).join("nyxr.res");
    std::fs::write(&res, resources(&var("CARGO_PKG_VERSION"))).unwrap();
    // As much stack for the main thread as it gets on Linux.
    const STACK: u32 = 8 << 20;
    if var("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bins={}", res.display());
        println!("cargo:rustc-link-arg-bins=/STACK:{STACK}");
        return;
    }
    // GNU's linker takes objects only.
    let obj = res.with_extension("o");
    let tool = if cfg!(windows) { "windres" } else { "x86_64-w64-mingw32-windres" };
    let mut run = std::process::Command::new(tool);
    run.args(["-J", "res", "-O", "coff", "-i"]).arg(&res).arg("-o").arg(&obj);
    assert!(run.status().is_ok_and(|s| s.success()), "{tool} failed");
    println!("cargo:rustc-link-arg-bins={}", obj.display());
    println!("cargo:rustc-link-arg-bins=-Wl,--stack,{STACK}");
}

/// A .res file: one entry after the other, each with its kind and number.
fn resources(version: &str) -> Vec<u8> {
    const KIND_ICON: u16 = 3;
    const KIND_ICONS: u16 = 14;
    const KIND_VERSION: u16 = 16;
    const KIND_MANIFEST: u16 = 24;
    let mut out = vec![];
    entry(&mut out, 0, 0, &[]);
    // An .ico file is a list and then the pictures. In a program each picture is an
    // entry of its own, and the list has its number instead of its place.
    let ico = std::fs::read(ICON).unwrap();
    let word = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]);
    let long = |at: usize| (u32::from(word(at)) | u32::from(word(at + 2)) << 16) as usize;
    let mut list = ico[..6].to_vec();
    for i in 0..word(4) {
        let at = 6 + 16 * usize::from(i);
        entry(&mut out, KIND_ICON, i + 1, &ico[long(at + 12)..][..long(at + 8)]);
        list.extend(&ico[at..at + 12]);
        list.extend((i + 1).to_le_bytes());
    }
    entry(&mut out, KIND_ICONS, 1, &list);
    entry(&mut out, KIND_VERSION, 1, &details(version));
    entry(&mut out, KIND_MANIFEST, 1, &std::fs::read(MANIFEST).unwrap());
    out
}

fn entry(out: &mut Vec<u8>, kind: u16, number: u16, data: &[u8]) {
    const ENGLISH: u16 = 0x409;
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for n in [0xffff, kind, 0xffff, number, 0, 0, 0x30, if kind == 0 { 0 } else { ENGLISH }, 0, 0, 0, 0] {
        out.extend(n.to_le_bytes());
    }
    out.extend(data);
    out.resize(out.len().next_multiple_of(4), 0);
}

/// What Explorer shows under "Details".
fn details(version: &str) -> Vec<u8> {
    let mut v: Vec<u16> = version.split(['.', '-', '+']).filter_map(|n| n.parse().ok()).collect();
    v.resize(4, 0);
    let (high, low) = (u32::from(v[0]) << 16 | u32::from(v[1]), u32::from(v[2]) << 16 | u32::from(v[3]));
    // VS_FIXEDFILEINFO: a program for Windows NT.
    let fixed = [0xfeef_04bd, 0x1_0000, high, low, high, low, 0x3f, 0, 0x4_0004, 1, 0, 0, 0];
    let fixed: Vec<u8> = fixed.iter().flat_map(|n: &u32| n.to_le_bytes()).collect();
    let texts = [
        // Notifications and the task manager show this one.
        ("FileDescription", "nyxr"),
        ("ProductName", "nyxr"),
        ("InternalName", "nyxr"),
        ("OriginalFilename", "nyxr.exe"),
        ("LegalCopyright", "AGPL-3.0-or-later"),
        ("FileVersion", version),
        ("ProductVersion", version),
    ];
    let texts = texts.map(|(k, t)| {
        let t: Vec<u8> = t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
        block(k, true, &t, &[])
    });
    // American English in UTF-16.
    let strings = block("StringFileInfo", true, &[], &[block("040904b0", true, &[], &texts)]);
    let how = block("Translation", false, &[0x09, 0x04, 0xb0, 0x04], &[]);
    block("VS_VERSION_INFO", false, &fixed, &[strings, block("VarFileInfo", true, &[], &[how])])
}

/// A part of the version details, with parts inside.
fn block(name: &str, text: bool, value: &[u8], parts: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0; 2];
    b.extend((if text { value.len() / 2 } else { value.len() } as u16).to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(name.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    b.resize(b.len().next_multiple_of(4), 0);
    b.extend(value);
    for p in parts {
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(p);
    }
    let n = b.len() as u16;
    b[..2].copy_from_slice(&n.to_le_bytes());
    b
}
