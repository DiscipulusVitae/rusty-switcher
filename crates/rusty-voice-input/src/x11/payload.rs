use std::time::Duration;

pub const MAX_CLIPBOARD_MEMORY: usize = 16 * 1024 * 1024; // 16 MB bounded cap
pub const INCR_CHUNK_SIZE: usize = 64 * 1024; // 64 KB per INCR chunk
pub const TRANSFER_TIMEOUT: Duration = Duration::from_millis(5_000);
pub const INCR_CHUNK_TIMEOUT: Duration = Duration::from_millis(3_000);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X11TargetPayload {
    pub target: String,
    pub type_atom: String,
    pub format: u8,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct X11ClipboardSnapshot {
    pub targets: Vec<X11TargetPayload>,
    pub source_owner: Option<u32>,
    pub timestamp: u32,
}

impl X11ClipboardSnapshot {
    pub fn empty() -> Self {
        Self {
            targets: Vec::new(),
            source_owner: None,
            timestamp: 0,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.targets.is_empty()
    }

    pub fn target_names(&self) -> Vec<String> {
        self.targets.iter().map(|t| t.target.clone()).collect()
    }

    pub fn get_payload(&self, target: &str) -> Option<&[u8]> {
        self.targets
            .iter()
            .find(|t| t.target == target)
            .map(|t| t.bytes.as_slice())
    }

    pub fn total_bytes(&self) -> usize {
        self.targets.iter().map(|t| t.bytes.len()).sum()
    }

    pub fn digest_prefix(&self, target: &str) -> Option<String> {
        self.get_payload(target).map(payload_digest)
    }
}

pub fn payload_digest(bytes: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}
