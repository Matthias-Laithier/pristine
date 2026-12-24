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
];

static RENDER_SAFETY_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(RENDER_SAFETY_TOKENS).ok());
static NEW_TOKENS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasick::new([
        "QueryClient",
        "WebSocket",
        "EventSource",
        "Worker",
        "BroadcastChannel",
        "Intl",
    ])
    .ok()
});
static CALL_ALLOC_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["Router", "createContext", "axios", "useInsertionEffect"]).ok());
static ZOD_CALL_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["object", "union", "discriminatedUnion"]).ok());
pub(super) static SIDE_EFFECT_AC: LazyLock<Option<AhoCorasick>> =
    LazyLock::new(|| AhoCorasick::new(["fetch", "mutate", "Storage", "setTimeout", "queueMicrotask", "scrollTo"]).ok());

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

fn may_have_zod_call(bytes: &[u8]) -> bool {
    has_ident_z(bytes) && ZOD_CALL_AC.as_ref().is_none_or(|ac| ac.is_match(bytes))
}

pub(super) fn may_have_call_alloc(bytes: &[u8]) -> bool {
    CALL_ALLOC_AC.as_ref().is_none_or(|ac| ac.is_match(bytes)) || may_have_zod_call(bytes)
}

#[derive(Clone, Copy)]
pub(super) struct RenderHints {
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
        let has_lt = memchr::memchr(b'<', bytes).is_some();
        Self {
            may_new: memmem::find(bytes, b"new").is_some()
                && NEW_TOKENS_AC.as_ref().is_none_or(|ac| ac.is_match(bytes)),
            may_call_alloc: may_have_call_alloc(bytes),
            may_side_effect: has_lt && SIDE_EFFECT_AC.as_ref().is_none_or(|ac| ac.is_match(bytes)),
            may_title: has_lt && memmem::find(bytes, b"document").is_some() && memmem::find(bytes, b"title").is_some(),
            may_setter: has_lt && memmem::find(bytes, b"useState").is_some(),
            may_ref: memmem::find(bytes, b"useRef").is_some() && memmem::find(bytes, b"current").is_some(),
            may_provider: has_lt
                && (memmem::find(bytes, b"Provider").is_some() || memmem::find(bytes, b"createContext").is_some()),
            may_length_leak: has_lt && memmem::find(bytes, b"length").is_some() && memmem::find(bytes, b"&&").is_some(),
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

pub(super) fn may_have_render_safety_issue(text: &str) -> bool {
    let bytes = text.as_bytes();
    RENDER_SAFETY_AC.as_ref().map_or_else(
        || RENDER_SAFETY_TOKENS.iter().any(|token| text.contains(token)),
        |ac| ac.is_match(bytes),
    ) || may_have_zod_call(bytes)
}
