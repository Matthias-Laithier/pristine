use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::boundaries::execution_a::common::{self, Bindings};
use crate::checks::definitions::FileVisitor;
use crate::clients::script_calls::{ScriptScopes, script_bindings};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of};

const SCRIPT_ASYNC_PREFIXES: &[&str] = &[
    "axios",
    "node-fetch",
    "undici",
    "fs/promises",
    "node:fs/promises",
    "timers/promises",
    "node:timers/promises",
];
const HTTP_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head", "options", "request"];
const FS_METHODS: &[&str] = &[
    "readFile",
    "writeFile",
    "appendFile",
    "readdir",
    "stat",
    "lstat",
    "access",
    "unlink",
    "mkdir",
    "rm",
    "rename",
    "copyFile",
    "open",
];

fn is_known_operation(parsed: &ParsedFile, call: Node<'_>, bindings: &Bindings, scopes: &mut ScriptScopes) -> bool {
    let callee = common::text(parsed, call.child_by_field_name("function"));
    let (head, tail) = callee.split_once('.').unwrap_or((callee, ""));
    let Some(binding) = bindings.get(head) else {
        return false;
    };
    let target = common::binding_target(binding, tail);
    let normalized = target.replace("/default/", "/");
    let fs_method = normalized
        .strip_prefix("fs/promises/")
        .or_else(|| normalized.strip_prefix("node:fs/promises/"));
    let timer_method = normalized
        .strip_prefix("timers/promises/")
        .or_else(|| normalized.strip_prefix("node:timers/promises/"));
    let known = matches!(normalized.as_str(), "node-fetch/default" | "undici/fetch")
        || fs_method.is_some_and(|method| FS_METHODS.contains(&method))
        || timer_method.is_some_and(|method| matches!(method, "setTimeout" | "setImmediate"))
        || target == "axios/default"
        || (normalized.starts_with("axios/")
            && HTTP_METHODS.contains(&normalized.strip_prefix("axios/").unwrap_or("")));
    known && !scopes.is_shadowed(parsed, call, head, false)
}

fn operation_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
) -> Option<Finding> {
    if call.kind() != "call_expression" || !is_known_operation(parsed, call, bindings, scopes) {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!(
            "'{}(...)' drops a known asynchronous operation; await, return, or retain and handle its promise",
            common::compact(parsed, call.child_by_field_name("function"))
        ),
    ))
}

struct ScriptTaskVisitor<'a> {
    statements: Vec<Node<'a>>,
}

fn collect_statement_findings(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &Bindings,
    scopes: &mut ScriptScopes,
    out: &mut Vec<Finding>,
) {
    let mut cursor = node.walk();
    for call in node.named_children(&mut cursor) {
        if let Some(finding) = operation_finding(parsed, call, bindings, scopes) {
            out.push(finding);
        }
    }
}

impl<'a> FileVisitor<'a> for ScriptTaskVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        self.statements.push(node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.statements.is_empty() {
            return;
        }
        let bindings: Bindings = script_bindings(parsed)
            .into_iter()
            .filter(|(_, target)| SCRIPT_ASYNC_PREFIXES.iter().any(|prefix| target.starts_with(prefix)))
            .collect();
        if bindings.is_empty() {
            return;
        }
        let mut scopes = ScriptScopes::new();
        for node in self.statements {
            collect_statement_findings(parsed, node, &bindings, &mut scopes, out);
        }
    }
}

pub(super) fn start_script_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let may_match = parsed.text.contains("import")
        && (parsed.text.contains("axios")
            || parsed.text.contains("node-fetch")
            || parsed.text.contains("undici")
            || parsed.text.contains("promises"));
    may_match.then(|| Box::new(ScriptTaskVisitor { statements: Vec::new() }) as Box<dyn FileVisitor<'a> + 'a>)
}
