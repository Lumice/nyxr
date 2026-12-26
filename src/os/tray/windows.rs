use super::{Command, Ev, State, Tx};
use crate::os::wide;
use std::cell::Cell;
use std::ptr::{null, null_mut};
use std::rc::Rc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLICK: u32 = WM_APP + 12;

struct Context {
    tx: Tx,
    state: Cell<State>,
    restart: u32,
    ready: Cell<bool>,
}

pub(super) struct Item {
    window: HWND,
    context: Rc<Context>,
}

fn data(window: HWND) -> NOTIFYICONDATAW {
    // SAFETY: all unused fields take zero or null.
    let mut n: NOTIFYICONDATAW = unsafe { std::mem::zeroed() };
    n.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    n.hWnd = window;
    n.uID = 1;
    n
}

impl Context {
    fn install(&self, window: HWND, operation: u32) -> bool {
        let state = self.state.get();
        let Some(pixels) = super::pixels(state) else { return false };
        let mut n = data(window);
        n.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        n.uCallbackMessage = CLICK;
        let tip = wide(if state.unread { "nyxr (unread)" } else { "nyxr" });
        n.szTip[..tip.len()].copy_from_slice(&tip);
        // SAFETY: one 32-bit pixel per point and a 1-bit mask. The shell
        // copies the icon, so the original can go after the call.
        unsafe {
            n.hIcon = CreateIcon(null_mut(), 32, 32, 1, 32, [0; 128].as_ptr(), pixels.as_ptr().cast());
            if n.hIcon.is_null() {
                return false;
            }
            let ok = Shell_NotifyIconW(operation, &n) != 0;
            DestroyIcon(n.hIcon);
            ok
        }
    }

    fn set_ready(&self, ready: bool) {
        if self.ready.replace(ready) != ready {
            (self.tx)(Ev::Tray(Command::Changed));
        }
    }
}

unsafe extern "system" fn hear(w: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let ptr = GetWindowLongPtrW(w, GWLP_USERDATA) as *const Context;
    if ptr.is_null() {
        return DefWindowProcW(w, m, wp, lp);
    }
    // SAFETY: Item holds one reference until the window stops dispatching.
    // Keep another across the nested event loop of the menu.
    Rc::increment_strong_count(ptr);
    let ctx = Rc::from_raw(ptr);
    if m == ctx.restart && m != 0 {
        ctx.set_ready(ctx.install(w, NIM_ADD));
        return 0;
    }
    if m == CLICK {
        let state = ctx.state.get();
        match lp as u32 {
            WM_LBUTTONUP => state.click(1, &ctx.tx),
            WM_RBUTTONUP => {
                let menu = CreatePopupMenu();
                if menu.is_null() {
                    return 0;
                }
                for (id, name) in state.menu() {
                    AppendMenuW(menu, MF_STRING, id as usize, wide(name).as_ptr());
                }
                let mut p = POINT::default();
                GetCursorPos(&mut p);
                SetForegroundWindow(w);
                let id = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, p.x, p.y, 0, w, null());
                DestroyMenu(menu);
                PostMessageW(w, WM_NULL, 0, 0);
                state.click(id, &ctx.tx);
            }
            _ => {}
        }
        return 0;
    }
    if m == WM_CLOSE {
        return 0;
    }
    DefWindowProcW(w, m, wp, lp)
}

impl Item {
    pub fn new(state: State, tx: Tx) -> Option<Self> {
        // SAFETY: this unshown top-level window receives TaskbarCreated
        // broadcasts, which a message-only window would miss.
        unsafe {
            let window = CreateWindowExW(
                WS_EX_TOOLWINDOW,
                wide("STATIC").as_ptr(),
                null(),
                WS_POPUP,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                null_mut(),
                null(),
            );
            if window.is_null() {
                return None;
            }
            let restart = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            let context = Rc::new(Context { tx, state: Cell::new(state), restart, ready: Cell::new(true) });
            let item = Self { window, context };
            SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&item.context) as isize);
            if SetWindowLongPtrW(window, GWLP_WNDPROC, hear as *const () as isize) == 0
                || !item.context.install(window, NIM_ADD)
            {
                return None;
            }
            Some(item)
        }
    }

    pub fn ready(&self) -> bool {
        if !self.context.ready.get() {
            return false;
        }
        // The shell can be gone before its restart broadcast arrives.
        let id = NOTIFYICONIDENTIFIER {
            cbSize: size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.window,
            uID: 1,
            ..Default::default()
        };
        // SAFETY: the live identifier and writable rectangle cover the call.
        unsafe { Shell_NotifyIconGetRect(&id, &mut RECT::default()) >= 0 }
    }

    pub fn update(&self, s: State) {
        let old = self.context.state.replace(s);
        if (old.unread, old.color) != (s.unread, s.color) {
            self.context
                .set_ready(self.context.install(self.window, NIM_MODIFY) || self.context.install(self.window, NIM_ADD));
        }
    }
}

impl Drop for Item {
    fn drop(&mut self) {
        // SAFETY: removes only our own registration and window.
        unsafe {
            SetWindowLongPtrW(self.window, GWLP_USERDATA, 0);
            Shell_NotifyIconW(NIM_DELETE, &data(self.window));
            DestroyWindow(self.window);
        }
    }
}
