use super::{Command, Ev, State, Tx};
use crate::os::wide;
use std::cell::{Cell, RefCell};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::ptr::{null, null_mut};
use std::rc::Rc;
use std::sync::Arc;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLICK: u32 = WM_APP + 12;

// TaskbarCreated announces a restart, but Explorer may exit without one.
// Wake the event loop on process exit even if the hidden app is asleep.
struct Shell {
    process: OwnedHandle,
    wait: PTP_WAIT,
    _tx: Arc<Tx>,
}

impl Shell {
    fn watch(tx: &Tx) -> Option<Self> {
        // SAFETY: ask only for a waitable handle to the shell process.
        unsafe {
            let mut pid = 0;
            if GetWindowThreadProcessId(GetShellWindow(), &mut pid) == 0 {
                return None;
            }
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if handle.is_null() {
                return None;
            }
            Self::new(OwnedHandle::from_raw_handle(handle), tx)
        }
    }

    fn new(process: OwnedHandle, tx: &Tx) -> Option<Self> {
        unsafe extern "system" fn gone(_: PTP_CALLBACK_INSTANCE, data: *mut std::ffi::c_void, _: PTP_WAIT, _: u32) {
            // SAFETY: Drop waits for this callback before releasing the sender.
            let tx = &*data.cast::<Tx>();
            tx(Ev::Tray(Command::Changed));
        }
        let sender = Arc::new(tx.clone());
        // SAFETY: both the sender and process live until the wait is drained.
        unsafe {
            let wait = CreateThreadpoolWait(Some(gone), Arc::as_ptr(&sender).cast_mut().cast(), null());
            if wait == 0 {
                return None;
            }
            SetThreadpoolWait(wait, process.as_raw_handle(), null());
            Some(Self { process, wait, _tx: sender })
        }
    }

    fn alive(&self) -> bool {
        // SAFETY: a zero timeout never blocks the window thread.
        unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) == windows_sys::Win32::Foundation::WAIT_TIMEOUT }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        // SAFETY: disarm before cancelling queued callbacks. The worker
        // only posts an event and never waits on the window thread.
        unsafe {
            SetThreadpoolWait(self.wait, null_mut(), null());
            WaitForThreadpoolWaitCallbacks(self.wait, 1);
            CloseThreadpoolWait(self.wait);
        }
    }
}

struct Context {
    tx: Tx,
    state: Cell<State>,
    restart: u32,
    shell: RefCell<Option<Shell>>,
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
    fn install(&self, window: HWND, operation: u32, icon: bool) -> bool {
        let state = self.state.get();
        let mut n = data(window);
        n.uFlags = NIF_MESSAGE | NIF_TIP;
        n.uCallbackMessage = CLICK;
        let tip = wide(state.tooltip());
        n.szTip[..tip.len()].copy_from_slice(&tip);
        if !icon {
            // SAFETY: the shell copies the data during the call.
            return unsafe { Shell_NotifyIconW(operation, &n) != 0 };
        }
        // The size it is shown at, or Windows makes it smaller and blurs it.
        // SAFETY: takes a number and gives one.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.clamp(16, 64);
        let Some(pixels) = super::pixels(state, size as u32) else { return false };
        // Rows of the mask end on a whole word.
        let mask = vec![0; (size as usize).div_ceil(16) * 2 * size as usize];
        n.uFlags |= NIF_ICON;
        // SAFETY: one 32-bit pixel per point and a 1-bit mask. The shell
        // copies the icon, so the original can go after the call.
        unsafe {
            n.hIcon = CreateIcon(null_mut(), size, size, 1, 32, mask.as_ptr(), pixels.as_ptr().cast());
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
        let shell = Shell::watch(&ctx.tx);
        let watched = shell.is_some();
        ctx.shell.replace(shell);
        ctx.set_ready(watched && ctx.install(w, NIM_ADD, true));
        return 0;
    }
    if m == CLICK {
        let state = ctx.state.get();
        match lp as u32 {
            WM_LBUTTONUP => State::click(1, &ctx.tx),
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
                State::click(id, &ctx.tx);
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
        let shell = RefCell::new(Some(Shell::watch(&tx)?));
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
            let context = Rc::new(Context { tx, state: Cell::new(state), restart, shell, ready: Cell::new(true) });
            let item = Self { window, context };
            SetWindowLongPtrW(window, GWLP_USERDATA, Rc::as_ptr(&item.context) as isize);
            if SetWindowLongPtrW(window, GWLP_WNDPROC, hear as *const () as isize) == 0
                || !item.context.install(window, NIM_ADD, true)
            {
                return None;
            }
            Some(item)
        }
    }

    pub fn ready(&self) -> bool {
        if !self.context.ready.get() || !self.context.shell.borrow().as_ref().is_some_and(Shell::alive) {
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
        let icon = s.icon_changed(old);
        if icon || old.tooltip() != s.tooltip() {
            self.context.set_ready(
                self.context.install(self.window, NIM_MODIFY, icon) || self.context.install(self.window, NIM_ADD, true),
            );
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

#[test]
fn shell_exit_wakes_the_window_without_a_restart() {
    use std::sync::mpsc;
    let (send, events) = mpsc::channel();
    let tx: Tx = Arc::new(move |e| drop(send.send(e)));
    // A manual-reset event behaves like an exited process once signalled.
    unsafe {
        let handle = CreateEventW(null(), 1, 0, null());
        assert!(!handle.is_null());
        let shell = Shell::new(OwnedHandle::from_raw_handle(handle), &tx).unwrap();
        assert!(shell.alive());
        assert_ne!(SetEvent(handle), 0);
        assert!(matches!(events.recv_timeout(std::time::Duration::from_secs(3)), Ok(Ev::Tray(Command::Changed))));
        assert!(!shell.alive());
    }
}
