use std::sync::{Mutex, OnceLock};

use crate::types::ProbeState;

static STATE: OnceLock<Mutex<ProbeState>> = OnceLock::new();

pub(crate) fn init_state() {
    STATE
        .set(Mutex::new(ProbeState::default()))
        .ok()
        .expect("state initialized once");
}

pub(crate) fn with_state(f: impl FnOnce(&mut ProbeState)) {
    let lock = STATE.get().expect("state initialized");
    let mut state = lock.lock().expect("state lock poisoned");
    f(&mut state);
}
