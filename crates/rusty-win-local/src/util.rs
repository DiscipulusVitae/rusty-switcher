use std::time::{SystemTime, UNIX_EPOCH};

pub(crate) fn now_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

pub(crate) fn bit(value: bool) -> u8 {
    if value {
        1
    } else {
        0
    }
}

pub(crate) fn enabled_label(value: bool) -> &'static str {
    if value {
        "enabled"
    } else {
        "disabled"
    }
}

pub(crate) fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub(crate) fn handle_label(value: usize) -> String {
    if value == 0 {
        "none".to_string()
    } else {
        format!("0x{value:X}")
    }
}
