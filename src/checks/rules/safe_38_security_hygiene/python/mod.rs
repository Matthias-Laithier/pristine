mod env;
mod errors;
mod paths;
mod routes;
mod settings;
mod web;

use std::collections::HashMap;
use std::sync::LazyLock;

use aho_corasick::AhoCorasick;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use errors::scan_python_http_errors;

const PY_PATTERNS: &[&str] = &[
    "getenv",
    "environ",
    "BaseSettings",
    "HTTPException",
    "format_exc",
    "except",
    "Response",
    "jsonify",
    "make_response",
    "random",
    "jwt",
    "verify",
    "ssl",
    "extractall",
    "md5",
    "sha1",
    "set_cookie",
];

const GETENV: u32 = 1 << 0;
const ENVIRON: u32 = 1 << 1;
const BASE_SETTINGS: u32 = 1 << 2;
const HTTP_EXC: u32 = 1 << 3;
const FORMAT_EXC: u32 = 1 << 4;
const EXCEPT: u32 = 1 << 5;
const RESPONSE: u32 = 1 << 6;
const JSONIFY: u32 = 1 << 7;
const MAKE_RESPONSE: u32 = 1 << 8;
const CALL_MASK: u32 = GETENV | ENVIRON | (0b1111_1111 << 9);

static PY_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| AhoCorasick::new(PY_PATTERNS).ok());

fn python_hints(text: &str) -> u32 {
    let mut bits = 0u32;
    if let Some(ac) = PY_AC.as_ref() {
        for mat in ac.find_overlapping_iter(text) {
            bits |= 1u32 << mat.pattern().as_usize();
        }
        return bits;
    }
    for (idx, pat) in PY_PATTERNS.iter().enumerate() {
        bits |= u32::from(text.contains(pat)) << idx;
    }
    bits
}

fn scan_python_defaults_and_errors(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    calls: &[Node<'_>],
    bits: u32,
    findings: &mut Vec<Finding>,
) {
    if bits & (GETENV | ENVIRON) != 0 {
        env::py_env_fallback_findings(parsed, bindings, calls, findings);
    }
    if bits & BASE_SETTINGS != 0 {
        settings::py_settings_fallback_findings(parsed, bindings, findings);
    }
    let has_error_resp = bits & EXCEPT != 0 && bits & (RESPONSE | JSONIFY | MAKE_RESPONSE) != 0;
    if bits & (HTTP_EXC | FORMAT_EXC) != 0 || has_error_resp {
        scan_python_http_errors(parsed, bindings, findings);
    }
}

pub(super) fn scan_python(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    let bits = python_hints(&parsed.text);
    let needs_calls = bits & CALL_MASK != 0 || bindings.values().any(|value| value.starts_with("random."));
    let calls = if needs_calls {
        parsed.nodes_of(&["call"])
    } else {
        Vec::new()
    };
    scan_python_defaults_and_errors(parsed, bindings, &calls, bits, findings);
    routes::scan_python_crypto(parsed, bindings, &calls, findings);
    paths::scan_python_paths(parsed, bindings, findings);
    web::scan_python_web_security(parsed, bindings, &calls, findings);
    findings.sort_by_key(|finding| finding.line);
}
