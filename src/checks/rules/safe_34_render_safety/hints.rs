use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use memchr::memmem;

const RENDER_SAFETY_TOKENS: &[&str] = &[
    "QueryClient",
    "WebSocket",
    "EventSource",
    "Worker",
    "BroadcastChannel",
    "Intl",
    "Router",
    "createContext",
    "axios",
    "useInsertionEffect",
    "fetch",
    "mutate",
    "Storage",
    "setTimeout",
    "queueMicrotask",
    "scrollTo",
    "document",
    "useState",
    "useRef",
    "Provider",
    "length",
    "object",
    "union",
    "discriminatedUnion",
];

const NEW_MASK: u32 = 0b0000_0000_0000_0000_0011_1111;
const CREATE_CONTEXT_BIT: u32 = 1 << 7;
const CALL_ALLOC_MASK: u32 = (1 << 6) | CREATE_CONTEXT_BIT | (1 << 8) | (1 << 9);
const SIDE_EFFECT_MASK: u32 = (1 << 10) | (1 << 11) | (1 << 12) | (1 << 13) | (1 << 14) | (1 << 15);
const DOCUMENT_BIT: u32 = 1 << 16;
const USE_STATE_BIT: u32 = 1 << 17;
const USE_REF_BIT: u32 = 1 << 18;
const PROVIDER_MASK: u32 = (1 << 19) | CREATE_CONTEXT_BIT;
const LENGTH_BIT: u32 = 1 << 20;
const ZOD_MASK: u32 = (1 << 21) | (1 << 22) | (1 << 23);

static RENDER_SAFETY_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(RENDER_SAFETY_TOKENS).ok());

fn scan_bits(bytes: &[u8]) -> u32 {
    let mut bits = 0u32;
    if let Some(ac) = RENDER_SAFETY_AC.as_ref() {
        for mat in ac.find_iter(bytes) {
            bits |= 1u32 << mat.pattern().as_usize();
        }
        return bits;
    }
    for (idx, token) in RENDER_SAFETY_TOKENS.iter().enumerate() {
        if memmem::find(bytes, token.as_bytes()).is_some() {
            bits |= 1u32 << idx;
        }
    }
    bits
}

fn has_ident_z(bytes: &[u8]) -> bool {
    let is_ident = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || b == b'$';
    let mut start = 0;
    while let Some(pos) = memchr::memchr(b'z', &bytes[start..]) {
        let idx = start + pos;
        let before_ok = idx == 0 || !is_ident(bytes[idx - 1]);
        let after_ok = idx + 1 == bytes.len() || !is_ident(bytes[idx + 1]);
        if before_ok && after_ok {
            return true;
        }
        start = idx + 1;
    }
    false
}

pub(super) fn callee_hints(bytes: &[u8]) -> (bool, bool) {
    let bits = scan_bits(bytes);
    let may_alloc = (bits & CALL_ALLOC_MASK) != 0 || ((bits & ZOD_MASK) != 0 && has_ident_z(bytes));
    let may_fx = (bits & SIDE_EFFECT_MASK) != 0;
    (may_alloc, may_fx)
}

#[derive(Clone, Copy, Default)]
pub(super) struct RenderHints {
    pub(super) has_lt: bool,
    pub(super) may_new: bool,
    pub(super) may_call_alloc: bool,
    pub(super) may_side_effect: bool,
    pub(super) may_title: bool,
    pub(super) may_setter: bool,
    pub(super) may_ref: bool,
    pub(super) may_provider: bool,
    pub(super) may_length_leak: bool,
}

impl RenderHints {
    pub(super) fn detect(bytes: &[u8]) -> Self {
        let bits = scan_bits(bytes);
        if bits == 0 {
            return Self::default();
        }
        let needs_lt = (bits & (SIDE_EFFECT_MASK | DOCUMENT_BIT | USE_STATE_BIT | PROVIDER_MASK | LENGTH_BIT)) != 0;
        let has_lt = needs_lt && memchr::memchr(b'<', bytes).is_some();
        Self {
            has_lt,
            may_new: (bits & NEW_MASK) != 0 && memmem::find(bytes, b"new").is_some(),
            may_call_alloc: (bits & CALL_ALLOC_MASK) != 0 || ((bits & ZOD_MASK) != 0 && has_ident_z(bytes)),
            may_side_effect: has_lt && (bits & SIDE_EFFECT_MASK) != 0,
            may_title: has_lt && (bits & DOCUMENT_BIT) != 0 && memmem::find(bytes, b"title").is_some(),
            may_setter: has_lt && (bits & USE_STATE_BIT) != 0,
            may_ref: (bits & USE_REF_BIT) != 0 && memmem::find(bytes, b"current").is_some(),
            may_provider: has_lt && (bits & PROVIDER_MASK) != 0,
            may_length_leak: has_lt && (bits & LENGTH_BIT) != 0 && memmem::find(bytes, b"&&").is_some(),
        }
    }

    pub(super) fn needs_body(self) -> bool {
        self.may_new || self.may_call_alloc || self.may_side_effect || self.may_title
    }

    pub(super) fn needs_context(self) -> bool {
        self.needs_body() || self.may_setter || self.may_ref || self.may_provider
    }

    pub(super) fn any(self) -> bool {
        self.needs_context() || self.may_length_leak
    }
}
