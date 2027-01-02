use super::*;
use crate::os::Wake;
use std::time::{Duration, Instant};

const CAMERA: Text = c"org.freedesktop.portal.Camera".as_ptr();
const BACKGROUND: Text = c"org.freedesktop.portal.Background".as_ptr();
const CAMERA_FAILED: &str = "Couldn't reach the desktop's Camera portal.";
const DBUS: &CStr = c"org.freedesktop.DBus";
const DBUS_PATH: &CStr = c"/org/freedesktop/DBus";
const CAMERA_DENIED: &str = "Camera access was denied. Allow nyxr to use the camera in your system settings.";
const BACKGROUND_FAILED: &str = "Couldn't change login or background settings through the desktop portal.";

const BACKGROUND_TIMEOUT: &str = "The desktop took too long to answer the login or background request.";

enum ResponseWait<'a> {
    Cancel(&'a Wake),
    Until(Instant),
}

pub struct Background {
    pub autostart: bool,
    pub allowed: bool,
    pub notice: Option<&'static str>,
}

pub(in crate::os::capture) fn camera_present() -> Res<bool> {
    let p = Portal::open()?;
    let mut reply = Message(null_mut(), p.release);
    let mut present = 0i32;
    // SAFETY: Properties.Get takes two strings and returns a variant. A D-Bus
    // boolean is read as a C int.
    unsafe {
        if (p.call)(
            p.bus,
            DESKTOP,
            PATH,
            c"org.freedesktop.DBus.Properties".as_ptr(),
            c"Get".as_ptr(),
            null_mut(),
            &mut reply.0,
            c"ss".as_ptr(),
            CAMERA,
            c"IsCameraPresent".as_ptr(),
        ) < 0
            || (p.read)(reply.0, c"v".as_ptr(), c"b".as_ptr(), &mut present) <= 0
        {
            return Err(CAMERA_FAILED.into());
        }
    }
    Ok(present != 0)
}

pub(in crate::os::capture) fn allow_camera(end: &Wake) -> Res<bool> {
    let p = watch_portal(CAMERA_FAILED)?;
    let mut reply = Message(null_mut(), p.release);
    // SAFETY: AccessCamera takes a dictionary and returns a request path.
    // sd-bus takes each array length before the entries.
    unsafe {
        if (p.call)(
            p.bus,
            DESKTOP,
            PATH,
            CAMERA,
            c"AccessCamera".as_ptr(),
            null_mut(),
            &mut reply.0,
            c"a{sv}".as_ptr(),
            1u32,
            c"handle_token".as_ptr(),
            c"s".as_ptr(),
            c"nyxr_camera".as_ptr(),
        ) < 0
        {
            return Err(CAMERA_FAILED.into());
        }
    }
    match p.response(&reply, ResponseWait::Cancel(end), CAMERA_FAILED)? {
        None => Ok(false),
        Some((0, _)) => Ok(true),
        Some((1, _)) => Err(CAMERA_DENIED.into()),
        Some(_) => Err("The desktop couldn't grant access to the camera.".into()),
    }
}

pub(in crate::os::capture) fn camera_remote() -> Res<OwnedFd> {
    let p = Portal::open()?;
    let mut reply = Message(null_mut(), p.release);
    // SAFETY: the empty dictionary follows the method signature. The fd
    // belongs to the reply, so duplicate it before dropping the reply.
    unsafe {
        let n = (p.call)(
            p.bus,
            DESKTOP,
            PATH,
            CAMERA,
            c"OpenPipeWireRemote".as_ptr(),
            null_mut(),
            &mut reply.0,
            c"a{sv}".as_ptr(),
            0u32,
        );
        let mut fd = -1;
        if n < 0 || (p.read)(reply.0, c"h".as_ptr(), &mut fd) <= 0 || fd < 0 {
            return Err(
                "Couldn't open the camera through the desktop portal. Check its camera permission and PipeWire.".into(),
            );
        }
        BorrowedFd::borrow_raw(fd).try_clone_to_owned().map_err(|e| e.to_string())
    }
}

pub(crate) fn background(autostart: bool, reason: &CStr) -> Res<Background> {
    background_until(autostart, reason, Instant::now() + Duration::from_secs(120))
}

fn background_until(autostart: bool, reason: &CStr, deadline: Instant) -> Res<Background> {
    let p = watch_portal(BACKGROUND_FAILED)?;
    let mut reply = Message(null_mut(), p.release);
    // SAFETY: RequestBackground takes a window string and a dictionary.
    // Each array length is followed by its entries and b takes a C int.
    // The portal wraps the in-sandbox command in flatpak run.
    unsafe {
        if (p.call)(
            p.bus,
            DESKTOP,
            PATH,
            BACKGROUND,
            c"RequestBackground".as_ptr(),
            null_mut(),
            &mut reply.0,
            c"sa{sv}".as_ptr(),
            c"".as_ptr(),
            4u32,
            c"handle_token".as_ptr(),
            c"s".as_ptr(),
            c"nyxr_background".as_ptr(),
            c"reason".as_ptr(),
            c"s".as_ptr(),
            reason.as_ptr(),
            c"autostart".as_ptr(),
            c"b".as_ptr(),
            i32::from(autostart),
            c"commandline".as_ptr(),
            c"as".as_ptr(),
            2u32,
            c"nyxr".as_ptr(),
            c"--login".as_ptr(),
        ) < 0
        {
            return Err(BACKGROUND_FAILED.into());
        }
    }
    let (code, answer) =
        p.response(&reply, ResponseWait::Until(deadline), BACKGROUND_FAILED)?.ok_or(BACKGROUND_FAILED)?;
    let notice = match code {
        0 => None,
        1 => Some("The desktop refused the request for login or background access."),
        _ => Some(BACKGROUND_FAILED),
    };
    let failed = notice.unwrap_or(BACKGROUND_FAILED);
    Ok(Background {
        autostart: p.boolean(&answer, c"autostart").ok_or(failed)?,
        allowed: p.boolean(&answer, c"background").ok_or(failed)?,
        notice,
    })
}

fn watch_portal(failed: &str) -> Res<Portal> {
    let p = Portal::open()?;
    // SAFETY: AddMatch takes a single string. A closed bus drops the match.
    unsafe {
        let rule = c"type='signal',sender='org.freedesktop.DBus',interface='org.freedesktop.DBus',member='NameOwnerChanged',arg0='org.freedesktop.portal.Desktop'";
        if (p.call)(
            p.bus,
            DBUS.as_ptr(),
            DBUS_PATH.as_ptr(),
            DBUS.as_ptr(),
            c"AddMatch".as_ptr(),
            null_mut(),
            null_mut(),
            c"s".as_ptr(),
            rule.as_ptr(),
        ) < 0
        {
            return Err(failed.into());
        }
    }
    Ok(p)
}

impl Portal {
    fn response(&self, reply: &Message, wait: ResponseWait<'_>, failed: &str) -> Res<Option<(u32, Message)>> {
        // SAFETY: the reply owns the path and sender. Only a response from the
        // same sender and request path can complete the request. The portal
        // sends Response directly to this private bus, even before we wait.
        unsafe {
            let mut path: Text = null();
            let sender = (self.sender)(reply.0);
            if (self.read)(reply.0, c"o".as_ptr(), &mut path) <= 0 || path.is_null() || sender.is_null() {
                return Err(failed.into());
            }
            let fd = (self.fd)(self.bus);
            if fd < 0 {
                return Err(failed.into());
            }
            loop {
                while let Some(m) = self.next().map_err(|_| failed.to_string())? {
                    let from = (self.sender)(m.0);
                    if from.is_null() {
                        continue;
                    }
                    let from = CStr::from_ptr(from);
                    if from == CStr::from_ptr(sender)
                        && self.matches(&m, CStr::from_ptr(path), c"org.freedesktop.portal.Request", c"Response")
                    {
                        let mut code = 0u32;
                        if (self.read)(m.0, c"u".as_ptr(), &mut code) <= 0 {
                            return Err(failed.into());
                        }
                        return Ok(Some((code, m)));
                    }
                    if from == DBUS && self.matches(&m, DBUS_PATH, DBUS, c"NameOwnerChanged") {
                        let (mut name, mut old, mut new): (Text, Text, Text) = (null(), null(), null());
                        if (self.read)(m.0, c"sss".as_ptr(), &mut name, &mut old, &mut new) > 0
                            && CStr::from_ptr(name) == c"org.freedesktop.portal.Desktop"
                            && CStr::from_ptr(old) == CStr::from_ptr(sender)
                        {
                            return Err(failed.into());
                        }
                    }
                }
                match wait {
                    ResponseWait::Cancel(end) => {
                        if !super::super::wait(fd, end, None).map_err(|_| failed.to_string())? {
                            return Ok(None);
                        }
                    }
                    ResponseWait::Until(at) => {
                        let left = at.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Err(BACKGROUND_TIMEOUT.into());
                        }
                        if (self.wait)(self.bus, left.as_nanos().div_ceil(1000) as u64) < 0 {
                            return Err(failed.into());
                        }
                    }
                }
            }
        }
    }

    fn boolean(&self, m: &Message, key: &CStr) -> Option<bool> {
        // SAFETY: rewind to the response code before looking for each key.
        // field checks the dictionary signature and read checks the variant.
        unsafe {
            if (self.rewind)(m.0, 1) < 0 || (self.skip)(m.0, c"u".as_ptr()) <= 0 {
                return None;
            }
            self.field(m, key).ok()?;
            let mut value = 0i32;
            ((self.read)(m.0, c"v".as_ptr(), c"b".as_ptr(), &mut value) > 0).then_some(value != 0)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "needs dbus-run-session, python3-dbus and python3-gi"]
    fn flatpak_portal_answers() {
        use std::io::Read;
        if std::env::var_os("NYXR_TEST_PORTALS").is_none() {
            let status = std::process::Command::new("/usr/bin/python3")
                .arg("tests/portals.py")
                .arg(std::env::current_exe().unwrap())
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }

        assert!(!camera_present().unwrap());
        assert!(camera_present().unwrap());
        let (keep, end) = Wake::pair().unwrap();
        assert_eq!(allow_camera(&end).unwrap_err(), CAMERA_DENIED);
        assert!(allow_camera(&end).unwrap());
        let mut bytes = vec![];
        std::fs::File::from(camera_remote().unwrap()).read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.as_slice(), b"camera");
        keep.ring();
        assert!(!allow_camera(&end).unwrap());
        let granted = background(true, c"Start nyxr when I sign in.").unwrap();
        assert!(granted.autostart && granted.allowed);
        let refused = background(true, c"Start nyxr when I sign in.").unwrap();
        assert!(!refused.autostart && !refused.allowed && refused.notice.is_some());
        let disabled = background(false, c"Change login startup.").unwrap();
        assert!(!disabled.autostart && disabled.allowed);
        let reason = c"Change login startup.";
        let deadline = Instant::now() + Duration::from_millis(250);
        assert!(matches!(background_until(true, reason, deadline), Err(e) if e == BACKGROUND_TIMEOUT));
    }
}
