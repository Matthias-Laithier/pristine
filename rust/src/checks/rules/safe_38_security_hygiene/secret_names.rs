use std::sync::LazyLock;

use aho_corasick::{AhoCorasick, AhoCorasickBuilder};

use super::secret_name_words::{MIN_PAIR_WORDS, last_pair_is, last_word_is, safe_first_word, split_identifier_words};
use crate::checks::boundaries::data_flow::common::mentions;

const SECRET_ENV_END_WORDS: &[&str] = &["secret", "password", "passwd", "token"];
const SECRET_ENV_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("private", "key"),
    ("jwt", "secret"),
    ("signing", "key"),
    ("auth", "key"),
    ("encryption", "key"),
    ("client", "secret"),
    ("secret", "key"),
    ("signing", "secret"),
    ("webhook", "secret"),
];
const SECRET_ENV_COMPOUNDS: &[&str] = &[
    "apikey",
    "privatekey",
    "jwtsecret",
    "signingkey",
    "authkey",
    "encryptionkey",
    "clientsecret",
    "secretkey",
];
const SECRET_ENV_HINTS: &[&str] = &["secret", "key", "password", "passwd", "token"];
pub(super) const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const COMPARISON_SECRET_END_WORDS: &[&str] = &["secret", "hmac"];
const AMBIGUOUS_COMPARE_WORDS: &[&str] = &["signature", "digest"];
const NON_CRYPTO_COMPARE_PREFIXES: &[&str] = &[
    "file", "link", "type", "func", "function", "method", "call", "cache", "content",
];
const ROTATION_COMPARE_PREFIXES: &[&str] = &["stale", "prev", "previous", "cached", "prior", "last"];
const COMPARISON_SECRET_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("webhook", "secret"),
    ("webhook", "signature"),
    ("hmac", "digest"),
    ("hmac", "signature"),
    ("auth", "token"),
    ("access", "token"),
    ("csrf", "token"),
    ("session", "token"),
    ("signing", "key"),
    ("password", "hash"),
    ("expected", "token"),
    ("expected", "signature"),
    ("expected", "digest"),
    ("secret", "key"),
    ("client", "secret"),
    ("bearer", "token"),
    ("refresh", "token"),
    ("verify", "token"),
    ("reset", "token"),
];
const COMPARISON_SECRET_COMPOUNDS: &[&str] = &[
    "apikey",
    "webhooksecret",
    "authtoken",
    "accesstoken",
    "csrftoken",
    "sessiontoken",
    "signingkey",
    "passwordhash",
    "expectedtoken",
    "expectedsignature",
    "secretkey",
    "clientsecret",
];
const RANDOM_SECRET_WORDS: &[&str] = &["token", "secret", "password", "passwd", "nonce", "otp", "csrf", "salt"];
const RANDOM_SECRET_PAIRS: &[(&str, &str)] = &[
    ("api", "key"),
    ("session", "id"),
    ("reset", "code"),
    ("verify", "code"),
    ("verification", "code"),
];
const COMPARISON_HINTS: &[&str] = &[
    "secret",
    "token",
    "hmac",
    "password",
    "csrf",
    "session",
    "bearer",
    "signature",
    "digest",
    "key",
    "auth",
];
const RANDOM_CONTEXT_HINTS: &[&str] = &[
    "token", "secret", "password", "passwd", "nonce", "otp", "csrf", "salt", "key", "session", "reset", "verif", "code",
];

static COMPARISON_HINTS_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    AhoCorasickBuilder::new()
        .ascii_case_insensitive(true)
        .build(COMPARISON_HINTS)
        .ok()
});

pub(super) fn has_comparison_hint(text: &str) -> bool {
    COMPARISON_HINTS_AC
        .as_ref()
        .map_or_else(|| mentions(text, COMPARISON_HINTS), |ac| ac.is_match(text))
}

pub fn is_secret_env_key(name: &str) -> bool {
    if !mentions(name, SECRET_ENV_HINTS) {
        return false;
    }
    let words = split_identifier_words(name);
    if words.is_empty() || safe_first_word(&words) {
        return false;
    }
    if last_word_is(&words, SECRET_ENV_END_WORDS) || last_word_is(&words, SECRET_ENV_COMPOUNDS) {
        return true;
    }
    last_pair_is(&words, SECRET_ENV_PAIRS)
}

pub fn is_comparison_secret_name(name: &str) -> bool {
    if !mentions(name, COMPARISON_HINTS) {
        return false;
    }
    let words = split_identifier_words(name);
    if words.is_empty()
        || safe_first_word(&words)
        || (last_word_is(&words, AMBIGUOUS_COMPARE_WORDS)
            && words.len() >= MIN_PAIR_WORDS
            && NON_CRYPTO_COMPARE_PREFIXES.contains(&words[words.len() - 2].as_str()))
    {
        return false;
    }
    if last_word_is(&words, COMPARISON_SECRET_END_WORDS) || last_word_is(&words, COMPARISON_SECRET_COMPOUNDS) {
        return true;
    }
    last_pair_is(&words, COMPARISON_SECRET_PAIRS)
}

pub fn is_rotation_compare_name(name: &str) -> bool {
    if !mentions(name, ROTATION_COMPARE_PREFIXES) {
        return false;
    }
    let words = split_identifier_words(name);
    words
        .first()
        .is_some_and(|first| ROTATION_COMPARE_PREFIXES.contains(&first.as_str()))
}

pub fn is_random_secret_context(name: &str) -> bool {
    if !mentions(name, RANDOM_CONTEXT_HINTS) {
        return false;
    }
    let words = split_identifier_words(name);
    if words.is_empty() {
        return false;
    }
    words.iter().any(|word| RANDOM_SECRET_WORDS.contains(&word.as_str()))
        || (0..words.len().saturating_sub(1))
            .any(|index| RANDOM_SECRET_PAIRS.contains(&(words[index].as_str(), words[index + 1].as_str())))
}
