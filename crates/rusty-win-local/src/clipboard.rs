use std::ptr::null_mut;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{bail, Result};
use windows_sys::Win32::Foundation::{GetLastError, GlobalFree, HGLOBAL};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};

use crate::util::now_ms;

pub(crate) const COPY_TIMEOUT_MS: u64 = 1_500;

const CLIPBOARD_RETRY_MS: u64 = 10;
const CF_UNICODETEXT: u32 = 13;

pub(crate) fn read_clipboard_unicode_text() -> Result<Option<String>> {
    let _guard = ClipboardGuard::open()?;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return Ok(None);
        }

        let handle = GetClipboardData(CF_UNICODETEXT);
        if handle.is_null() {
            bail!(
                "GetClipboardData(CF_UNICODETEXT) failed: {}",
                GetLastError()
            );
        }

        let size_bytes = GlobalSize(handle as HGLOBAL);
        let ptr = GlobalLock(handle as HGLOBAL) as *const u16;
        if ptr.is_null() {
            bail!("GlobalLock clipboard text failed: {}", GetLastError());
        }

        let max_units = size_bytes / std::mem::size_of::<u16>();
        let slice = std::slice::from_raw_parts(ptr, max_units);
        let len = slice
            .iter()
            .position(|unit| *unit == 0)
            .unwrap_or(max_units);
        let text = String::from_utf16_lossy(&slice[..len]);
        GlobalUnlock(handle as HGLOBAL);
        Ok(Some(text))
    }
}

pub(crate) fn set_clipboard_unicode_text(text: &str) -> Result<()> {
    let mut utf16: Vec<u16> = text.encode_utf16().collect();
    utf16.push(0);
    let bytes = utf16.len() * std::mem::size_of::<u16>();

    let _guard = ClipboardGuard::open()?;
    unsafe {
        if EmptyClipboard() == 0 {
            bail!("EmptyClipboard failed: {}", GetLastError());
        }

        let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
        if hmem.is_null() {
            bail!("GlobalAlloc clipboard text failed: {}", GetLastError());
        }

        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            GlobalFree(hmem);
            bail!("GlobalLock new clipboard text failed: {}", GetLastError());
        }

        std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
        GlobalUnlock(hmem);

        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            GlobalFree(hmem);
            bail!(
                "SetClipboardData(CF_UNICODETEXT) failed: {}",
                GetLastError()
            );
        }
    }

    Ok(())
}

pub(crate) fn clear_clipboard() -> Result<()> {
    let _guard = ClipboardGuard::open()?;
    unsafe {
        if EmptyClipboard() == 0 {
            bail!("EmptyClipboard failed: {}", GetLastError());
        }
    }
    Ok(())
}

pub(crate) fn wait_clipboard_text(timeout_ms: u64) -> Result<Option<String>> {
    let deadline = now_ms().saturating_add(timeout_ms as u128);

    while now_ms() <= deadline {
        if let Some(text) = read_clipboard_unicode_text()? {
            return Ok(Some(text));
        }
        sleep(Duration::from_millis(CLIPBOARD_RETRY_MS));
    }

    Ok(None)
}

pub(crate) fn restore_clipboard_text(saved_text: Option<String>) -> Result<()> {
    match saved_text {
        Some(text) => set_clipboard_unicode_text(&text),
        None => clear_clipboard(),
    }
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self> {
        let deadline = now_ms().saturating_add(500);
        loop {
            if unsafe { OpenClipboard(null_mut()) } != 0 {
                return Ok(Self);
            }

            if now_ms() > deadline {
                bail!("OpenClipboard failed: {}", unsafe { GetLastError() });
            }

            sleep(Duration::from_millis(CLIPBOARD_RETRY_MS));
        }
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
