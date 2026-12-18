use tree_sitter::Node;

use super::super::has_identifier;
use super::{Bindings, EVALUATING_BUILTINS, call_injection, scan_eval_only};
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::{ParsedFile, line_of, named_children};

const EXEC_MODULE_TOKENS: &[(&str, &[&str])] = &[
    ("os", &["system", "popen"]),
    ("subprocess", &["shell", "output"]),
    ("asyncio", &["create_subprocess_shell"]),
    ("pickle", &["load"]),
    ("yaml", &["load"]),
];
const EXEC_FIRST_CHARS: &[u8] = b"osapy";

fn imported_exec_targets<'tree>(parsed: &'tree ParsedFile) -> Vec<Node<'tree>> {
    let mut targets: Vec<Node<'tree>> = Vec::new();
    for statement in parsed.nodes_of(&["import_statement"]) {
        if statement.named_child_count() != 1 {
            targets.extend(parsed.child_nodes_by_field(statement, "name"));
            continue;
        }
        if let Some(child) = statement.named_child(0) {
            targets.push(child.child_by_field_name("name").unwrap_or(child));
        }
    }
    for statement in parsed.nodes_of(&["import_from_statement"]) {
        targets.extend(statement.child_by_field_name("module_name"));
    }
    targets
}

fn exec_module_used(text: &str, head: &str) -> bool {
    EXEC_MODULE_TOKENS
        .iter()
        .any(|(module, tokens)| *module == head && tokens.iter().any(|token| text.contains(token)))
}

fn active_exec_modules(parsed: &ParsedFile) -> Vec<String> {
    let text = &parsed.text;
    let is_ascii = parsed.is_ascii();
    let mut heads: Vec<String> = Vec::new();
    for target in imported_exec_targets(parsed) {
        if is_ascii && !EXEC_FIRST_CHARS.contains(&text.as_bytes()[target.start_byte()]) {
            continue;
        }
        let head = parsed
            .text_of(Some(target))
            .unwrap_or("")
            .split('.')
            .next()
            .unwrap_or("");
        if !head.is_empty() && !heads.contains(&head.to_string()) {
            heads.push(head.to_string());
        }
    }
    heads.retain(|head| exec_module_used(text, head));
    heads
}

fn exec_token_present(text: &str, module: &str, token: &str) -> bool {
    match (module, token) {
        ("subprocess", "output") | ("pickle", "load") | ("yaml", "load") => text.contains(token),
        _ => has_identifier(text, token),
    }
}

pub(super) fn may_scan_execution(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    has_identifier(text, "eval")
        || has_identifier(text, "exec")
        || EXEC_MODULE_TOKENS.iter().any(|(module, tokens)| {
            has_identifier(text, module) && tokens.iter().any(|token| exec_token_present(text, module, token))
        })
}

fn exec_scope(parsed: &ParsedFile) -> Option<(Bindings, Bindings, Vec<u8>)> {
    let active = active_exec_modules(parsed);
    if active.is_empty() {
        return None;
    }
    let full = import_bindings(parsed);
    let scoped: Bindings = full
        .iter()
        .filter(|(_, target)| {
            active
                .iter()
                .any(|module| target.split('.').next() == Some(module.as_str()))
        })
        .map(|(name, target)| (name.clone(), target.clone()))
        .collect();
    if scoped.is_empty() {
        return None;
    }
    let mut first_chars: Vec<u8> = scoped
        .keys()
        .filter_map(|name| name.as_bytes().first().copied())
        .collect();
    first_chars.push(b'e');
    Some((full, scoped, first_chars))
}

fn qualified_exec_callee(parsed: &ParsedFile, node: Node<'_>, scoped: &Bindings) -> Option<(String, String)> {
    let function = node.named_child(0)?;
    let callee: String = parsed
        .text_of(Some(function))
        .unwrap_or("")
        .split_whitespace()
        .collect();
    let qualified = qualified_callee(&callee, scoped).unwrap_or_default();
    Some((callee, qualified))
}

pub(super) fn scan_execution(parsed: &ParsedFile, calls: &[Node<'_>], out: &mut Vec<(usize, String)>) {
    if calls.is_empty() {
        return;
    }
    let Some((full, scoped, first_chars)) = exec_scope(parsed) else {
        return scan_eval_only(parsed, calls, out);
    };
    let text = &parsed.text;
    let is_ascii = parsed.is_ascii();
    for node in calls.iter().copied() {
        if is_ascii && !first_chars.contains(&text.as_bytes()[node.start_byte()]) {
            continue;
        }
        let Some((callee, qualified)) = qualified_exec_callee(parsed, node, &scoped) else {
            continue;
        };
        let builtin = EVALUATING_BUILTINS.contains(&callee.as_str()) && !full.contains_key(&callee);
        if qualified.is_empty() && !builtin {
            continue;
        }
        let Some(arguments) = node.child_by_field_name("arguments") else {
            continue;
        };
        if let Some(message) = call_injection(parsed, &callee, &qualified, &named_children(arguments), &full) {
            out.push((line_of(node), message));
        }
    }
}
