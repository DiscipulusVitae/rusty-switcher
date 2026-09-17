use crate::ibus::target::{CompositorClientType, WaylandTargetIdentity};
use crate::x11::target::{ProcExeResolver, X11TargetIdentity};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActiveDeliveryTarget {
    X11(X11TargetIdentity),
    Wayland(WaylandTargetIdentity),
}

impl ActiveDeliveryTarget {
    pub fn is_wayland(&self) -> bool {
        matches!(self, Self::Wayland(_))
    }

    pub fn is_x11(&self) -> bool {
        matches!(self, Self::X11(_))
    }
}

/// Извлечение CompositorClientType из строки фокуса композитора (GNOME Shell GetFocusIdentity).
pub fn parse_compositor_client_type(raw: &str) -> CompositorClientType {
    let raw = raw.trim();
    if raw.is_empty() || raw == "no_focus_window" || raw.starts_with("focus_error") {
        return CompositorClientType::Unknown;
    }
    for part in raw.split_whitespace() {
        if let Some((k, v)) = part.split_once('=') {
            if k == "client_type" {
                return CompositorClientType::parse(v);
            }
        }
    }
    CompositorClientType::Unknown
}

/// Выбор транспортного маршрута на основе классификации композитора (compositor-authoritative transport routing).
///
/// Инварианты:
/// 1. Классификация транспорта выполняется ДО получения backend-specific identity.
/// 2. WAYLAND:
///    - Направляется строго в Wayland/IBus backend (`ActiveDeliveryTarget::Wayland`).
///    - Провайдер X11 identity намеренно НЕ вызывается и не используется, даже если доступен.
/// 3. X11:
///    - Направляется строго в существующий X11/XWayland backend (`ActiveDeliveryTarget::X11`).
///    - Запрашивает backend-specific X11 identity; при её отсутствии — fail-closed (`None`).
/// 4. UNKNOWN или ошибка композитора:
///    - Строго fail-closed (`None`).
///    - Запрещено использовать эвристику по X11 window id/PID/WM_CLASS как fallback для UNKNOWN.
pub fn route_active_target<F, R, X>(
    compositor_focus_str: Result<String, F>,
    resolver: &R,
    x11_identity_provider: X,
) -> Option<ActiveDeliveryTarget>
where
    F: std::fmt::Display,
    R: ProcExeResolver + ?Sized,
    X: FnOnce() -> Option<X11TargetIdentity>,
{
    let focus_str = match compositor_focus_str {
        Ok(s) => s,
        Err(_) => return None,
    };

    let client_type = parse_compositor_client_type(&focus_str);
    match client_type {
        CompositorClientType::Wayland => {
            let wayland = WaylandTargetIdentity::parse(&focus_str, resolver)?;
            if wayland.client_type != CompositorClientType::Wayland {
                return None;
            }
            Some(ActiveDeliveryTarget::Wayland(wayland))
        }
        CompositorClientType::X11 => {
            let x11 = x11_identity_provider()?;
            Some(ActiveDeliveryTarget::X11(x11))
        }
        CompositorClientType::Unknown => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::x11::target::MockProcExeResolver;

    #[test]
    fn test_parse_compositor_client_type_various_formats() {
        assert_eq!(
            parse_compositor_client_type("client_type=WAYLAND wm_class=ptyxis pid=100 id=1"),
            CompositorClientType::Wayland
        );
        assert_eq!(
            parse_compositor_client_type("wm_class=xterm client_type=X11 pid=200 id=2"),
            CompositorClientType::X11
        );
        assert_eq!(
            parse_compositor_client_type("client_type=UNKNOWN wm_class=foo pid=300 id=3"),
            CompositorClientType::Unknown
        );
        assert_eq!(
            parse_compositor_client_type("wm_class=no_client_type pid=400 id=4"),
            CompositorClientType::Unknown
        );
        assert_eq!(
            parse_compositor_client_type("no_focus_window"),
            CompositorClientType::Unknown
        );
        assert_eq!(
            parse_compositor_client_type("focus_error=lost"),
            CompositorClientType::Unknown
        );
        assert_eq!(
            parse_compositor_client_type(""),
            CompositorClientType::Unknown
        );
    }

    #[test]
    fn test_routing_wayland_ignores_x11_identity() {
        let resolver = MockProcExeResolver::new(vec![]);
        let focus: Result<String, String> =
            Ok("client_type=WAYLAND wm_class=gnome-text-editor pid=100 id=1".to_string());
        let x11_provider_called = std::cell::Cell::new(false);

        let target = route_active_target(focus, &resolver, || {
            x11_provider_called.set(true);
            Some(X11TargetIdentity::new(
                0x1800004,
                Some(100),
                Some(("gnome-text-editor".into(), "gnome-text-editor".into())),
                Some("/usr/bin/gnome-text-editor".into()),
            ))
        });

        assert!(
            !x11_provider_called.get(),
            "X11 provider must not be called when WAYLAND"
        );
        assert!(matches!(target, Some(ActiveDeliveryTarget::Wayland(_))));
        if let Some(ActiveDeliveryTarget::Wayland(w)) = target {
            assert_eq!(w.client_type, CompositorClientType::Wayland);
            assert_eq!(w.window_id, Some(1));
            assert_eq!(w.pid, Some(100));
        }
    }

    #[test]
    fn test_routing_x11_queries_x11_identity() {
        let resolver = MockProcExeResolver::new(vec![]);
        let focus: Result<String, String> =
            Ok("client_type=X11 wm_class=xterm pid=200 id=2".to_string());
        let x11_provider_called = std::cell::Cell::new(false);

        let target = route_active_target(focus, &resolver, || {
            x11_provider_called.set(true);
            Some(X11TargetIdentity::new(
                0x200,
                Some(200),
                Some(("xterm".into(), "xterm".into())),
                Some("/usr/bin/xterm".into()),
            ))
        });

        assert!(
            x11_provider_called.get(),
            "X11 provider must be called when X11"
        );
        assert!(matches!(target, Some(ActiveDeliveryTarget::X11(_))));
        if let Some(ActiveDeliveryTarget::X11(x)) = target {
            assert_eq!(x.window_id, 0x200);
            assert_eq!(x.pid, Some(200));
        }
    }

    #[test]
    fn test_routing_unknown_fails_closed_without_x11_fallback() {
        let resolver = MockProcExeResolver::new(vec![]);
        let focus: Result<String, String> =
            Ok("client_type=UNKNOWN wm_class=mystery pid=300 id=3".to_string());

        let target = route_active_target(focus, &resolver, || {
            panic!("X11 provider must never be called as fallback for UNKNOWN");
        });

        assert_eq!(target, None);
    }

    #[test]
    fn test_routing_error_fails_closed() {
        let resolver = MockProcExeResolver::new(vec![]);
        let focus: Result<String, &str> = Err("D-Bus call timed out");

        let target = route_active_target(focus, &resolver, || {
            panic!("X11 provider must never be called on compositor error");
        });

        assert_eq!(target, None);
    }
}
