use anyhow::{Context, Result};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use x11rb::connection::Connection as _;

pub const FOCUS_DBUS_BUS: &str = "local.ubuntu26setup.InputSourceSwitch";
pub const FOCUS_DBUS_PATH: &str = "/local/ubuntu26setup/InputSourceSwitch";
pub const FOCUS_DBUS_IFACE: &str = "local.ubuntu26setup.InputSourceSwitch";
pub const FOCUS_DBUS_METHOD: &str = "GetFocusIdentity";
pub const FOCUS_DBUS_TIMEOUT: Duration = Duration::from_millis(1_000);

/// Явно задокументированный остаточный риск безопасности:
/// смена caret/control внутри того же окна (например, клик мышью в другое поле ввода
/// в рамках одного приложения) не обнаруживается на уровне window manager identity.
pub const RESIDUAL_RISK_INTRA_WINDOW_CARET: &str =
    "смена caret/control внутри того же окна не обнаруживается на уровне window identity";

pub trait FocusProvider: Send + Sync {
    fn get_focus_identity(&self) -> Result<String>;
}

pub struct DbusFocusProvider {
    bus: String,
    path: String,
    iface: String,
    timeout: Duration,
}

impl Default for DbusFocusProvider {
    fn default() -> Self {
        Self::new(FOCUS_DBUS_TIMEOUT)
    }
}

impl DbusFocusProvider {
    pub fn new(timeout: Duration) -> Self {
        Self {
            bus: FOCUS_DBUS_BUS.to_string(),
            path: FOCUS_DBUS_PATH.to_string(),
            iface: FOCUS_DBUS_IFACE.to_string(),
            timeout,
        }
    }

    pub fn with_destination(bus: &str, path: &str, iface: &str, timeout: Duration) -> Self {
        Self {
            bus: bus.to_string(),
            path: path.to_string(),
            iface: iface.to_string(),
            timeout,
        }
    }

    pub fn timeout(&self) -> Duration {
        self.timeout
    }
}

impl FocusProvider for DbusFocusProvider {
    fn get_focus_identity(&self) -> Result<String> {
        let conn = zbus::blocking::Connection::session()
            .context("не удалось подключиться к session D-Bus")?;

        let proxy = zbus::blocking::Proxy::new(
            &conn,
            self.bus.as_str(),
            self.path.as_str(),
            self.iface.as_str(),
        )
        .context("не удалось создать D-Bus proxy для InputSourceSwitch")?;

        let reply: (String,) = proxy
            .call(FOCUS_DBUS_METHOD, &())
            .context("ошибка вызова GetFocusIdentity на extension")?;

        let identity = reply.0;
        if identity.is_empty()
            || identity == "no_focus_window"
            || identity.starts_with("focus_error")
        {
            anyhow::bail!("невалидный фокус окна: {identity}");
        }

        Ok(identity)
    }
}

pub struct X11FocusProvider {
    display_name: Option<String>,
}

impl Default for X11FocusProvider {
    fn default() -> Self {
        Self::new(None)
    }
}

impl X11FocusProvider {
    pub fn new(display_name: Option<&str>) -> Self {
        Self {
            display_name: display_name.map(str::to_string),
        }
    }

    pub fn display_name(&self) -> Option<&str> {
        self.display_name.as_deref()
    }
}

impl FocusProvider for X11FocusProvider {
    fn get_focus_identity(&self) -> Result<String> {
        let (conn, screen_num) = x11rb::connect(self.display_name.as_deref())
            .context("не удалось подключиться к X11 дисплею")?;
        let atoms = crate::x11::atoms::X11Atoms::intern_all(&conn)
            .context("не удалось интернировать X11 атомы")?;
        let root = conn.setup().roots[screen_num].root;
        let identity = crate::x11::target::get_active_target_identity(&conn, root, &atoms)
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        match identity {
            Some(id) => Ok(id.summary()),
            None => {
                anyhow::bail!("X11 identity отсутствует: native Wayland или нет активного окна")
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MockFocusProvider {
    identities: Arc<Mutex<Vec<String>>>,
    last_requested: Arc<Mutex<Option<String>>>,
    repeat_last: bool,
}

impl MockFocusProvider {
    pub fn new(identities: Vec<String>) -> Self {
        Self {
            identities: Arc::new(Mutex::new(identities)),
            last_requested: Arc::new(Mutex::new(None)),
            repeat_last: false,
        }
    }

    pub fn single(identity: impl Into<String>) -> Self {
        Self {
            identities: Arc::new(Mutex::new(vec![identity.into()])),
            last_requested: Arc::new(Mutex::new(None)),
            repeat_last: true,
        }
    }

    pub fn alternating(first: impl Into<String>, second: impl Into<String>) -> Self {
        Self::new(vec![first.into(), second.into()])
    }

    pub fn last_identity(&self) -> Option<String> {
        self.last_requested.lock().unwrap().clone()
    }
}

impl FocusProvider for MockFocusProvider {
    fn get_focus_identity(&self) -> Result<String> {
        let mut list = self.identities.lock().unwrap();
        if list.is_empty() {
            anyhow::bail!("MockFocusProvider: список идентичностей пуст");
        }
        let identity = if self.repeat_last && list.len() == 1 {
            list[0].clone()
        } else {
            list.remove(0)
        };
        *self.last_requested.lock().unwrap() = Some(identity.clone());
        if identity == "no_focus_window" || identity.starts_with("focus_error") {
            anyhow::bail!("MockFocusProvider: невалидный фокус: {identity}");
        }
        Ok(identity)
    }
}

pub fn check_focus_match(initial: &str, current: &str) -> bool {
    if initial.is_empty()
        || current.is_empty()
        || initial == "no_focus_window"
        || current == "no_focus_window"
        || initial.starts_with("focus_error")
        || current.starts_with("focus_error")
    {
        return false;
    }
    initial == current
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceNotificationKind {
    FocusMismatch,
    StaleTarget,
    UnsupportedTarget,
    ActionableFailure,
    Success,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationDisposition {
    Silent,
    UserVisible,
}

pub const fn notification_disposition(kind: VoiceNotificationKind) -> NotificationDisposition {
    match kind {
        VoiceNotificationKind::ActionableFailure => NotificationDisposition::UserVisible,
        VoiceNotificationKind::FocusMismatch
        | VoiceNotificationKind::StaleTarget
        | VoiceNotificationKind::UnsupportedTarget
        | VoiceNotificationKind::Success => NotificationDisposition::Silent,
    }
}

pub fn emit_focus_mismatch_notification() {
    eprintln!("rusty-voice-input: focus mismatch cancellation (silent; structural journal only)");
}

pub fn emit_actionable_notification(title: &str, body: &str) {
    debug_assert_eq!(
        notification_disposition(VoiceNotificationKind::ActionableFailure),
        NotificationDisposition::UserVisible
    );
    let _ = Command::new("notify-send")
        .args(["-a", "Rusty Voice", "-u", "normal", title, body])
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn focus_match_accepts_identical_tuples() {
        let id1 = "wm_class=gnome-terminal-server pid=1234 id=42";
        let id2 = "wm_class=gnome-terminal-server pid=1234 id=42";
        assert!(check_focus_match(id1, id2));
    }

    #[test]
    fn focus_match_rejects_different_tuples() {
        let id1 = "wm_class=gnome-terminal-server pid=1234 id=42";
        let id2 = "wm_class=code pid=5678 id=43";
        assert!(!check_focus_match(id1, id2));
    }

    #[test]
    fn focus_match_rejects_empty_or_error_identities() {
        assert!(!check_focus_match("", "wm_class=test pid=1 id=1"));
        assert!(!check_focus_match(
            "no_focus_window",
            "wm_class=test pid=1 id=1"
        ));
        assert!(!check_focus_match(
            "focus_error=boom",
            "wm_class=test pid=1 id=1"
        ));
        assert!(!check_focus_match(
            "wm_class=test pid=1 id=1",
            "no_focus_window"
        ));
    }

    #[test]
    fn normal_voice_outcomes_are_silent() {
        for kind in [
            VoiceNotificationKind::FocusMismatch,
            VoiceNotificationKind::StaleTarget,
            VoiceNotificationKind::UnsupportedTarget,
            VoiceNotificationKind::Success,
        ] {
            assert_eq!(
                notification_disposition(kind),
                NotificationDisposition::Silent
            );
        }
    }

    #[test]
    fn actionable_failures_remain_user_visible() {
        assert_eq!(
            notification_disposition(VoiceNotificationKind::ActionableFailure),
            NotificationDisposition::UserVisible
        );
    }

    #[test]
    fn mock_focus_provider_sequences() {
        let mock = MockFocusProvider::new(vec!["app1".into(), "app2".into()]);
        assert_eq!(mock.get_focus_identity().unwrap(), "app1");
        assert_eq!(mock.get_focus_identity().unwrap(), "app2");
        assert!(mock.get_focus_identity().is_err());
    }

    #[test]
    fn mock_focus_provider_rejects_error_identity() {
        let mock = MockFocusProvider::single("no_focus_window");
        assert!(mock.get_focus_identity().is_err());
    }

    #[test]
    fn residual_risk_constant_is_documented() {
        assert!(RESIDUAL_RISK_INTRA_WINDOW_CARET.contains("caret/control"));
    }

    #[test]
    fn dbus_focus_provider_configuration() {
        let provider = DbusFocusProvider::new(Duration::from_millis(500));
        assert_eq!(provider.timeout(), Duration::from_millis(500));
        assert_eq!(provider.bus, FOCUS_DBUS_BUS);

        let custom = DbusFocusProvider::with_destination(
            "test.bus",
            "/test/path",
            "test.iface",
            Duration::from_millis(300),
        );
        assert_eq!(custom.bus, "test.bus");
        assert_eq!(custom.path, "/test/path");
        assert_eq!(custom.iface, "test.iface");
        assert_eq!(custom.timeout(), Duration::from_millis(300));
    }

    #[test]
    fn x11_focus_provider_configuration() {
        let default_prov = X11FocusProvider::default();
        assert_eq!(default_prov.display_name(), None);

        let custom_prov = X11FocusProvider::new(Some(":99"));
        assert_eq!(custom_prov.display_name(), Some(":99"));
    }
}
