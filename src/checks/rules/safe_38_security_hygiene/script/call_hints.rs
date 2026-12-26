use std::sync::LazyLock;

use aho_corasick::AhoCorasick;

const SCRIPT_PATTERNS: &[&str] = &[
    "process.env",
    "||",
    "??",
    "==",
    "!=",
    "catch",
    "Response",
    "json",
    "send",
    "text",
    "Math.random",
    "Storage.setItem",
    "addEventListener",
    "createHash",
    "algorithms",
    "join",
    "resolve",
    "param",
    "query",
    "rejectUnauthorized",
    "httpOnly",
    "secure",
    "false",
    "NODE_TLS_REJECT_UNAUTHORIZED",
];

const ENV: u32 = 1 << 0;
const OR: u32 = 1 << 1;
const NULLISH: u32 = 1 << 2;
const EQ: u32 = 1 << 3;
const NE: u32 = 1 << 4;
const CATCH: u32 = 1 << 5;
const RESP: u32 = 1 << 6;
const JSON: u32 = 1 << 7;
const SEND: u32 = 1 << 8;
const TEXT: u32 = 1 << 9;
const MATH_RANDOM: u32 = 1 << 10;
const STORAGE: u32 = 1 << 11;
const LISTENER: u32 = 1 << 12;
const HASH: u32 = 1 << 13;
const ALGORITHMS: u32 = 1 << 14;
const JOIN: u32 = 1 << 15;
const RESOLVE: u32 = 1 << 16;
const PARAM: u32 = 1 << 17;
const QUERY: u32 = 1 << 18;
const REJECT_UNAUTH: u32 = 1 << 19;
const HTTP_ONLY: u32 = 1 << 20;
const SECURE: u32 = 1 << 21;
const FALSE: u32 = 1 << 22;
const NODE_TLS: u32 = 1 << 23;

static SCRIPT_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(SCRIPT_PATTERNS).ok());

#[derive(Clone, Copy)]
pub(in super::super) struct CallHints {
    bits: u32,
}

impl CallHints {
    pub(in super::super) fn from_text(text: &str) -> Self {
        Self {
            bits: super::super::hint_mask(SCRIPT_AC.as_ref(), SCRIPT_PATTERNS, text),
        }
    }

    pub(in super::super) fn any(self) -> bool {
        self.bits != 0
    }

    pub(super) fn needs_env(self) -> bool {
        self.bits & ENV != 0 && self.bits & (OR | NULLISH) != 0
    }

    pub(super) fn has_cmp_op(self) -> bool {
        self.bits & (EQ | NE) != 0
    }

    pub(super) fn needs_http_errors(self) -> bool {
        self.bits & CATCH != 0 && self.bits & (RESP | JSON | SEND | TEXT) != 0
    }

    pub(super) fn math_random(self) -> bool {
        self.bits & MATH_RANDOM != 0
    }

    pub(super) fn storage(self) -> bool {
        self.bits & STORAGE != 0
    }

    pub(super) fn listener(self) -> bool {
        self.bits & LISTENER != 0
    }

    pub(super) fn hash(self) -> bool {
        self.bits & HASH != 0
    }

    pub(super) fn algorithms(self) -> bool {
        self.bits & ALGORITHMS != 0
    }

    pub(super) fn any_web_call(self) -> bool {
        self.bits & (STORAGE | LISTENER | HASH | ALGORITHMS) != 0
    }

    pub(super) fn needs_paths(self) -> bool {
        self.bits & (JOIN | RESOLVE) != 0 && self.bits & (PARAM | QUERY) != 0
    }

    pub(super) fn needs_tls_pairs(self) -> bool {
        self.bits & FALSE != 0 && self.bits & (REJECT_UNAUTH | HTTP_ONLY | SECURE) != 0
    }

    pub(super) fn needs_tls_env(self) -> bool {
        self.bits & NODE_TLS != 0
    }
}
