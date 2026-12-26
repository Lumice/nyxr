//! Per-user desktop settings only.

use super::wide;
use std::io;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::*;

fn check(code: u32) -> io::Result<()> {
    if code == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code as i32))
    }
}

pub fn write(path: &str, name: &str, value: Option<&str>) -> io::Result<()> {
    let (path, name) = (wide(path), wide(name));
    let mut key = null_mut();
    // SAFETY: strings are NUL-terminated, the value size includes the
    // terminator and only a handle opened here is closed.
    unsafe {
        let code = if let Some(value) = value {
            check(RegCreateKeyExW(
                HKEY_CURRENT_USER,
                path.as_ptr(),
                0,
                null(),
                0,
                KEY_SET_VALUE,
                null(),
                &mut key,
                null_mut(),
            ))?;
            let text = wide(value);
            RegSetValueExW(key, name.as_ptr(), 0, REG_SZ, text.as_ptr().cast(), (text.len() * 2) as u32)
        } else {
            let status = RegOpenKeyExW(HKEY_CURRENT_USER, path.as_ptr(), 0, KEY_SET_VALUE, &mut key);
            if status == ERROR_FILE_NOT_FOUND {
                return Ok(());
            }
            check(status)?;
            RegDeleteValueW(key, name.as_ptr())
        };
        RegCloseKey(key);
        if value.is_none() && code == ERROR_FILE_NOT_FOUND {
            return Ok(());
        }
        check(code)
    }
}

/// Only generated Run entries fit here, including the terminating NUL.
pub fn read(path: &str, name: &str) -> Option<String> {
    let mut text = [0u16; 260];
    let mut size = size_of_val(&text) as u32;
    // SAFETY: RegGetValueW checks the type and receives the buffer size in bytes.
    unsafe {
        check(RegGetValueW(
            HKEY_CURRENT_USER,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null_mut(),
            text.as_mut_ptr().cast(),
            &mut size,
        ))
        .ok()?;
    }
    String::from_utf16(text[..size as usize / 2].strip_suffix(&[0])?).ok()
}
