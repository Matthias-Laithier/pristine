mod env;
mod errors;
mod paths;
mod routes;
mod settings;
mod web;

use std::collections::HashMap;

use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use errors::scan_python_http_errors;

fn scan_python_defaults_and_errors(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let text = &parsed.text;
    if text.contains("getenv") || text.contains("environ") {
        env::py_env_fallback_findings(parsed, bindings, findings);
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
    scan_python_defaults_and_errors(parsed, bindings, findings);
    routes::scan_python_crypto(parsed, bindings, findings);
    paths::scan_python_paths(parsed, bindings, findings);
    web::scan_python_web_security(parsed, bindings, findings);
    findings.sort_by_key(|finding| finding.line);
}
