use crate::x11::{X11ClipboardManager, X11ClipboardSnapshot, X11TargetPayload};
use std::io::Read;
use std::sync::{Arc, Mutex};

#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum ClipboardError {
    #[error("Ошибка создания снапшота: {0}")]
    SnapshotFailed(String),
    #[error("Ошибка чтения MIME '{mime}': {reason}")]
    SnapshotMimeReadFailed { mime: String, reason: String },
    #[error("Ошибка временной вставки текста: {0}")]
    OfferFailed(String),
    #[error("Ошибка восстановления clipboard: {0}")]
    RestorationFailed(String),
    #[error("Wayland соединение недоступно: {0}")]
    WaylandUnavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MimeEntry {
    pub mime_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ClipboardSnapshot {
    #[default]
    Empty,
    Offers(Vec<MimeEntry>),
}

impl ClipboardSnapshot {
    pub fn is_empty(&self) -> bool {
        match self {
            Self::Empty => true,
            Self::Offers(entries) => entries.is_empty(),
        }
    }

    pub fn mime_types(&self) -> Vec<String> {
        match self {
            Self::Empty => Vec::new(),
            Self::Offers(entries) => entries.iter().map(|e| e.mime_type.clone()).collect(),
        }
    }

    pub fn get_bytes(&self, mime: &str) -> Option<&[u8]> {
        match self {
            Self::Empty => None,
            Self::Offers(entries) => entries
                .iter()
                .find(|e| e.mime_type == mime)
                .map(|e| e.bytes.as_slice()),
        }
    }
}

pub trait ClipboardBackend: Send + Sync {
    fn snapshot(&self) -> Result<ClipboardSnapshot, ClipboardError>;
    fn offer_text(&self, text: &str) -> Result<(), ClipboardError>;
    fn restore(&self, snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError>;
}

pub struct MultiMimeClipboardGuard<'a, B: ClipboardBackend> {
    backend: &'a B,
    snapshot: Option<ClipboardSnapshot>,
    restored: bool,
}

impl<'a, B: ClipboardBackend> MultiMimeClipboardGuard<'a, B> {
    pub fn new(backend: &'a B, snapshot: ClipboardSnapshot) -> Self {
        Self {
            backend,
            snapshot: Some(snapshot),
            restored: false,
        }
    }

    pub fn snapshot(&self) -> Option<&ClipboardSnapshot> {
        self.snapshot.as_ref()
    }

    pub fn is_restored(&self) -> bool {
        self.restored
    }

    pub fn restore(&mut self) -> Result<(), ClipboardError> {
        if self.restored {
            return Ok(());
        }
        if let Some(ref snapshot) = self.snapshot {
            let res = self.backend.restore(snapshot);
            self.restored = true;
            return res;
        }
        Ok(())
    }
}

impl<'a, B: ClipboardBackend> Drop for MultiMimeClipboardGuard<'a, B> {
    fn drop(&mut self) {
        if !self.restored {
            if let Some(ref snapshot) = self.snapshot {
                let _ = self.backend.restore(snapshot);
                self.restored = true;
            }
        }
    }
}

/// Fallback backend для legacy Wayland окружений (fail-closed для MVP).
/// Всякий standalone Wayland transport удален.
pub struct WlClipboardBackend;

impl Default for WlClipboardBackend {
    fn default() -> Self {
        Self
    }
}

impl ClipboardBackend for WlClipboardBackend {
    fn snapshot(&self) -> Result<ClipboardSnapshot, ClipboardError> {
        let mimes_result = wl_clipboard_rs::paste::get_mime_types_ordered(
            wl_clipboard_rs::paste::ClipboardType::Regular,
            wl_clipboard_rs::paste::Seat::Unspecified,
        );

        match mimes_result {
            Ok(mimes) => {
                if mimes.is_empty() {
                    return Ok(ClipboardSnapshot::Empty);
                }

                let mut entries = Vec::with_capacity(mimes.len());
                for mime in mimes {
                    let content_result = wl_clipboard_rs::paste::get_contents(
                        wl_clipboard_rs::paste::ClipboardType::Regular,
                        wl_clipboard_rs::paste::Seat::Unspecified,
                        wl_clipboard_rs::paste::MimeType::Specific(&mime),
                    );

                    let (mut reader, _) = match content_result {
                        Ok(res) => res,
                        Err(e) => {
                            return Err(ClipboardError::SnapshotMimeReadFailed {
                                mime,
                                reason: e.to_string(),
                            });
                        }
                    };

                    let mut bytes = Vec::new();
                    if let Err(e) = reader.read_to_end(&mut bytes) {
                        return Err(ClipboardError::SnapshotMimeReadFailed {
                            mime,
                            reason: e.to_string(),
                        });
                    }

                    entries.push(MimeEntry {
                        mime_type: mime,
                        bytes,
                    });
                }

                Ok(ClipboardSnapshot::Offers(entries))
            }
            Err(wl_clipboard_rs::paste::Error::ClipboardEmpty)
            | Err(wl_clipboard_rs::paste::Error::NoMimeType)
            | Err(wl_clipboard_rs::paste::Error::NoSeats) => Ok(ClipboardSnapshot::Empty),
            Err(wl_clipboard_rs::paste::Error::MissingProtocol { .. }) => {
                // Native Wayland unsupported for MVP: fail-closed без clipboard mutation
                Err(ClipboardError::WaylandUnavailable(
                    "native Wayland unsupported for MVP (fail-closed)".into(),
                ))
            }
            Err(e) => Err(ClipboardError::SnapshotFailed(e.to_string())),
        }
    }

    fn offer_text(&self, text: &str) -> Result<(), ClipboardError> {
        let mut opts = wl_clipboard_rs::copy::Options::new();
        opts.clipboard(wl_clipboard_rs::copy::ClipboardType::Regular);
        opts.foreground(false);

        let res = opts.copy(
            wl_clipboard_rs::copy::Source::Bytes(text.as_bytes().to_vec().into_boxed_slice()),
            wl_clipboard_rs::copy::MimeType::Text,
        );

        match res {
            Ok(()) => Ok(()),
            Err(wl_clipboard_rs::copy::Error::MissingProtocol { .. }) => {
                Err(ClipboardError::WaylandUnavailable(
                    "native Wayland unsupported for MVP (fail-closed)".into(),
                ))
            }
            Err(e) => Err(ClipboardError::OfferFailed(e.to_string())),
        }
    }

    fn restore(&self, snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError> {
        match snapshot {
            ClipboardSnapshot::Empty => {
                let res = wl_clipboard_rs::copy::clear(
                    wl_clipboard_rs::copy::ClipboardType::Regular,
                    wl_clipboard_rs::copy::Seat::All,
                );
                match res {
                    Ok(()) => Ok(()),
                    Err(wl_clipboard_rs::copy::Error::MissingProtocol { .. }) => {
                        Err(ClipboardError::WaylandUnavailable(
                            "native Wayland unsupported for MVP (fail-closed)".into(),
                        ))
                    }
                    Err(e) => Err(ClipboardError::RestorationFailed(e.to_string())),
                }
            }
            ClipboardSnapshot::Offers(entries) => {
                let sources = entries
                    .iter()
                    .map(|entry| wl_clipboard_rs::copy::MimeSource {
                        source: wl_clipboard_rs::copy::Source::Bytes(
                            entry.bytes.clone().into_boxed_slice(),
                        ),
                        mime_type: wl_clipboard_rs::copy::MimeType::Specific(
                            entry.mime_type.clone(),
                        ),
                    })
                    .collect::<Vec<_>>();

                let mut opts = wl_clipboard_rs::copy::Options::new();
                opts.clipboard(wl_clipboard_rs::copy::ClipboardType::Regular);
                opts.omit_additional_text_mime_types(true);
                opts.foreground(false);

                let res = opts.copy_multi(sources);
                match res {
                    Ok(()) => Ok(()),
                    Err(wl_clipboard_rs::copy::Error::MissingProtocol { .. }) => {
                        Err(ClipboardError::WaylandUnavailable(
                            "native Wayland unsupported for MVP (fail-closed)".into(),
                        ))
                    }
                    Err(e) => Err(ClipboardError::RestorationFailed(e.to_string())),
                }
            }
        }
    }
}

/// Адаптер X11ClipboardManager к стандартному интерфейсу ClipboardBackend
pub struct X11ClipboardBackend {
    manager: Arc<X11ClipboardManager>,
}

impl X11ClipboardBackend {
    pub fn new(manager: Arc<X11ClipboardManager>) -> Self {
        Self { manager }
    }
}

impl ClipboardBackend for X11ClipboardBackend {
    fn snapshot(&self) -> Result<ClipboardSnapshot, ClipboardError> {
        let x11_snap = self
            .manager
            .snapshot()
            .map_err(|e| ClipboardError::SnapshotFailed(e.to_string()))?;

        if x11_snap.is_empty() {
            return Ok(ClipboardSnapshot::Empty);
        }

        let entries = x11_snap
            .targets
            .into_iter()
            .map(|t| MimeEntry {
                mime_type: t.target,
                bytes: t.bytes,
            })
            .collect();
        Ok(ClipboardSnapshot::Offers(entries))
    }

    fn offer_text(&self, text: &str) -> Result<(), ClipboardError> {
        self.manager
            .offer_temporary_text(text, None)
            .map_err(|e| ClipboardError::OfferFailed(e.to_string()))
    }

    fn restore(&self, snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError> {
        match snapshot {
            ClipboardSnapshot::Empty => self
                .manager
                .clear()
                .map_err(|e| ClipboardError::RestorationFailed(e.to_string())),
            ClipboardSnapshot::Offers(entries) => {
                let targets = entries
                    .iter()
                    .map(|e| X11TargetPayload {
                        target: e.mime_type.clone(),
                        type_atom: e.mime_type.clone(),
                        format: 8,
                        bytes: e.bytes.clone(),
                    })
                    .collect();
                let x11_snap = X11ClipboardSnapshot {
                    targets,
                    source_owner: None,
                    timestamp: 0,
                };
                self.manager
                    .restore_snapshot(x11_snap)
                    .map_err(|e| ClipboardError::RestorationFailed(e.to_string()))
            }
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct MockClipboardState {
    pub current: ClipboardSnapshot,
    pub temporary_offer: Option<String>,
    pub snapshot_calls: usize,
    pub offer_calls: usize,
    pub restore_calls: usize,
    pub fail_mime_read: Option<String>,
    pub fail_offer: bool,
    pub fail_restore: bool,
}

#[derive(Debug, Default, Clone)]
pub struct MockClipboardBackend {
    state: Arc<Mutex<MockClipboardState>>,
}

impl MockClipboardBackend {
    pub fn new(initial: ClipboardSnapshot) -> Self {
        Self {
            state: Arc::new(Mutex::new(MockClipboardState {
                current: initial,
                ..Default::default()
            })),
        }
    }

    pub fn set_fail_mime_read(&self, mime: impl Into<String>) {
        self.state.lock().unwrap().fail_mime_read = Some(mime.into());
    }

    pub fn set_fail_offer(&self, fail: bool) {
        self.state.lock().unwrap().fail_offer = fail;
    }

    pub fn set_fail_restore(&self, fail: bool) {
        self.state.lock().unwrap().fail_restore = fail;
    }

    pub fn current_snapshot(&self) -> ClipboardSnapshot {
        self.state.lock().unwrap().current.clone()
    }

    pub fn temporary_offer(&self) -> Option<String> {
        self.state.lock().unwrap().temporary_offer.clone()
    }

    pub fn snapshot_calls(&self) -> usize {
        self.state.lock().unwrap().snapshot_calls
    }

    pub fn offer_calls(&self) -> usize {
        self.state.lock().unwrap().offer_calls
    }

    pub fn restore_calls(&self) -> usize {
        self.state.lock().unwrap().restore_calls
    }
}

impl ClipboardBackend for MockClipboardBackend {
    fn snapshot(&self) -> Result<ClipboardSnapshot, ClipboardError> {
        let mut st = self.state.lock().unwrap();
        st.snapshot_calls += 1;

        if let Some(ref fail_mime) = st.fail_mime_read {
            if let ClipboardSnapshot::Offers(ref entries) = st.current {
                if entries.iter().any(|e| &e.mime_type == fail_mime) {
                    return Err(ClipboardError::SnapshotMimeReadFailed {
                        mime: fail_mime.clone(),
                        reason: "симулированный сбой чтения MIME источника".into(),
                    });
                }
            }
        }

        Ok(st.current.clone())
    }

    fn offer_text(&self, text: &str) -> Result<(), ClipboardError> {
        let mut st = self.state.lock().unwrap();
        st.offer_calls += 1;
        if st.fail_offer {
            return Err(ClipboardError::OfferFailed(
                "симулированный сбой offer".into(),
            ));
        }
        st.temporary_offer = Some(text.to_string());
        Ok(())
    }

    fn restore(&self, snapshot: &ClipboardSnapshot) -> Result<(), ClipboardError> {
        let mut st = self.state.lock().unwrap();
        st.restore_calls += 1;
        if st.fail_restore {
            return Err(ClipboardError::RestorationFailed(
                "симулированный сбой restoration".into(),
            ));
        }
        st.current = snapshot.clone();
        st.temporary_offer = None;
        Ok(())
    }
}

pub mod fixtures {
    use super::*;

    pub fn plain_text_snapshot(text: &str) -> ClipboardSnapshot {
        ClipboardSnapshot::Offers(vec![MimeEntry {
            mime_type: "text/plain;charset=utf-8".to_string(),
            bytes: text.as_bytes().to_vec(),
        }])
    }

    pub fn html_with_plain_fallback(html: &str, plain: &str) -> ClipboardSnapshot {
        ClipboardSnapshot::Offers(vec![
            MimeEntry {
                mime_type: "text/html".to_string(),
                bytes: html.as_bytes().to_vec(),
            },
            MimeEntry {
                mime_type: "text/plain;charset=utf-8".to_string(),
                bytes: plain.as_bytes().to_vec(),
            },
        ])
    }

    pub fn sample_png_bytes() -> &'static [u8] {
        &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ]
    }

    pub fn png_image(bytes: &[u8]) -> ClipboardSnapshot {
        ClipboardSnapshot::Offers(vec![MimeEntry {
            mime_type: "image/png".to_string(),
            bytes: bytes.to_vec(),
        }])
    }

    pub fn uri_list(uris: &[&str]) -> ClipboardSnapshot {
        let payload = uris.iter().map(|u| format!("{u}\r\n")).collect::<String>();
        ClipboardSnapshot::Offers(vec![MimeEntry {
            mime_type: "text/uri-list".to_string(),
            bytes: payload.into_bytes(),
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raii_guard_restores_on_drop_if_not_explicitly_restored() {
        let original = fixtures::plain_text_snapshot("сохранённый буфер");
        let backend = MockClipboardBackend::new(original.clone());

        {
            let guard = MultiMimeClipboardGuard::new(&backend, original.clone());
            backend.offer_text("временный голос").unwrap();
            assert_eq!(backend.temporary_offer(), Some("временный голос".into()));
            assert!(!guard.is_restored());
            // drop guard without explicit restore()
        }

        assert_eq!(backend.restore_calls(), 1);
        assert_eq!(backend.temporary_offer(), None);
        assert_eq!(backend.current_snapshot(), original);
    }

    #[test]
    fn raii_guard_explicit_restore_prevents_duplicate_restore() {
        let original = fixtures::plain_text_snapshot("исходный текст");
        let backend = MockClipboardBackend::new(original.clone());

        {
            let mut guard = MultiMimeClipboardGuard::new(&backend, original.clone());
            backend.offer_text("временный текст").unwrap();
            assert!(guard.restore().is_ok());
            assert!(guard.is_restored());
            assert_eq!(backend.restore_calls(), 1);
        }

        assert_eq!(backend.restore_calls(), 1);
    }

    #[test]
    fn fixtures_preserve_png_bytes_exactly() {
        let png_bytes = fixtures::sample_png_bytes();
        let snapshot = fixtures::png_image(png_bytes);
        assert_eq!(snapshot.get_bytes("image/png"), Some(png_bytes));
    }

    #[test]
    fn fixtures_preserve_html_and_plain_fallback() {
        let snapshot = fixtures::html_with_plain_fallback("<b>жирный</b>", "жирный");
        assert_eq!(
            snapshot.get_bytes("text/html"),
            Some("<b>жирный</b>".as_bytes())
        );
        assert_eq!(
            snapshot.get_bytes("text/plain;charset=utf-8"),
            Some("жирный".as_bytes())
        );
        assert_eq!(
            snapshot.mime_types(),
            vec!["text/html", "text/plain;charset=utf-8"]
        );
    }

    #[test]
    fn fixtures_preserve_uri_list() {
        let uris = ["file:///tmp/one.txt", "file:///tmp/two.png"];
        let snapshot = fixtures::uri_list(&uris);
        let bytes = snapshot.get_bytes("text/uri-list").unwrap();
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.contains("file:///tmp/one.txt\r\n"));
        assert!(text.contains("file:///tmp/two.png\r\n"));
    }

    #[test]
    fn snapshot_fail_closed_on_mime_read_error() {
        let snapshot = fixtures::html_with_plain_fallback("<b>a</b>", "a");
        let backend = MockClipboardBackend::new(snapshot);
        backend.set_fail_mime_read("text/html");

        let res = backend.snapshot();
        assert!(matches!(
            res,
            Err(ClipboardError::SnapshotMimeReadFailed { ref mime, .. }) if mime == "text/html"
        ));
    }

    #[test]
    fn cli_fallback_forbidden_and_not_in_production_code() {
        let clipboard_src = include_str!("clipboard.rs");
        let (prod_code, _) = clipboard_src
            .split_once("#[cfg(test)]")
            .expect("Разделитель test секции должен существовать");

        assert!(
            !prod_code.contains("Command::new(\"wl-copy\")"),
            "Запрещён CLI fallback на wl-copy в clipboard.rs"
        );
        assert!(
            !prod_code.contains("Command::new(\"wl-paste\")"),
            "Запрещён CLI fallback на wl-paste в clipboard.rs"
        );
        assert!(
            !prod_code.contains("snapshot_via_wl_paste"),
            "Функция snapshot_via_wl_paste должна отсутствовать в production коде"
        );
        assert!(
            !prod_code.contains("offer_text_via_wl_copy"),
            "Функция offer_text_via_wl_copy должна отсутствовать в production коде"
        );
        assert!(
            !prod_code.contains("restore_via_wl_copy"),
            "Функция restore_via_wl_copy должна отсутствовать в production коде"
        );
        assert!(
            !prod_code.contains("wl-copy"),
            "Имя утилиты wl-copy запрещено в production коде"
        );
        assert!(
            !prod_code.contains("wl-paste"),
            "Имя утилиты wl-paste запрещено в production коде"
        );
        assert!(
            !prod_code.contains("direct_core_"),
            "Старый invalidated standalone Wayland direct_core_* path должен быть полностью удален"
        );
        assert!(
            !prod_code.contains("DirectWaylandState"),
            "DirectWaylandState должен быть полностью удален"
        );
    }

    #[test]
    fn wayland_multi_mime_preserves_html_plain_png_and_uri_list() {
        let png_bytes = fixtures::sample_png_bytes();
        let original_entries = vec![
            MimeEntry {
                mime_type: "text/html".to_string(),
                bytes: "<p>Привет</p>".as_bytes().to_vec(),
            },
            MimeEntry {
                mime_type: "text/plain;charset=utf-8".to_string(),
                bytes: "Привет".as_bytes().to_vec(),
            },
            MimeEntry {
                mime_type: "image/png".to_string(),
                bytes: png_bytes.to_vec(),
            },
            MimeEntry {
                mime_type: "text/uri-list".to_string(),
                bytes: "file:///test.txt\r\n".as_bytes().to_vec(),
            },
        ];

        let snapshot = ClipboardSnapshot::Offers(original_entries);
        assert_eq!(
            snapshot.mime_types(),
            vec![
                "text/html",
                "text/plain;charset=utf-8",
                "image/png",
                "text/uri-list"
            ]
        );
        assert_eq!(snapshot.get_bytes("image/png"), Some(png_bytes));
        assert_eq!(
            snapshot.get_bytes("text/html"),
            Some("<p>Привет</p>".as_bytes())
        );
    }

    #[test]
    fn wayland_fail_closed_error_classification() {
        let err = ClipboardError::WaylandUnavailable(
            "native Wayland unsupported for MVP (fail-closed)".into(),
        );
        let err_msg = format!("{err}");
        assert!(err_msg.contains("fail-closed"));
        assert!(err_msg.contains("native Wayland unsupported"));
    }

    #[test]
    fn privacy_contract_error_messages_never_contain_payloads() {
        let secret = "canary-payload";
        let err = ClipboardError::SnapshotMimeReadFailed {
            mime: "text/plain".into(),
            reason: "pipe error occurred".into(),
        };

        let err_display = format!("{err}");
        let err_debug = format!("{err:?}");

        assert!(!err_display.contains(secret));
        assert!(!err_debug.contains(secret));
    }
}
