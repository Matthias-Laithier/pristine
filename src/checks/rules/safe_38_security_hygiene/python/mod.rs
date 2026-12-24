mod env;
mod errors;
mod paths;
mod routes;
mod settings;
mod web;

use std::collections::HashMap;

use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use errors::scan_python_http_errors;

fn needs_python_calls(parsed: &ParsedFile, bindings: &HashMap<String, String>) -> bool {
    let text = &parsed.text;
    text.contains("getenv")
        || text.contains("environ")
        || text.contains("random")
        || text.contains("jwt")
        || text.contains("verify")
        || text.contains("ssl")
        || text.contains("extractall")
        || text.contains("md5")
        || text.contains("sha1")
        || text.contains("set_cookie")
        || bindings.values().any(|value| value.starts_with("random."))
}

fn scan_python_defaults_and_errors(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    calls: &[Node<'_>],
    findings: &mut Vec<Finding>,
) {
    let text = &parsed.text;
    if text.contains("getenv") || text.contains("environ") {
        env::py_env_fallback_findings(parsed, bindings, calls, findings);
    }
    if text.contains("BaseSettings") {
        settings::py_settings_fallback_findings(parsed, bindings, findings);
    }
    if text.contains("HTTPException")
        || text.contains("format_exc")
        || (text.contains("except")
            && ["Response", "jsonify", "make_response"]
                .iter()
                .any(|token| text.contains(token)))
    {
        scan_python_http_errors(parsed, bindings, findings);
    }
}

pub(super) fn scan_python(parsed: &ParsedFile, bindings: &HashMap<String, String>, findings: &mut Vec<Finding>) {
    let calls = if needs_python_calls(parsed, bindings) {
        parsed.nodes_of(&["call"])
    } else {
        Vec::new()
    };
    scan_python_defaults_and_errors(parsed, bindings, &calls, findings);
    routes::scan_python_crypto(parsed, bindings, &calls, findings);
    paths::scan_python_paths(parsed, bindings, findings);
    web::scan_python_web_security(parsed, bindings, &calls, findings);
    findings.sort_by_key(|finding| finding.line);
}
