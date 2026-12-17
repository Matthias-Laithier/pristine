use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::super::common::{SCRIPT_FUNCTION_KINDS, children, finding, unwrap_parens};
use super::CHECK_ID;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::parsing::{line_of, top_level_statements};

const CALLBACK_KINDS: &[&str] = &["arrow_function", "function_expression"];
const DECL_KINDS: &[&str] = &["lexical_declaration", "variable_declaration"];
const REGEX_METHODS: &[&str] = &["test", "exec"];
const FOREACH_MSG: &str = "forEach ignores returned promises; use for..of or bounded concurrency";
const PROMISE_MSG: &str = "async Promise executor swallows rejections; use an async function directly";
const SILENT_CATCH_MSG: &str = "silent .catch() swallows async rejections; log, handle, or propagate the error";

fn is_async_callback(node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let target = unwrap_parens(node);
    CALLBACK_KINDS.contains(&target.kind())
        && (0..target.child_count()).any(|index| target.child(index).is_some_and(|child| child.kind() == "async"))
}

fn first_arg(node: Node<'_>) -> Option<Node<'_>> {
    let arguments = node.child_by_field_name("arguments")?;
    (arguments.named_child_count() > 0)
        .then(|| arguments.named_child(0))
        .flatten()
}

fn is_stateful_regex(parsed: &ParsedFile, value: Node<'_>) -> bool {
    let target = unwrap_parens(value);
    if target.kind() == "regex" {
        let flags = target
            .child_by_field_name("flags")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        return flags.contains(['g', 'y']);
    }
    if target.kind() != "new_expression"
        || target
            .child_by_field_name("constructor")
            .map(|node| parsed.node_text(node))
            != Some("RegExp")
    {
        return false;
    }
    let Some(arguments) = target.child_by_field_name("arguments") else {
        return false;
    };
    if arguments.named_child_count() < 2 {
        return false;
    }
    let Some(flags_arg) = arguments.named_child(1) else {
        return false;
    };
    if flags_arg.kind() != "string" {
        return false;
    }
    parsed.node_text(flags_arg).contains(['g', 'y'])
}

fn stateful_decl_name<'text>(parsed: &'text ParsedFile, decl: Node<'_>) -> Option<&'text str> {
    if decl.kind() != "variable_declarator" {
        return None;
    }
    let name = decl.child_by_field_name("name")?;
    let value = decl.child_by_field_name("value")?;
    if name.kind() != "identifier" || !is_stateful_regex(parsed, value) {
        return None;
    }
    Some(parsed.node_text(name))
}

fn module_stateful_regexes<'text>(parsed: &'text ParsedFile) -> FxHashSet<&'text str> {
    let mut names = FxHashSet::default();
    for statement in top_level_statements(parsed) {
        if !DECL_KINDS.contains(&statement.kind()) {
            continue;
        }
        for declaration in children(statement) {
            if let Some(name) = stateful_decl_name(parsed, declaration) {
                names.insert(name);
            }
        }
    }
    names
}

fn inside_function(node: Node<'_>) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if SCRIPT_FUNCTION_KINDS.contains(&current.kind()) {
            return true;
        }
        parent = current.parent();
    }
    false
}

fn foreach_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("forEach") || !parsed.text.contains("async") {
        return findings;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression"
            || function
                .child_by_field_name("property")
                .map(|node| parsed.node_text(node))
                != Some("forEach")
            || !is_async_callback(first_arg(call))
        {
            continue;
        }
        findings.push(finding(parsed, CHECK_ID, line_of(call), Severity::Error, FOREACH_MSG));
    }
    findings
}

fn promise_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("Promise") || !parsed.text.contains("async") {
        return findings;
    }
    for expression in parsed.nodes_of(&["new_expression"]) {
        if expression
            .child_by_field_name("constructor")
            .map(|node| parsed.node_text(node))
            != Some("Promise")
            || !is_async_callback(first_arg(expression))
        {
            continue;
        }
        findings.push(finding(
            parsed,
            CHECK_ID,
            line_of(expression),
            Severity::Error,
            PROMISE_MSG,
        ));
    }
    findings
}

fn regex_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains("test") && !parsed.text.contains("exec") {
        return findings;
    }
    let stateful = module_stateful_regexes(parsed);
    if stateful.is_empty() {
        return findings;
    }
    let mut seen = FxHashSet::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression" {
            continue;
        }
        let Some(property) = function.child_by_field_name("property") else {
            continue;
        };
        let method = parsed.node_text(property);
        let Some(object) = function.child_by_field_name("object") else {
            continue;
        };
        if !REGEX_METHODS.contains(&method) || object.kind() != "identifier" {
            continue;
        }
        let name = parsed.node_text(object);
        if !stateful.contains(name) || !inside_function(call) {
            continue;
        }
        let line = line_of(call);
        if !seen.insert((name, line)) {
            continue;
        }
        findings.push(finding(
            parsed,
            CHECK_ID,
            line,
            Severity::Error,
            format!(
                "module-level /g or /y RegExp '{name}' mutates lastIndex across calls; use matchAll() or a local RegExp"
            ),
        ));
    }
    findings
}

fn is_silent_catch_handler(node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    let target = unwrap_parens(node);
    if !CALLBACK_KINDS.contains(&target.kind()) {
        return false;
    }
    let Some(body) = target.child_by_field_name("body") else {
        return false;
    };
    body.kind() == "statement_block" && !children(body).into_iter().any(|child| child.kind() != "comment")
}

fn silent_catch_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if !parsed.text.contains(".catch(") {
        return findings;
    }
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "member_expression"
            || function
                .child_by_field_name("property")
                .map(|node| parsed.node_text(node))
                != Some("catch")
        {
            continue;
        }
        if function
            .child_by_field_name("object")
            .map(|node| parsed.node_text(node))
            .is_some_and(|object| object.contains("import("))
        {
            continue;
        }
        if is_silent_catch_handler(first_arg(call)) {
            findings.push(finding(
                parsed,
                CHECK_ID,
                line_of(call),
                Severity::Warning,
                SILENT_CATCH_MSG,
            ));
        }
    }
    findings
}

pub(super) fn runtime_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = foreach_findings(parsed);
    findings.extend(promise_findings(parsed));
    findings.extend(regex_findings(parsed));
    findings.extend(silent_catch_findings(parsed));
    findings
}
