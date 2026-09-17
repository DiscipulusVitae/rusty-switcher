//! Deterministic voice LED overlay state.

/// The transient voice-owned overlay layered over the keyboard's layout LED state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VoiceLedOverlay {
    Idle,
    RecordingBlink,
    ProcessingSteady,
}

/// Layout-owned state sampled from the resolved physical keyboard.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LayoutLedState {
    pub scroll_lock: bool,
}

/// Small, side-effect-free state machine used by the evdev LED owner.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VoiceLedStateMachine {
    overlay: VoiceLedOverlay,
    blink_on: bool,
}

impl Default for VoiceLedStateMachine {
    fn default() -> Self {
        Self::new()
    }
}

impl VoiceLedStateMachine {
    pub const fn new() -> Self {
        Self {
            overlay: VoiceLedOverlay::Idle,
            blink_on: false,
        }
    }

    pub const fn overlay(&self) -> VoiceLedOverlay {
        self.overlay
    }

    pub const fn start_recording(&mut self) -> bool {
        if !matches!(self.overlay, VoiceLedOverlay::Idle) {
            return false;
        }
        self.overlay = VoiceLedOverlay::RecordingBlink;
        self.blink_on = true;
        true
    }

    pub const fn stop_recording(&mut self) -> bool {
        if !matches!(self.overlay, VoiceLedOverlay::RecordingBlink) {
            return false;
        }
        self.overlay = VoiceLedOverlay::ProcessingSteady;
        true
    }

    pub const fn finish(&mut self) -> bool {
        if matches!(self.overlay, VoiceLedOverlay::Idle) {
            return false;
        }
        self.overlay = VoiceLedOverlay::Idle;
        self.blink_on = false;
        true
    }

    pub const fn tick(&mut self) -> bool {
        if matches!(self.overlay, VoiceLedOverlay::RecordingBlink) {
            self.blink_on = !self.blink_on;
            true
        } else {
            false
        }
    }

    pub const fn effective_scroll_lock(&self, layout: LayoutLedState) -> bool {
        match self.overlay {
            VoiceLedOverlay::Idle => layout.scroll_lock,
            VoiceLedOverlay::RecordingBlink => {
                if self.blink_on {
                    !layout.scroll_lock
                } else {
                    layout.scroll_lock
                }
            }
            VoiceLedOverlay::ProcessingSteady => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{LayoutLedState, VoiceLedOverlay, VoiceLedStateMachine};

    #[test]
    fn idle_preserves_layout_state() {
        let machine = VoiceLedStateMachine::new();
        assert!(!machine.effective_scroll_lock(LayoutLedState { scroll_lock: false }));
        assert!(machine.effective_scroll_lock(LayoutLedState { scroll_lock: true }));
    }

    #[test]
    fn recording_blinks_around_current_layout_state() {
        let mut machine = VoiceLedStateMachine::new();
        assert!(machine.start_recording());
        assert_eq!(machine.overlay(), VoiceLedOverlay::RecordingBlink);
        assert!(machine.effective_scroll_lock(LayoutLedState { scroll_lock: false }));
        assert!(machine.tick());
        assert!(!machine.effective_scroll_lock(LayoutLedState { scroll_lock: false }));
        assert!(machine.tick());
        assert!(!machine.effective_scroll_lock(LayoutLedState { scroll_lock: true }));
    }

    #[test]
    fn processing_is_steady_and_finish_restores_new_layout_state() {
        let mut machine = VoiceLedStateMachine::new();
        assert!(machine.start_recording());
        assert!(machine.stop_recording());
        assert_eq!(machine.overlay(), VoiceLedOverlay::ProcessingSteady);
        assert!(machine.effective_scroll_lock(LayoutLedState { scroll_lock: false }));
        assert!(!machine.tick());
        assert!(machine.finish());
        assert_eq!(machine.overlay(), VoiceLedOverlay::Idle);
        assert!(machine.effective_scroll_lock(LayoutLedState { scroll_lock: true }));
    }

    #[test]
    fn duplicate_and_invalid_transitions_are_noops() {
        let mut machine = VoiceLedStateMachine::new();
        assert!(!machine.stop_recording());
        assert!(!machine.finish());
        assert!(machine.start_recording());
        assert!(!machine.start_recording());
        assert!(machine.stop_recording());
        assert!(!machine.stop_recording());
        assert!(machine.finish());
        assert!(!machine.finish());
    }
}
