use tree_sitter::Node;

use super::{CHECK_ID, TLS_FIX};
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact, text, unwrapped};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::{ParsedFile, line_of};

const TLS_KEYWORDS: &[&str] = &["verify", "ssl"];
const TLS_ROOTS: &[&str] = &["httpx", "requests", "aiohttp", "urllib", "urllib3", "ssl"];
const CONNECTORS: &[&str] = &["Client", "AsyncClient", "Session", "ClientSession", "TCPConnector"];
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const PARENS: &[&str] = &["parenthesized_expression"];

pub(super) fn has_tls_imports(bindings: &Bindings) -> bool {
    bindings
        .values()
        .any(|target| TLS_ROOTS.contains(&target.split('.').next().unwrap_or("")))
}

fn is_tls_call(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings, has_tls: bool) -> bool {
    let raw = compact(parsed, call.child_by_field_name("function"));
    let qualified = common::qualified(&raw, bindings).unwrap_or_else(|| raw.clone());
    let tail = common::tail(&raw);
    TLS_ROOTS.contains(&qualified.split('.').next().unwrap_or(""))
        || CONNECTORS.contains(&tail)
        || (has_tls && HTTP_METHODS.contains(&tail))
}

pub(super) fn tls_finding(
    parsed: &ParsedFile,
    keyword: Node<'_>,
    bindings: &Bindings,
    has_tls: bool,
) -> Option<Finding> {
    let name = text(parsed, keyword.child_by_field_name("name"));
    let value = unwrapped(keyword.child_by_field_name("value"), PARENS)?;
    if !TLS_KEYWORDS.contains(&name) || value.kind() != "false" {
        return None;
    }
    let stops = ["call", "expression_statement", "function_definition"];
    let call = ancestors(keyword)
        .into_iter()
        .find(|ancestor| stops.contains(&ancestor.kind()))
        .filter(|ancestor| ancestor.kind() == "call")?;
    if !is_tls_call(parsed, call, bindings, has_tls) {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(keyword),
        Severity::Error,
        format!("disables TLS certificate verification ('{name}=False'); {TLS_FIX}"),
    ))
}
