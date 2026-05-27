use windows_sys::Win32::Foundation::{CloseHandle, HWND, MAX_PATH};
use windows_sys::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetGUIThreadInfo, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, GUITHREADINFO,
};

use crate::config::process_is_target;
use crate::types::{ActiveWindow, LayoutSnapshot};

pub(crate) unsafe fn active_window() -> ActiveWindow {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_null() {
        return ActiveWindow {
            hwnd: hwnd as usize,
            focus_hwnd: 0,
            focus_class: String::new(),
            thread_id: 0,
            pid: 0,
            process: "none".to_string(),
            title: String::new(),
            is_target: false,
            layout: LayoutSnapshot::default(),
        };
    }

    let mut pid = 0u32;
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    let focus_hwnd = unsafe { focused_hwnd(thread_id) };
    let focus_class = unsafe { window_class(focus_hwnd) };
    let title = unsafe { window_title(hwnd) };
    let process_path = unsafe { process_path(pid) }.unwrap_or_else(|| format!("pid:{pid}"));
    let process = trim_path(&process_path);
    let is_target = process_is_target(&process);
    let layout = unsafe { keyboard_layout(thread_id) };

    ActiveWindow {
        hwnd: hwnd as usize,
        focus_hwnd: focus_hwnd as usize,
        focus_class,
        thread_id,
        pid,
        process,
        title,
        is_target,
        layout,
    }
}

unsafe fn focused_hwnd(thread_id: u32) -> HWND {
    if thread_id == 0 {
        return std::ptr::null_mut();
    }

    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetGUIThreadInfo(thread_id, &mut info) } == 0 {
        std::ptr::null_mut()
    } else {
        info.hwndFocus
    }
}

unsafe fn window_class(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return String::new();
    }

    let mut buf = vec![0u16; 256];
    let copied = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    if copied <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..copied as usize])
    }
}

unsafe fn keyboard_layout(thread_id: u32) -> LayoutSnapshot {
    let hkl = unsafe { GetKeyboardLayout(thread_id) };
    let hkl_value = hkl as usize;
    LayoutSnapshot {
        hkl: hkl_value,
        lang_id: (hkl_value & 0xFFFF) as u16,
    }
}

unsafe fn window_title(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }

    let mut buf = vec![0u16; len as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
    String::from_utf16_lossy(&buf[..copied as usize])
}

unsafe fn process_path(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }

    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return None;
    }

    let mut buf = vec![0u16; MAX_PATH as usize * 4];
    let mut size = buf.len() as u32;
    let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut size) };
    unsafe {
        CloseHandle(handle);
    }

    if ok == 0 || size == 0 {
        None
    } else {
        Some(String::from_utf16_lossy(&buf[..size as usize]))
    }
}

fn trim_path(path: &str) -> String {
    path.rsplit(['\\', '/']).next().unwrap_or(path).to_string()
}
