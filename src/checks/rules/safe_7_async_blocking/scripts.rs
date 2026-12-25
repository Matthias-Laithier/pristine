use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::CHECK_ID;
#[cfg(test)]
pub use super::script_imports::SYNC_FS_METHODS;
use super::script_imports::{script_sync_bindings, sync_methods};
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact};
use crate::checks::definitions::FileVisitor;
use crate::clients::script_calls::ScriptScopes;
use crate::clients::syntax::ancestors;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of};

type Candidates<'a> = Vec<(Node<'a>, &'a str, bool)>;
type CallCounts<'a> = FxHashMap<&'a str, usize>;

pub fn script_method_matches(target: &str, tail: &str, methods: &[&str]) -> bool {
    let target_method = target.split_once('/').map(|(_, method)| method).unwrap_or("");
    if !target_method.contains('/') {
        let method = if tail.is_empty() {
            target_method
        } else if target_method.is_empty() || target_method == "default" {
            tail
        } else {
            ""
        };
        return !tail.contains('.') && methods.contains(&method);
    }
    let qualified = common::binding_target(target, tail);
    let normalized = qualified.replace("/default/", "/");
    let method = normalized.split_once('/').map(|(_, rest)| rest).unwrap_or("");
    methods.contains(&method)
}

fn enclosing_script_function(node: Node<'_>) -> Option<Node<'_>> {
    ancestors(node)
        .into_iter()
        .find(|ancestor| FUNCTION_KINDS.contains(&ancestor.kind()) || ancestor.kind() == "generator_function")
}

fn is_script_async(function: Option<Node<'_>>) -> bool {
    function.is_some_and(crate::checks::boundaries::execution_a::common::async_token)
}

fn script_candidate<'a>(
    parsed: &'a ParsedFile,
    call: Node<'a>,
    bindings: &Bindings,
    call_counts: &mut CallCounts<'a>,
) -> Option<(Node<'a>, &'a str, bool)> {
    let raw = common::text(parsed, call.child_by_field_name("function"));
    let (head, tail) = raw.split_once('.').unwrap_or((raw, ""));
    let target = bindings.get(head)?;
    *call_counts.entry(head).or_default() += 1;
    let module = target.split('/').next().unwrap_or("");
    let methods = sync_methods(module)?;
    if !script_method_matches(target, tail, methods) || !is_script_async(enclosing_script_function(call)) {
        return None;
    }
    Some((call, head, module == "fs" || module == "node:fs"))
}

fn possible_names(parsed: &ParsedFile, candidates: &Candidates<'_>, call_counts: &CallCounts<'_>) -> FxHashSet<String> {
    let heads: FxHashSet<&str> = candidates.iter().map(|(_, head, _)| *head).collect();
    heads
        .into_iter()
        .filter(|head| {
            let accounted = call_counts.get(*head).copied().unwrap_or(0) + 1;
            parsed.text.matches(*head).take(accounted + 1).count() > accounted
        })
        .map(str::to_string)
        .collect()
}

fn script_finding(
    parsed: &ParsedFile,
    call: Node<'_>,
    head: &str,
    is_fs: bool,
    possible: &FxHashSet<String>,
    scopes: &mut ScriptScopes,
) -> Option<Finding> {
    if possible.contains(head) && scopes.is_shadowed(parsed, call, head, false) {
        return None;
    }
    let fix = if is_fs {
        "await a Node fs/promises API"
    } else {
        "await an async Node API"
    };
    Some(common::check_finding!(
        parsed,
        line_of(call),
        Severity::Error,
        format!(
            "'{}' blocks the event loop inside an async function; {fix}",
            compact(parsed, call.child_by_field_name("function"))
        ),
    ))
}

struct ScriptBlockingVisitor<'a> {
    calls: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for ScriptBlockingVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        self.calls.push(node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.calls.is_empty() {
            return;
        }
        let bindings = script_sync_bindings(parsed);
        if bindings.is_empty() {
            return;
        }
        let mut call_counts = FxHashMap::default();
        let candidates: Candidates<'a> = self
            .calls
            .into_iter()
            .filter_map(|call| script_candidate(parsed, call, &bindings, &mut call_counts))
            .collect();
        if candidates.is_empty() {
            return;
        }
        let possible = possible_names(parsed, &candidates, &call_counts);
        let mut scopes = ScriptScopes::new();
        out.extend(
            candidates
                .into_iter()
                .filter_map(|(call, head, is_fs)| script_finding(parsed, call, head, is_fs, &possible, &mut scopes)),
        );
    }
}

pub(super) fn start_script_visitor<'a>(_parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    Some(Box::new(ScriptBlockingVisitor { calls: Vec::new() }))
}
