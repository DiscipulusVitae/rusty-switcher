use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::types::{ActiveWindow, BreakIntent};

static EVENT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn log_intent(intent: BreakIntent, active: &ActiveWindow, details: &str) {
    log_line("intent", intent.as_str(), active, details);
}

pub(crate) fn log_detail(kind: &str, action: &str, active: &ActiveWindow, details: &str) {
    log_line(kind, action, active, details);
}

fn log_line(kind: &str, action: &str, active: &ActiveWindow, details: &str) {
    let detail_part = if details.is_empty() {
        String::new()
    } else {
        format!(" {details}")
    };

    println!(
        "{} | {} | {} | {}{} active=hwnd=0x{:X} focus=0x{:X} focus_class=\"{}\" thread={} pid={} proc=\"{}\" title=\"{}\" layout_hkl=0x{:X} lang_id=0x{:04X}",
        stamp(),
        next_id(),
        kind,
        action,
        detail_part,
        active.hwnd,
        active.focus_hwnd,
        active.focus_class,
        active.thread_id,
        active.pid,
        active.process,
        active.title,
        active.layout.hkl,
        active.layout.lang_id
    );
}

fn next_id() -> u64 {
    EVENT_ID.fetch_add(1, Ordering::SeqCst)
}

pub(crate) fn stamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!("{:>10}.{:03}", now.as_secs(), now.subsec_millis())
}
