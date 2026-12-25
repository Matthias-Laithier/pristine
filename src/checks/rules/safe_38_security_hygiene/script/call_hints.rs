use std::num::NonZeroU16;
use std::sync::LazyLock;

use aho_corasick::AhoCorasick;

use crate::syntax::Language;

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

pub(super) struct ExtraFields {
    pub(super) property: Option<NonZeroU16>,
    pub(super) index: Option<NonZeroU16>,
    pub(super) constructor: Option<NonZeroU16>,
}

fn extra_for(language: Language) -> ExtraFields {
    let ts = language.ts_language();
    ExtraFields {
        property: ts.field_id_for_name("property"),
        index: ts.field_id_for_name("index"),
        constructor: ts.field_id_for_name("constructor"),
    }
}

#[inline]
pub(super) fn extra_fields(language: Language) -> &'static ExtraFields {
    static TABLES: LazyLock<[ExtraFields; 5]> = LazyLock::new(|| {
        [
            extra_for(Language::Python),
            extra_for(Language::TypeScript),
            extra_for(Language::Tsx),
            extra_for(Language::JavaScript),
            extra_for(Language::Rust),
        ]
    });
    &TABLES[language as usize]
}

#[derive(Clone, Copy)]
pub(super) struct CallHints {
    bits: u32,
}

impl CallHints {
    pub(super) fn from_text(text: &str) -> Self {
        let mut bits = 0u32;
        if let Some(ac) = SCRIPT_AC.as_ref() {
            for mat in ac.find_iter(text) {
                bits |= 1u32 << mat.pattern().as_usize();
            }
            return Self { bits };
        }
        for (idx, pat) in SCRIPT_PATTERNS.iter().enumerate() {
            bits |= u32::from(text.contains(pat)) << idx;
        }
        Self { bits }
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
