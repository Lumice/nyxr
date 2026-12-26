//! Just enough COM, the way Windows hands out its larger parts, to open files and
//! sound devices. An object is a pointer to a table of functions, so a function is
//! found by its place in that table. The places are fixed for all time and written
//! down in the headers named next to them.

use super::windows::{text, wide};
use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::null_mut;
use windows_sys::core::{GUID, HRESULT};
use windows_sys::Win32::System::Com::*;
use windows_sys::Win32::System::Threading::{GetCurrentProcessId, GetCurrentThreadId};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

type Res<T> = Result<T, HRESULT>;

/// This thread uses COM, until it is dropped.
pub struct Com(bool);

impl Com {
    /// For dialogs and everything else that has a window.
    pub fn start() -> Com {
        Com::with(COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE)
    }
    /// For sound.
    pub fn free() -> Com {
        Com::with(COINIT_MULTITHREADED)
    }
    fn with(how: i32) -> Com {
        // SAFETY: no preconditions. Undone by the same thread, as this holds no Send.
        Com(unsafe { CoInitializeEx(null_mut(), how as u32) } >= 0)
    }
}
impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: goes with a CoInitializeEx that worked.
            unsafe { CoUninitialize() };
        }
    }
}

/// An object, let go of when dropped. Never null.
pub struct Obj(*mut c_void);

impl Drop for Obj {
    fn drop(&mut self) {
        // SAFETY: place 2 of every object, Release.
        unsafe { self.at::<unsafe extern "system" fn(*mut c_void) -> u32>(2)(self.0) };
    }
}

impl Obj {
    pub fn make(class: &GUID, kind: &GUID) -> Res<Obj> {
        // SAFETY: valid ids and a valid place for the result.
        unsafe { Obj::got(|p| CoCreateInstance(class, null_mut(), CLSCTX_ALL, kind, p)) }
    }
    /// Takes an object that `f` puts into the place it is given.
    pub fn got(f: impl FnOnce(*mut *mut c_void) -> HRESULT) -> Res<Obj> {
        let mut p = null_mut();
        ok(f(&mut p))?;
        if p.is_null() {
            return Err(-1);
        }
        Ok(Obj(p))
    }
    pub fn ptr(&self) -> *mut c_void {
        self.0
    }
    /// The function at place `n`.
    ///
    /// # Safety
    /// `F` must be the type of that function, and gets `ptr()` first.
    pub unsafe fn at<F: Copy>(&self, n: usize) -> F {
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        let table = *self.0.cast::<*const *const c_void>();
        std::mem::transmute_copy(&*table.add(n))
    }
}

pub fn ok(r: HRESULT) -> Res<()> {
    if r < 0 {
        Err(r)
    } else {
        Ok(())
    }
}

/// Reads a text and frees it.
///
/// # Safety
/// `p` must be null or a text from COM that ends with zero.
pub unsafe fn taken(p: *mut u16) -> String {
    let s = text(p);
    CoTaskMemFree(p.cast());
    s
}

/// The window to put a dialog on: ours, if it is in front.
fn owner() -> *mut c_void {
    // SAFETY: no preconditions, and a valid place for the result.
    unsafe {
        let w = GetForegroundWindow();
        let mut pid = 0;
        let thread = GetWindowThreadProcessId(w, &mut pid);
        if pid == GetCurrentProcessId() && thread != GetCurrentThreadId() {
            w
        } else {
            null_mut()
        }
    }
}

type Get<T> = unsafe extern "system" fn(*mut c_void, *mut T) -> HRESULT;
type Set<T> = unsafe extern "system" fn(*mut c_void, T) -> HRESULT;
type With<A, T> = unsafe extern "system" fn(*mut c_void, A, *mut T) -> HRESULT;

const CANCELLED: HRESULT = 0x8007_04c7_u32 as HRESULT;

fn file_path(item: &Obj) -> Res<PathBuf> {
    const SIGDN_FILESYSPATH: i32 = 0x8005_8000_u32 as i32;
    let mut s = null_mut();
    // SAFETY: IShellItem::GetDisplayName returns a string to free.
    unsafe {
        ok(item.at::<With<i32, *mut u16>>(5)(item.ptr(), SIGDN_FILESYSPATH, &mut s))?;
        let path = native_path(s);
        CoTaskMemFree(s.cast());
        path
    }
}

// Shell paths are sequences of UTF-16 code units. A lossy conversion can
// change the destination after the dialog checked for an existing file.
// SAFETY: null or a terminated path owned by the caller.
unsafe fn native_path(s: *const u16) -> Res<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    if s.is_null() || *s == 0 {
        return Err(windows_sys::Win32::Foundation::E_FAIL);
    }
    let n = (0..).take_while(|i| *s.add(*i) != 0).count();
    Ok(std::ffi::OsString::from_wide(std::slice::from_raw_parts(s, n)).into())
}

#[test]
fn shell_paths_round_trip_even_with_an_unpaired_surrogate() {
    let name = [65, 0xd800, 66, 0];
    // SAFETY: the name ends in a NUL and lives through the copy.
    assert_eq!(wide(unsafe { native_path(name.as_ptr()) }.unwrap()), name);
}

// FOS_OVERWRITEPROMPT, FOS_NOCHANGEDIR, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST.
const SAVE: u32 = 0x2 | 0x8 | 0x40 | 0x800;

fn save_dialog(name: &str) -> Res<Obj> {
    const DIALOG: GUID = GUID::from_u128(0xc0b4e2f3_ba21_4773_8dba_335ec946eb8b);
    const I_SAVE: GUID = GUID::from_u128(0x84bccd23_5fde_4cdb_aea4_af64b83d78ab);
    let d = Obj::make(&DIALOG, &I_SAVE)?;
    // SAFETY: IFileDialog::GetOptions, SetOptions and SetFileName in shobjidl_core.h.
    unsafe {
        let mut now = 0;
        ok(d.at::<Get<u32>>(10)(d.ptr(), &mut now))?;
        ok(d.at::<Set<u32>>(9)(d.ptr(), now | SAVE))?;
        ok(d.at::<Set<*const u16>>(15)(d.ptr(), wide(name).as_ptr()))?;
    }
    Ok(d)
}

pub fn save_as(name: &str) -> Result<Option<PathBuf>, String> {
    let _com = Com::start();
    // SAFETY: IFileDialog::Show and GetResult. The dialog owns no result on Cancel.
    let choose = || unsafe {
        let d = save_dialog(name)?;
        match d.at::<Set<*mut c_void>>(3)(d.ptr(), owner()) {
            CANCELLED => return Ok(None),
            r => ok(r)?,
        }
        let item = Obj::got(|p| d.at::<Get<*mut c_void>>(20)(d.ptr(), p))?;
        file_path(&item).map(Some)
    };
    choose().map_err(|e| format!("Windows couldn't choose where to save the file ({e:#x})."))
}

#[test]
fn save_dialog_asks_before_replacing_a_file() {
    let _com = Com::start();
    let d = save_dialog("Summer in Pärnu.png").unwrap();
    let mut options = 0;
    // SAFETY: GetOptions only. No window is shown.
    unsafe { ok(d.at::<Get<u32>>(10)(d.ptr(), &mut options)).unwrap() };
    assert_eq!(options & SAVE, SAVE);
}

/// Asks for files. None picked is not a mistake.
pub fn pick(many: bool) -> Result<Vec<PathBuf>, String> {
    let _com = Com::start();
    choose(many).map_err(|e| format!("Windows could not show its file dialog ({e:#x})."))
}

fn choose(many: bool) -> Res<Vec<PathBuf>> {
    const DIALOG: GUID = GUID::from_u128(0xdc1c5a9c_e88a_4dde_a5a1_60f82a20aef7);
    const I_OPEN: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);
    // FOS_NOCHANGEDIR, FOS_FORCEFILESYSTEM, FOS_FILEMUSTEXIST, FOS_ALLOWMULTISELECT
    const HOW: u32 = 0x8 | 0x40 | 0x1000;
    const MANY: u32 = 0x200;
    // SAFETY: IFileOpenDialog, IShellItemArray and IShellItem in shobjidl_core.h.
    unsafe {
        let d = Obj::make(&DIALOG, &I_OPEN)?;
        let mut now = 0u32;
        ok(d.at::<Get<u32>>(10)(d.ptr(), &mut now))?;
        ok(d.at::<Set<u32>>(9)(d.ptr(), now | HOW | if many { MANY } else { 0 }))?;
        match d.at::<Set<*mut c_void>>(3)(d.ptr(), owner()) {
            CANCELLED => return Ok(vec![]),
            r => ok(r)?,
        }
        let list = Obj::got(|p| d.at::<Get<*mut c_void>>(27)(d.ptr(), p))?;
        let mut n = 0u32;
        ok(list.at::<Get<u32>>(7)(list.ptr(), &mut n))?;
        let mut out = vec![];
        for i in 0..n {
            let item = Obj::got(|p| list.at::<With<u32, *mut c_void>>(8)(list.ptr(), i, p))?;
            if let Ok(path) = file_path(&item) {
                out.push(path);
            }
        }
        Ok(out)
    }
}

/// Optional system code. Keep the module alive until its last object is gone.
pub struct Dll(*mut c_void);

impl Dll {
    pub fn load(name: &str) -> Res<Self> {
        use windows_sys::Win32::System::LibraryLoader::{LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32};
        // SAFETY: a terminated name. Only look in the system directory.
        let module = unsafe { LoadLibraryExW(super::wide(name).as_ptr(), null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        if module.is_null() {
            Err(0x8007007e_u32 as i32)
        } else {
            Ok(Self(module))
        }
    }

    /// SAFETY: F is the signature from the SDK, used only while this DLL lives.
    pub unsafe fn function<F: Copy>(&self, name: &std::ffi::CStr) -> Res<F> {
        use windows_sys::Win32::System::LibraryLoader::GetProcAddress;
        let f = GetProcAddress(self.0, name.as_ptr().cast()).ok_or(0x8007007f_u32 as i32)?;
        const { assert!(size_of::<F>() == size_of::<usize>()) };
        Ok(std::mem::transmute_copy(&f))
    }
}
impl Drop for Dll {
    fn drop(&mut self) {
        // SAFETY: one reference from LoadLibraryExW.
        unsafe { windows_sys::Win32::Foundation::FreeLibrary(self.0) };
    }
}

impl Obj {
    /// SAFETY: null or a new reference returned by COM.
    pub unsafe fn take(p: *mut c_void) -> Option<Obj> {
        if p.is_null() {
            None
        } else {
            Some(Self(p))
        }
    }

    pub fn query(&self, id: &GUID) -> Res<Obj> {
        type Query = unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
        // SAFETY: all interfaces begin with IUnknown.
        unsafe { Obj::got(|out| self.at::<Query>(0)(self.ptr(), id, out)) }
    }
}
