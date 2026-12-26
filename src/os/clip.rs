//! The clipboard of Windows: text, pictures and files.

use super::windows::{wide, Hidden};
use crate::net::{Clip, Ev, Tx};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use std::time::Duration;
use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE};
use windows_sys::Win32::UI::Shell::DragQueryFileW;

const TEXT: u32 = 13;
const PICTURE: u32 = 8;
const FILES: u32 = 15;

/// The clipboard, ours until dropped.
struct Open {
    _win: Hidden,
}

impl Open {
    fn new() -> Option<Open> {
        let win = Hidden::new()?;
        for _ in 0..20 {
            // SAFETY: a window of this thread. Another program may have it open for a moment.
            if unsafe { OpenClipboard(win.0) } != 0 {
                return Some(Open { _win: win });
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }

    /// What is there in one format.
    fn get(&self, format: u32) -> Option<Vec<u8>> {
        // SAFETY: the clipboard is open, and what it hands out lives until it is closed.
        unsafe {
            let h = GetClipboardData(format);
            if h.is_null() {
                return None;
            }
            let p = GlobalLock(h);
            if p.is_null() {
                return None;
            }
            let v = std::slice::from_raw_parts(p.cast::<u8>(), GlobalSize(h)).to_vec();
            GlobalUnlock(h);
            Some(v)
        }
    }

    fn files(&self) -> Vec<PathBuf> {
        use std::os::windows::ffi::OsStringExt;
        // SAFETY: the clipboard is open, and each buffer has room for its text.
        unsafe {
            let h: *mut c_void = GetClipboardData(FILES);
            if h.is_null() {
                return vec![];
            }
            let all = 0..DragQueryFileW(h, u32::MAX, null_mut(), 0);
            all.map(|i| {
                let mut s = vec![0; DragQueryFileW(h, i, null_mut(), 0) as usize + 1];
                let n = DragQueryFileW(h, i, s.as_mut_ptr(), s.len() as u32);
                std::ffi::OsString::from_wide(&s[..n as usize]).into()
            })
            .collect()
        }
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        // SAFETY: opened by this thread.
        unsafe { CloseClipboard() };
    }
}

pub fn copy(s: &str) {
    let Some(_open) = Open::new() else { return };
    // Windows ends lines with both.
    let s = wide(s.replace("\r\n", "\n").replace('\n', "\r\n"));
    // SAFETY: the clipboard is ours, and the memory is big enough. It belongs to the
    // clipboard when that takes it, and is freed here when not.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, size_of_val(&s[..]));
        let p = GlobalLock(h);
        if p.is_null() {
            return;
        }
        p.cast::<u16>().copy_from_nonoverlapping(s.as_ptr(), s.len());
        GlobalUnlock(h);
        EmptyClipboard();
        if SetClipboardData(TEXT, h).is_null() {
            GlobalFree(h);
        }
    }
}

// File managers can offer both files and their names as plain text.
fn preferred(has: impl Fn(u32) -> bool) -> Option<u32> {
    [FILES, TEXT].into_iter().find(|f| has(*f))
}

fn bitmap(png: &[u8]) -> Option<Vec<u8>> {
    // CF_DIB has the same layout as BMP after the file header.
    let im = image::load_from_memory_with_format(png, image::ImageFormat::Png).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    im.write_to(&mut out, image::ImageFormat::Bmp).ok()?;
    Some(out.into_inner())
}

fn put_picture(_open: &Open, format: u32, bytes: &[u8]) -> bool {
    if format == 0 {
        return false;
    }
    // SAFETY: the clipboard is open. It owns this allocation only on success.
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if h.is_null() {
            return false;
        }
        let p = GlobalLock(h);
        if !p.is_null() {
            p.cast::<u8>().copy_from_nonoverlapping(bytes.as_ptr(), bytes.len());
            GlobalUnlock(h);
            if !SetClipboardData(format, h).is_null() {
                return true;
            }
        }
        GlobalFree(h);
        false
    }
}

pub fn copy_picture(png: Vec<u8>) -> Result<(), &'static str> {
    let bmp = bitmap(&png);
    let open = Open::new().ok_or("Another program is using the clipboard. Try again.")?;
    // SAFETY: the clipboard is open, and the format name is null-terminated.
    let format = unsafe {
        if EmptyClipboard() == 0 {
            return Err("Couldn't copy the picture. Try again.");
        }
        RegisterClipboardFormatW(wide("PNG").as_ptr())
    };
    let a = put_picture(&open, format, &png);
    let b = bmp.as_ref().is_some_and(|b| put_picture(&open, PICTURE, &b[14..]));
    (a || b).then_some(()).ok_or("Couldn't copy the picture. Try again.")
}

pub fn private_text() -> Option<zeroize::Zeroizing<String>> {
    use zeroize::Zeroizing;
    let bytes = Zeroizing::new(Open::new()?.get(TEXT)?);
    let units = bytes.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes(*b)).take_while(|c| *c != 0);
    let mut text = Zeroizing::new(String::with_capacity(1024));
    for c in char::decode_utf16(units) {
        let c = c.ok()?;
        if text.len() + c.len_utf8() > 1024 {
            return None;
        }
        text.push(c);
    }
    Some(text)
}

pub fn paste(tx: &Tx) {
    let Some(open) = Open::new() else {
        return tx(Ev::Failed("Another program is using the clipboard. Try again.".into()));
    };
    // SAFETY: asking for a format has no preconditions.
    let has = |f| unsafe { IsClipboardFormatAvailable(f) } != 0;
    match preferred(has) {
        Some(FILES) => {
            let files = open.files();
            // Reading them may take a while.
            drop(open);
            return crate::attach::read_files(&files, tx, crate::attach::attached);
        }
        Some(TEXT) => {
            if let Some(b) = open.get(TEXT) {
                tx(Ev::Clipboard(Clip::Text(said(&b))));
            }
            return;
        }
        _ => {}
    }
    // Browsers and drawing programs add the picture the way it is in a file.
    for (format, name) in [("PNG", "image.png"), ("JFIF", "image.jpg"), ("GIF", "image.gif")] {
        // SAFETY: a text that ends with zero.
        let f = unsafe { RegisterClipboardFormatW(wide(format).as_ptr()) };
        if has(f) {
            if let Some(data) = open.get(f) {
                return tx(Ev::Clipboard(Clip::File { name: name.into(), data }));
            }
        }
    }
    let Some(b) = has(PICTURE).then(|| open.get(PICTURE)).flatten() else { return };
    drop(open);
    match png(&b) {
        Some(data) => tx(Ev::Clipboard(Clip::File { name: "image.png".into(), data })),
        None => tx(Ev::Failed("nyxr can't read this picture. Save it to a file and attach that.".into())),
    }
}

/// The text in the clipboard's bytes, which go on after its end.
fn said(b: &[u8]) -> String {
    let v: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|c| *c != 0).collect();
    String::from_utf16_lossy(&v)
}

/// Packs a picture the way Windows keeps it, a BMP file without its first 14 bytes.
fn png(dib: &[u8]) -> Option<Vec<u8>> {
    let d = image::codecs::bmp::BmpDecoder::new_without_file_header(std::io::Cursor::new(dib)).ok()?;
    let im = image::DynamicImage::from_decoder(d).ok()?;
    let mut out = std::io::Cursor::new(Vec::new());
    im.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copied_files_come_before_their_names() {
        assert_eq!(preferred(|f| [TEXT, FILES, PICTURE].contains(&f)), Some(FILES));
        assert_eq!(preferred(|f| [TEXT, PICTURE].contains(&f)), Some(TEXT));
        assert_eq!(preferred(|f| f == PICTURE), None);
    }

    /// A picture of 2 by 2: red and green over blue and white.
    fn dib(bits: u16, masks: bool) -> Vec<u8> {
        let mut v = vec![];
        for n in [40u32, 2, 2, 1 | u32::from(bits) << 16, if masks { 3 } else { 0 }, 0, 0, 0, 0, 0] {
            v.extend(n.to_le_bytes());
        }
        if masks {
            for m in [0xff0000u32, 0xff00, 0xff] {
                v.extend(m.to_le_bytes());
            }
        }
        for row in [[[255u8, 0, 0], [255, 255, 255]], [[0, 0, 255], [0, 255, 0]]] {
            for px in row {
                v.extend(px);
                if bits == 32 {
                    v.push(0);
                }
            }
            v.resize(v.len().next_multiple_of(4), 0);
        }
        v
    }

    #[test]
    fn a_picture_from_the_clipboard_becomes_a_png() {
        for (bits, masks) in [(24, false), (32, false), (32, true)] {
            let p = png(&dib(bits, masks)).unwrap();
            let im = image::load_from_memory(&p).unwrap().into_rgba8();
            let px: Vec<[u8; 4]> = im.pixels().map(|p| p.0).collect();
            let want = [[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [255, 255, 255, 255]];
            assert_eq!(px, want, "{bits} bits, masks {masks}");
            let bmp = bitmap(&p).unwrap();
            let round_trip = png(&bmp[14..]).unwrap();
            assert_eq!(image::load_from_memory(&round_trip).unwrap().into_rgba8(), im);
        }
        assert!(png(b"no picture").is_none());
    }

    #[test]
    fn text_stops_at_its_end() {
        let b: Vec<u8> = wide("day 🌙\r\n").iter().chain(&[7, 7]).flat_map(|c| c.to_le_bytes()).collect();
        assert_eq!(said(&b), "day 🌙\r\n");
    }

    #[test]
    #[ignore = "changes the clipboard"]
    fn what_is_copied_can_be_pasted() {
        let (tx, rx) = std::sync::mpsc::channel();
        let tx = std::sync::Mutex::new(tx);
        copy("one\ntwo 🌙");
        paste(&(std::sync::Arc::new(move |e| drop(tx.lock().unwrap().send(e))) as Tx));
        let Ok(Ev::Clipboard(Clip::Text(t))) = rx.try_recv() else { panic!("no text") };
        assert_eq!(t, "one\r\ntwo 🌙");
    }
}
