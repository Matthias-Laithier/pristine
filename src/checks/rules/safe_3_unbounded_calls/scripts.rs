use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::CHECK_ID;
use super::script_browser::is_browser_code;
use crate::checks::boundaries::execution_a::common::{self, compact_node};
use crate::checks::definitions::FileVisitor;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::{BoundedCall, has_unknown_argument};
use crate::syntax::{ParsedFile, line_of, named_children};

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

fn is_script_candidate(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let callee = compact_node(parsed, node.child_by_field_name("function").unwrap_or(node));
    callee == AXIOS || SCRIPT_CALLS.iter().any(|(name, _)| *name == callee)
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

struct ScriptUnboundedVisitor<'a> {
    has_axios_default: bool,
    candidates: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for ScriptUnboundedVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if is_script_candidate(parsed, node) {
            self.candidates.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        if self.candidates.is_empty() || is_browser_code(parsed) {
            return;
        }
        out.extend(
            self.candidates
                .into_iter()
                .filter_map(|n| script_finding(parsed, n, self.has_axios_default)),
        );
    }
}

pub(super) fn start_script_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    Some(Box::new(ScriptUnboundedVisitor {
        has_axios_default: parsed.text.contains(AXIOS_DEFAULT_TIMEOUT),
        candidates: Vec::new(),
    }))
}
