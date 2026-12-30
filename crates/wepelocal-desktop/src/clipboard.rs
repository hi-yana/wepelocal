use std::{
    fs::File,
    io::{self, Read},
    path::Path,
    ptr::{null, null_mut},
};
use wepelocal_core::{model::Site, runtime::RuntimeStore};
use windows_sys::Win32::{
    Foundation::{GlobalFree, HWND},
    System::{
        DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
        Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
    },
    UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE},
};
use zeroize::Zeroizing;

pub fn copy_password(root: &Path, site: &Site) -> io::Result<()> {
    let folder = site.folder(root).map_err(io::Error::other)?;
    site.verify_folder(&folder).map_err(io::Error::other)?;
    let path = folder.join("wp-config.php");
    RuntimeStore::verify_location(&path).map_err(io::Error::other)?;
    let mut config = Zeroizing::new(String::new());
    File::open(&path)?
        .take(64 * 1024)
        .read_to_string(&mut config)?;
    let value = config
        .lines()
        .find_map(|line| {
            line.strip_prefix("define('DB_PASSWORD', '")
                .and_then(|s| s.strip_suffix("');"))
        })
        .filter(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| {
            io::Error::other("The saved configuration has no WepeLocal database password.")
        })?;
    let value: Zeroizing<Vec<u16>> = Zeroizing::new(value.encode_utf16().chain([0]).collect());
    let class = [83, 84, 65, 84, 73, 67, 0];
    // SAFETY: STATIC is a built-in class. The message-only owner lives on this worker.
    let owner = unsafe {
        CreateWindowExW(
            0,
            class.as_ptr(),
            null(),
            0,
            0,
            0,
            0,
            0,
            HWND_MESSAGE,
            null_mut(),
            null_mut(),
            null(),
        )
    };
    if owner.is_null() {
        return Err(io::Error::last_os_error());
    }
    struct Owner(HWND);
    impl Drop for Owner {
        fn drop(&mut self) {
            unsafe {
                DestroyWindow(self.0);
            }
        }
    }
    let owner = Owner(owner);
    // SAFETY: A live HWND on this thread owns the clipboard until the guard closes it.
    if unsafe { OpenClipboard(owner.0) } == 0 {
        return Err(io::Error::other("Clipboard is busy. Try again."));
    }
    struct Clipboard;
    impl Drop for Clipboard {
        fn drop(&mut self) {
            unsafe {
                CloseClipboard();
            }
        }
    }
    let _clipboard = Clipboard;
    // SAFETY: Allocate exactly enough movable memory for the UTF-16 text, then hand it to Windows.
    unsafe {
        let memory = GlobalAlloc(GMEM_MOVEABLE, value.len() * size_of::<u16>());
        if memory.is_null() {
            return Err(io::Error::last_os_error());
        }
        let buffer = GlobalLock(memory).cast::<u16>();
        if buffer.is_null() {
            GlobalFree(memory);
            return Err(io::Error::last_os_error());
        }
        std::ptr::copy_nonoverlapping(value.as_ptr(), buffer, value.len());
        GlobalUnlock(memory);
        const CF_UNICODETEXT: u32 = 13;
        if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT, memory).is_null() {
            let locked = GlobalLock(memory).cast::<u16>();
            if !locked.is_null() {
                std::ptr::write_bytes(locked, 0, value.len());
                GlobalUnlock(memory);
            }
            GlobalFree(memory);
            return Err(io::Error::other("Windows could not copy to the clipboard."));
        }
    }
    Ok(())
}
