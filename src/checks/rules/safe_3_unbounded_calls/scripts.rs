use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::CHECK_ID;
use crate::checks::boundaries::execution_a::common::{self, compact_node};
use crate::checks::definitions::FileVisitor;
use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::{BoundedCall, has_unknown_argument};
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::{ParsedFile, line_of, named_children};

const BROWSER_FRAMEWORKS: &[&str] = &[
    "react",
    "react-dom",
    "preact",
    "vue",
    "svelte",
    "solid-js",
    "@angular/core",
];
const BROWSER_ONLY_KEYS: &[&str] = &["credentials", "keepalive", "mode"];
const QUOTES: &[char] = &['\'', '"', '`'];
const AXIOS: &str = "axios";
const AXIOS_FIX: &str = "set timeout in the config, or call an axios.create({ timeout }) instance";
const AXIOS_DEFAULT_TIMEOUT: &str = "axios.defaults.timeout";
const FETCH_FIX: &str = "pass signal: AbortSignal.timeout(<ms>) in the options";

static SCRIPT_CALLS: &[(&str, BoundedCall)] = &[
    script_spec("fetch", "signal", 1, FETCH_FIX),
    script_spec("axios.get", "timeout", 1, AXIOS_FIX),
    script_spec("axios.delete", "timeout", 1, AXIOS_FIX),
    script_spec("axios.head", "timeout", 1, AXIOS_FIX),
    script_spec("axios.options", "timeout", 1, AXIOS_FIX),
    script_spec("axios.post", "timeout", 2, AXIOS_FIX),
    script_spec("axios.put", "timeout", 2, AXIOS_FIX),
    script_spec("axios.patch", "timeout", 2, AXIOS_FIX),
    script_spec("axios.request", "timeout", 0, AXIOS_FIX),
];

const fn script_spec(
    name: &'static str,
    bound: &'static str,
    position: usize,
    fix: &'static str,
) -> (&'static str, BoundedCall) {
    (
        name,
        BoundedCall {
            bound,
            position: Some(position),
            severity: Severity::Warning,
            fix,
        },
    )
}

fn is_browser_module(module: &str) -> bool {
    BROWSER_FRAMEWORKS.iter().any(|framework| {
        module
            .strip_prefix(framework)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    })
}

fn is_require_browser(parsed: &ParsedFile, call: Node<'_>) -> bool {
    if common::text(parsed, call.child_by_field_name("function")) != "require" {
        return false;
    }
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    named_children(arguments)
        .first()
        .and_then(|argument| string_content(parsed, Some(*argument)))
        .is_some_and(|module| is_browser_module(&module))
}

fn is_browser_code(parsed: &ParsedFile) -> bool {
    let first = named_children(parsed.root())
        .into_iter()
        .find(|child| child.kind() != "comment");
    let directive = first.filter(|child| child.kind() == "expression_statement" && child.named_child_count() > 0);
    let directive = directive.and_then(|child| named_children(child).into_iter().next());
    if string_content(parsed, directive).as_deref() == Some("use client") || !parsed.nodes_of(JSX_KINDS).is_empty() {
        return true;
    }
    if parsed
        .nodes_of(&["import_statement"])
        .into_iter()
        .filter_map(|node| string_content(parsed, node.child_by_field_name("source")))
        .any(|module| is_browser_module(&module))
    {
        return true;
    }
    parsed.text.contains("require")
        && parsed
            .nodes_of(&["call_expression"])
            .into_iter()
            .any(|call| is_require_browser(parsed, call))
}

fn script_call(callee: &str, arguments: &[Node<'_>]) -> Option<BoundedCall> {
    if callee == AXIOS {
        let position = usize::from(arguments.first().is_some_and(|argument| argument.kind() != "object"));
        return Some(BoundedCall {
            bound: "timeout",
            position: Some(position),
            severity: Severity::Warning,
            fix: AXIOS_FIX,
        });
    }
    SCRIPT_CALLS
        .iter()
        .find(|(name, _)| *name == callee)
        .map(|(_, call)| *call)
}

fn lacks_bound(parsed: &ParsedFile, arguments: &[Node<'_>], call: BoundedCall) -> bool {
    let position = call.position.unwrap_or(0);
    let Some(config) = arguments.get(position).copied() else {
        return true;
    };
    if config.kind() != "object" {
        return false;
    }
    let keys: FxHashSet<String> = named_children(config)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .map(|child| {
            let holder = child.child_by_field_name("key").unwrap_or(child);
            parsed.node_text(holder).trim_matches(QUOTES).to_string()
        })
        .collect();
    !keys.contains(call.bound)
        && !keys.iter().any(|key| BROWSER_ONLY_KEYS.contains(&key.as_str()))
        && !keys.iter().any(|key| key.starts_with("..."))
}

fn unknown_or_relative(parsed: &ParsedFile, arguments: &[Node<'_>]) -> bool {
    arguments.is_empty()
        || has_unknown_argument(arguments)
        || common::text(parsed, arguments.first().copied())
            .trim_start_matches(QUOTES)
            .starts_with('/')
}

fn script_finding(parsed: &ParsedFile, node: Node<'_>, has_axios_default: bool) -> Option<Finding> {
    let callee = compact_node(parsed, node.child_by_field_name("function").unwrap_or(node));
    if callee != AXIOS && !SCRIPT_CALLS.iter().any(|(name, _)| *name == callee) {
        return None;
    }
    if has_axios_default && (callee == AXIOS || callee.starts_with("axios.")) {
        return None;
    }
    let arguments: Vec<Node<'_>> = named_children(node.child_by_field_name("arguments")?)
        .into_iter()
        .filter(|argument| argument.kind() != "comment")
        .collect();
    if unknown_or_relative(parsed, &arguments) {
        return None;
    }
    let call = script_call(&callee, &arguments)?;
    if !lacks_bound(parsed, &arguments, call) {
        return None;
    }
    Some(common::check_finding!(
        parsed,
        line_of(node),
        call.severity,
        format!("'{callee}' runs without a timeout or deadline; {}", call.fix),
    ))
}

struct ScriptUnboundedVisitor {
    has_axios_default: bool,
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for ScriptUnboundedVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(hit) = script_finding(parsed, node, self.has_axios_default) {
            self.findings.push(hit);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

pub(super) fn start_script_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if is_browser_code(parsed) {
        return None;
    }
    Some(Box::new(ScriptUnboundedVisitor {
        has_axios_default: parsed.text.contains(AXIOS_DEFAULT_TIMEOUT),
        findings: Vec::new(),
    }))
}
