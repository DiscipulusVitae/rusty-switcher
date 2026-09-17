use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const INJECTION_BUS: &str = "local.rustyswitcher.InjectionServer";
pub const INJECTION_PATH: &str = "/local/rustyswitcher/InjectionServer";
pub const INJECTION_IFACE: &str = "local.rustyswitcher.InjectionServer";
pub const INJECTION_TIMEOUT: Duration = Duration::from_millis(1_500);

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum InjectionError {
    #[error("InjectionServer недоступен: {0}")]
    Unavailable(String),
    #[error("InjectionServer таймаут: {0}")]
    Timeout(String),
    #[error("InjectionServer вернул ошибку вставки: {0}")]
    Failed(String),
    #[error("D-Bus ошибка: {0}")]
    Dbus(String),
}

pub trait PasteInjector: Send + Sync {
    fn inject_paste(&self, action_id: &str) -> Result<(), InjectionError>;
    fn ping(&self) -> Result<bool, InjectionError>;
}

pub struct DbusPasteInjector {
    bus: String,
    path: String,
    iface: String,
    timeout: Duration,
}

impl Default for DbusPasteInjector {
    fn default() -> Self {
        Self::new(INJECTION_TIMEOUT)
    }
}

impl DbusPasteInjector {
    pub fn new(timeout: Duration) -> Self {
        Self {
            bus: INJECTION_BUS.to_string(),
            path: INJECTION_PATH.to_string(),
            iface: INJECTION_IFACE.to_string(),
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

impl PasteInjector for DbusPasteInjector {
    fn inject_paste(&self, action_id: &str) -> Result<(), InjectionError> {
        let conn = zbus::blocking::Connection::session().map_err(|e| {
            InjectionError::Unavailable(format!("не удалось подключиться к session bus: {e}"))
        })?;

        let proxy = zbus::blocking::Proxy::new(
            &conn,
            self.bus.as_str(),
            self.path.as_str(),
            self.iface.as_str(),
        )
        .map_err(|e| InjectionError::Unavailable(format!("не удалось создать D-Bus proxy: {e}")))?;

        let result: Result<(bool, String), zbus::Error> =
            proxy.call("InjectPaste", &(action_id.to_string(),));

        match result {
            Ok((true, _)) => Ok(()),
            Ok((false, reason)) => Err(InjectionError::Failed(reason)),
            Err(e) => {
                let err_str = e.to_string();
                if err_str.to_lowercase().contains("timeout") {
                    Err(InjectionError::Timeout(err_str))
                } else if err_str.to_lowercase().contains("namehasnoowner")
                    || err_str.to_lowercase().contains("serviceunknown")
                    || err_str.to_lowercase().contains("not active")
                {
                    Err(InjectionError::Unavailable(err_str))
                } else {
                    Err(InjectionError::Dbus(err_str))
                }
            }
        }
    }

    fn ping(&self) -> Result<bool, InjectionError> {
        let conn = zbus::blocking::Connection::session().map_err(|e| {
            InjectionError::Unavailable(format!("не удалось подключиться к session bus: {e}"))
        })?;

        let proxy = zbus::blocking::Proxy::new(
            &conn,
            self.bus.as_str(),
            self.path.as_str(),
            self.iface.as_str(),
        )
        .map_err(|e| InjectionError::Unavailable(format!("не удалось создать D-Bus proxy: {e}")))?;

        let result: Result<(bool, String), zbus::Error> = proxy.call("Ping", &());
        match result {
            Ok((ok, _)) => Ok(ok),
            Err(e) => {
                let err_str = e.to_string();
                if err_str.to_lowercase().contains("namehasnoowner")
                    || err_str.to_lowercase().contains("serviceunknown")
                {
                    Err(InjectionError::Unavailable(err_str))
                } else {
                    Err(InjectionError::Dbus(err_str))
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum MockInjectorBehavior {
    Success,
    Failure(String),
    Timeout,
    Unavailable,
}

#[derive(Debug, Clone)]
pub struct MockPasteInjector {
    behavior: Arc<Mutex<MockInjectorBehavior>>,
    calls: Arc<Mutex<Vec<String>>>,
}

impl Default for MockPasteInjector {
    fn default() -> Self {
        Self::new(MockInjectorBehavior::Success)
    }
}

impl MockPasteInjector {
    pub fn new(behavior: MockInjectorBehavior) -> Self {
        Self {
            behavior: Arc::new(Mutex::new(behavior)),
            calls: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    pub fn set_behavior(&self, behavior: MockInjectorBehavior) {
        *self.behavior.lock().unwrap() = behavior;
    }
}

impl PasteInjector for MockPasteInjector {
    fn inject_paste(&self, action_id: &str) -> Result<(), InjectionError> {
        self.calls.lock().unwrap().push(action_id.to_string());
        match &*self.behavior.lock().unwrap() {
            MockInjectorBehavior::Success => Ok(()),
            MockInjectorBehavior::Failure(msg) => Err(InjectionError::Failed(msg.clone())),
            MockInjectorBehavior::Timeout => {
                Err(InjectionError::Timeout("mock inject paste timeout".into()))
            }
            MockInjectorBehavior::Unavailable => Err(InjectionError::Unavailable(
                "mock injection server unavailable".into(),
            )),
        }
    }

    fn ping(&self) -> Result<bool, InjectionError> {
        match &*self.behavior.lock().unwrap() {
            MockInjectorBehavior::Success => Ok(true),
            MockInjectorBehavior::Failure(_) => Ok(false),
            MockInjectorBehavior::Timeout => {
                Err(InjectionError::Timeout("mock ping timeout".into()))
            }
            MockInjectorBehavior::Unavailable => Err(InjectionError::Unavailable(
                "mock server unavailable".into(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mock_injector_records_calls_on_success() {
        let mock = MockPasteInjector::default();
        assert!(mock.inject_paste("act-1").is_ok());
        assert!(mock.inject_paste("act-2").is_ok());
        assert_eq!(mock.calls(), vec!["act-1", "act-2"]);
    }

    #[test]
    fn mock_injector_handles_failure_and_timeout() {
        let mock =
            MockPasteInjector::new(MockInjectorBehavior::Failure("device grab failed".into()));
        let err = mock.inject_paste("act-3").unwrap_err();
        assert_eq!(err, InjectionError::Failed("device grab failed".into()));

        mock.set_behavior(MockInjectorBehavior::Timeout);
        let err = mock.inject_paste("act-4").unwrap_err();
        assert!(matches!(err, InjectionError::Timeout(_)));

        mock.set_behavior(MockInjectorBehavior::Unavailable);
        let err = mock.inject_paste("act-5").unwrap_err();
        assert!(matches!(err, InjectionError::Unavailable(_)));
    }
}
