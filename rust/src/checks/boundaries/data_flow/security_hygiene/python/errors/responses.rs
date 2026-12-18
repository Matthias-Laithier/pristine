use std::collections::HashMap;

use tree_sitter::Node;

use super::super::super::error_finding;
use super::context::{
    embeds_exception_var, enclosing_except_context, has_format_exc, has_repr_of_exc, http_exception_args,
    is_5xx_status, response_status,
};
use crate::checks::boundaries::data_flow::common::push_line;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;

const HTTP_RESPONSE_TYPES: &[&str] = &[
    "JSONResponse",
    "Response",
    "PlainTextResponse",
    "HTMLResponse",
    "jsonify",
    "make_response",
];
const ERROR_EXPOSURE_FIX: &str = "return a generic error message and log full exception details server-side";

fn http_exception_exposure(parsed: &ParsedFile, call: Node<'_>, bindings: &HashMap<String, String>) -> Option<Finding> {
    let (status_node, detail) = http_exception_args(parsed, call);
    let detail = detail?;
    let (exc_vars, in_broad) = enclosing_except_context(parsed, call);
    let exposed = has_format_exc(parsed, detail, bindings)
        || has_repr_of_exc(parsed, detail, &exc_vars)
        || ((is_5xx_status(parsed, status_node) || in_broad) && embeds_exception_var(parsed, detail, &exc_vars));
    let message = format!("exposes raw exception details in HTTPException; {ERROR_EXPOSURE_FIX}");
    exposed.then(|| error_finding(parsed, call, message))
}

fn response_exposure(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &HashMap<String, String>,
    tail: &str,
) -> Option<Finding> {
    if has_format_exc(parsed, call, bindings) {
        let message = format!("exposes raw traceback in '{tail}'; {ERROR_EXPOSURE_FIX}");
        return Some(error_finding(parsed, call, message));
    }
    let (exc_vars, in_broad) = enclosing_except_context(parsed, call);
    let is_5xx = is_5xx_status(parsed, response_status(parsed, call));
    let exposed = has_repr_of_exc(parsed, call, &exc_vars)
        || ((is_5xx || in_broad) && embeds_exception_var(parsed, call, &exc_vars));
    let message = format!("exposes raw exception details in '{tail}'; {ERROR_EXPOSURE_FIX}");
    exposed.then(|| error_finding(parsed, call, message))
}

fn http_call_exposure(parsed: &ParsedFile, call: Node<'_>, bindings: &HashMap<String, String>) -> Option<Finding> {
    let callee = callee_of(&parsed.text, call);
    let tail = callee.rsplit('.').next().unwrap_or("");
    if tail == "HTTPException" {
        return http_exception_exposure(parsed, call, bindings);
    }
    if !HTTP_RESPONSE_TYPES.contains(&tail) {
        return None;
    }
    response_exposure(parsed, call, bindings, tail)
}

pub(crate) fn scan_python_http_errors(
    parsed: &ParsedFile,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    if !parsed.text.contains("format_exc") && !parsed.text.contains("except") {
        return;
    }
    let mut reported: Vec<usize> = Vec::new();
    for call in parsed.nodes_of(&["call"]) {
        if let Some(finding) = http_call_exposure(parsed, call, bindings) {
            push_line(findings, &mut reported, finding);
        }
    }
}
