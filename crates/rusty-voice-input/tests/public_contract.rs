use rusty_voice_input::ibus::target::CompositorClientType;
use rusty_voice_input::x11::{MockProcExeResolver, X11TargetIdentity};
use rusty_voice_input::{
    decode_live_frame, extract_transcript_fields, parse_compositor_client_type,
    route_active_target, ActiveDeliveryTarget, HotkeyAction, HotkeyStateMachine,
};
use serde_json::json;
use std::time::{Duration, Instant};
use tokio_tungstenite::tungstenite::Message;

#[test]
fn hotkey_distinguishes_latch_from_hold() {
    let start = Instant::now();
    let mut state = HotkeyStateMachine::new(Duration::from_millis(350));

    assert_eq!(state.key_down(start, false), HotkeyAction::Start);
    assert_eq!(
        state.key_up(start + Duration::from_millis(100)),
        HotkeyAction::Ignore
    );
    assert!(state.is_recording());
    assert_eq!(
        state.key_down(start + Duration::from_millis(400), false),
        HotkeyAction::Stop
    );

    assert_eq!(
        state.key_down(start + Duration::from_millis(500), false),
        HotkeyAction::Start
    );
    assert_eq!(
        state.key_up(start + Duration::from_millis(900)),
        HotkeyAction::Stop
    );
    assert!(!state.is_recording());
}

#[test]
fn live_frame_decoder_extracts_transcript_without_network() {
    let value = json!({
        "serverContent": {
            "inputTranscription": {"text": "hello"},
            "turnComplete": true
        }
    });
    let decoded = decode_live_frame(Message::Text(value.to_string().into())).unwrap();
    let rusty_voice_input::DecodedFrame::Json(decoded) = decoded else {
        panic!("expected JSON frame");
    };

    assert_eq!(
        extract_transcript_fields(&decoded).unwrap().1.as_deref(),
        Some("hello")
    );
    assert!(rusty_voice_input::is_turn_complete(&decoded));
}

#[test]
fn routing_is_compositor_authoritative_and_fails_closed() {
    assert_eq!(
        parse_compositor_client_type("client_type=WAYLAND pid=10 id=20"),
        CompositorClientType::Wayland
    );
    assert_eq!(
        parse_compositor_client_type("client_type=X11 pid=10 id=20"),
        CompositorClientType::X11
    );

    let resolver = MockProcExeResolver::new(vec![]);
    let target = route_active_target(
        Ok::<_, &str>("client_type=WAYLAND wm_class=example pid=10 id=20".to_string()),
        &resolver,
        || panic!("X11 provider must not run for a Wayland target"),
    );
    assert!(matches!(target, Some(ActiveDeliveryTarget::Wayland(_))));

    let unknown = route_active_target::<&str, _, _>(Err("focus unavailable"), &resolver, || {
        Some(X11TargetIdentity::new(1, Some(10), None, None))
    });
    assert!(unknown.is_none());
}
