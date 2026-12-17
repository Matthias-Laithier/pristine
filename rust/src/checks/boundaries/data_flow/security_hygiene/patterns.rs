//! SAFE-38 shared patterns: secret-name word analysis, browser-client
//! classification, and finding helpers.

use tree_sitter::Node;

use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::line_of;

pub const CHECK_ID: &str = "SAFE-38";
pub const MIN_PAIR_WORDS: usize = 2;
pub const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const BROWSER_CLIENT_PATHS: &[&str] = &[
    "/apps/web/",
    "/frontend/",
    "/client/",
    "/components/",
    "/hooks/",
    "/pages/",
];
const SERVER_IMPORT_SPECIFIERS: &[&str] = &["node:crypto", "crypto", "express", "fastify", "hono", "next/server"];
const SAFE_PREFIXES: &[&str] = &["has", "is", "redact", "mask", "sanitize", "scrub"];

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

pub fn split_identifier_words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let current = chars[index];
        if current.is_ascii_uppercase() {
            let start = index;
            index += 1;
            while index < chars.len() && chars[index].is_ascii_uppercase() {
                index += 1;
            }
            if index < chars.len() && chars[index].is_ascii_lowercase() {
                if index - start >= 2 {
                    index -= 1;
                } else {
                    index += 1;
                    while index < chars.len() && chars[index].is_ascii_lowercase() {
                        index += 1;
                    }
                }
            }
            words.push(chars[start..index].iter().collect::<String>().to_lowercase());
        } else if current.is_ascii_lowercase() {
            let start = index;
            index += 1;
            while index < chars.len() && chars[index].is_ascii_lowercase() {
                index += 1;
            }
            words.push(chars[start..index].iter().collect::<String>());
        } else if current.is_ascii_digit() {
            let start = index;
            index += 1;
            while index < chars.len() && chars[index].is_ascii_digit() {
                index += 1;
            }
            words.push(chars[start..index].iter().collect());
        } else {
            index += 1;
        }
    }
    words
}

fn last_word_is(words: &[String], candidates: &[&str]) -> bool {
    words.last().is_some_and(|last| candidates.contains(&last.as_str()))
}

fn last_pair_is(words: &[String], pairs: &[(&str, &str)]) -> bool {
    if words.len() < MIN_PAIR_WORDS {
        return false;
    }
    let pair = (words[words.len() - 2].as_str(), words[words.len() - 1].as_str());
    pairs.contains(&pair)
}

fn safe_first_word(words: &[String]) -> bool {
    words
        .first()
        .is_some_and(|first| SAFE_PREFIXES.contains(&first.as_str()))
}

pub fn is_secret_env_key(name: &str) -> bool {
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
    let words = split_identifier_words(name);
    if words.is_empty() || safe_first_word(&words) {
        return false;
    }
    if last_word_is(&words, AMBIGUOUS_COMPARE_WORDS)
        && words.len() >= MIN_PAIR_WORDS
        && NON_CRYPTO_COMPARE_PREFIXES.contains(&words[words.len() - 2].as_str())
    {
        return false;
    }
    if last_word_is(&words, COMPARISON_SECRET_END_WORDS) || last_word_is(&words, COMPARISON_SECRET_COMPOUNDS) {
        return true;
    }
    last_pair_is(&words, COMPARISON_SECRET_PAIRS)
}

pub fn is_rotation_compare_name(name: &str) -> bool {
    let words = split_identifier_words(name);
    words
        .first()
        .is_some_and(|first| ROTATION_COMPARE_PREFIXES.contains(&first.as_str()))
}

pub fn is_random_secret_context(name: &str) -> bool {
    let words = split_identifier_words(name);
    if words.is_empty() {
        return false;
    }
    if words.iter().any(|word| RANDOM_SECRET_WORDS.contains(&word.as_str())) {
        return true;
    }
    (0..words.len().saturating_sub(1))
        .any(|index| RANDOM_SECRET_PAIRS.contains(&(words[index].as_str(), words[index + 1].as_str())))
}

pub fn error_finding(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Error, message)
}

pub fn warning_finding(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Warning, message)
}

fn imports_server_runtime(parsed: &ParsedFile) -> bool {
    if !SERVER_IMPORT_SPECIFIERS.iter().any(|spec| parsed.text.contains(spec)) {
        return false;
    }
    for statement in parsed.nodes_of(&["import_statement"]) {
        if string_content(parsed, statement.child_by_field_name("source"))
            .is_some_and(|source| SERVER_IMPORT_SPECIFIERS.contains(&source.as_str()))
        {
            return true;
        }
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        if parsed.text_of(call.child_by_field_name("function")) != Some("require") {
            continue;
        }
        let Some(arguments) = call.child_by_field_name("arguments") else {
            continue;
        };
        if arguments.named_child_count() == 0 {
            continue;
        }
        let first = arguments.named_child(0);
        if string_content(parsed, first).is_some_and(|source| SERVER_IMPORT_SPECIFIERS.contains(&source.as_str())) {
            return true;
        }
    }
    false
}

pub fn is_browser_client_file(parsed: &ParsedFile) -> bool {
    let normalized = format!("/{}", parsed.path.replace('\\', "/").trim_start_matches('/'));
    if normalized.ends_with(".tsx") || normalized.ends_with(".jsx") {
        return true;
    }
    if normalized.contains("/api/") || !BROWSER_CLIENT_PATHS.iter().any(|segment| normalized.contains(segment)) {
        return false;
    }
    !imports_server_runtime(parsed)
}
