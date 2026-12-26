use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::CHECK_ID;
use super::python_calls::{
    HTTP_IMPORT_ROOTS, PYTHON_KNOWN_ROOTS, client_spec, has_any_bound, has_external_bound, is_http_receiver,
    is_httpx_call, is_interactive_launch,
};
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact, keyword_values};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::Finding;
use crate::syntax::python_calls::{HTTP_METHODS, KEYWORD_TIMEOUT};
use crate::syntax::{ParsedFile, line_of, named_children};

fn has_explicit_none_timeout(
    parsed: &ParsedFile,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    has_http_import: bool,
) -> bool {
    let is_httpx = is_httpx_call(qualified);
    let is_client_method = callee.contains('.')
        && HTTP_METHODS.contains(&common::tail(callee))
        && (has_http_import || is_http_receiver(callee));
    if !is_httpx && !is_client_method {
        return false;
    }
    keyword_values(parsed, arguments)
        .get("timeout")
        .is_some_and(|value| common::is_none_node(parsed, *value))
}

fn violation(
    parsed: &ParsedFile,
    node: Node<'_>,
    callee: &str,
    qualified: &str,
    arguments: &[Node<'_>],
    has_http_import: bool,
    check_none_timeout: bool,
) -> Option<Finding> {
    let call = if let Some(call) = crate::syntax::python_calls::external_call(qualified) {
        (!has_external_bound(parsed, arguments, call) && !is_interactive_launch(parsed, qualified, arguments))
            .then_some(call)
    } else if let Some((bounds, call)) = client_spec(qualified) {
        (!has_any_bound(parsed, qualified, arguments, bounds)).then_some(call)
    } else if check_none_timeout {
        (!arguments.is_empty() && has_explicit_none_timeout(parsed, callee, qualified, arguments, has_http_import))
            .then_some(KEYWORD_TIMEOUT)
    } else {
        None
    }?;
    Some(common::check_finding!(
        parsed,
        line_of(node),
        call.severity,
        format!("'{callee}' runs without a timeout or deadline; {}", call.fix),
    ))
}

fn call_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    known: &Bindings,
    has_http_import: bool,
    check_none: bool,
) -> Option<Finding> {
    let callee = compact(parsed, node.child_by_field_name("function"));
    let qualified = common::qualified(&callee, known).unwrap_or_default();
    let none_candidate = check_none
        && (is_httpx_call(&qualified) || (callee.contains('.') && HTTP_METHODS.contains(&common::tail(&callee))));
    if crate::syntax::python_calls::external_call(&qualified).is_none()
        && client_spec(&qualified).is_none()
        && !none_candidate
    {
        return None;
    }
    let arguments = named_children(node.child_by_field_name("arguments")?);
    violation(
        parsed,
        node,
        &callee,
        &qualified,
        &arguments,
        has_http_import,
        none_candidate,
    )
}

struct PythonUnboundedVisitor<'a> {
    check_none: bool,
    calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for PythonUnboundedVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        self.calls.push(node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.calls.is_empty() {
            return;
        }
        let bindings = common::python_bindings(parsed);
        let roots: FxHashSet<&str> = bindings
            .values()
            .map(|target| target.split('.').next().unwrap_or(""))
            .collect();
        if !self.check_none && !roots.iter().any(|root| PYTHON_KNOWN_ROOTS.contains(root)) {
            return;
        }
        let has_http_import = roots.iter().any(|root| HTTP_IMPORT_ROOTS.contains(root));
        let known: Bindings = bindings
            .iter()
            .filter(|(_, target)| {
                let root = target.split('.').next().unwrap_or("");
                PYTHON_KNOWN_ROOTS.contains(root) || (self.check_none && root == "httpx")
            })
            .map(|(name, target)| (name.clone(), target.clone()))
            .collect();
        for node in self.calls {
            if let Some(hit) = call_finding(parsed, node, &known, has_http_import, self.check_none) {
                out.push(hit);
            }
        }
    }
}

pub(super) fn start_python_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let check_none = parsed.text.contains("timeout") && parsed.text.contains("None");
    Some(Box::new(PythonUnboundedVisitor {
        check_none,
        calls: Vec::new(),
    }))
}
