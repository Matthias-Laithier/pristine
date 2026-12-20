use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{SCRIPT_EMPTY_FIX, Weakness, fast_callee, finding, has_identifier, is_guarded, recorded};
use super::script_evidence::{
    HelperSpans, MatcherChain, ScriptEvidence, ScriptScan, Span, candidate_script_helpers, script_call_kind,
};
use crate::checks::testing::suite_b::script_scopes;
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const SCRIPT_GUARD_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
];

fn is_existence_matcher(chain: &MatcherChain<'_>) -> bool {
    (matches!(chain.last, "toBeDefined" | "toBeTruthy") && !chain.negated)
        || (matches!(chain.last, "toBeNull" | "toBeUndefined" | "toBeFalsy") && chain.negated)
}

fn is_existence_expect(parsed: &ParsedFile, call: Node<'_>, chain: &MatcherChain<'_>) -> bool {
    if is_existence_matcher(chain) {
        return true;
    }
    if !matches!(chain.last, "toEqual" | "toStrictEqual" | "toMatchObject") {
        return false;
    }
    let outer = std::iter::successors(call.parent(), |current| current.parent())
        .find(|current| current.kind() == "call_expression")
        .and_then(|outer| outer.child_by_field_name("arguments"));
    outer.is_some_and(|arguments| {
        arguments.named_child_count() == 1
            && arguments
                .named_child(0)
                .is_some_and(|argument| parsed.node_text(argument) == "expect.anything()")
    })
}

fn is_mock_matcher(chain: &MatcherChain<'_>) -> bool {
    chain.last.starts_with("toHaveBeenCalled") || chain.last.starts_with("toBeCalled")
}

struct CallbackEvidence<'a, 'tree> {
    expects: &'a [(Node<'tree>, MatcherChain<'tree>)],
    others: &'a [Node<'tree>],
    locals: Vec<Node<'tree>>,
}

impl<'a, 'tree> CallbackEvidence<'a, 'tree> {
    fn read(evidence: &'a ScriptEvidence<'tree>, id: usize) -> Self {
        let locals = recorded(&evidence.callback_local_calls, id)
            .iter()
            .filter(|(_, name)| evidence.asserting_locals.contains(name.as_ref()))
            .map(|(node, _)| *node)
            .collect();
        Self {
            expects: recorded(&evidence.callback_expects, id),
            others: recorded(&evidence.callback_other_nodes, id),
            locals,
        }
    }

    fn weakness(&self, parsed: &ParsedFile) -> Option<Weakness> {
        let has_other = !self.others.is_empty() || !self.locals.is_empty();
        if self.expects.is_empty() {
            return (!has_other).then_some(Weakness::Empty);
        }
        if has_other {
            return None;
        }
        if self
            .expects
            .iter()
            .all(|(call, chain)| is_existence_expect(parsed, *call, chain))
        {
            return Some(Weakness::Existence);
        }
        self.expects
            .iter()
            .all(|(_, chain)| is_mock_matcher(chain))
            .then_some(Weakness::Mock)
    }

    fn all_guarded(&self, parsed: &ParsedFile, owner: usize) -> bool {
        self.expects
            .iter()
            .map(|(node, _)| *node)
            .chain(self.others.iter().copied())
            .chain(self.locals.iter().copied())
            .all(|node| is_guarded(parsed, node, owner, SCRIPT_GUARD_KINDS))
    }
}

fn evaluate_script_callback(parsed: &ParsedFile, callback: Node<'_>, evidence: &ScriptEvidence<'_>) -> Option<Finding> {
    let callback_evidence = CallbackEvidence::read(evidence, callback.id());
    let weakness = callback_evidence.weakness(parsed).or_else(|| {
        callback_evidence
            .all_guarded(parsed, callback.id())
            .then_some(Weakness::Guarded)
    })?;
    Some(finding(
        parsed,
        callback,
        weakness.severity(),
        weakness.message(None, SCRIPT_EMPTY_FIX),
    ))
}

fn may_resolve_test(parsed: &ParsedFile) -> bool {
    let name = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !script_scopes::is_test_suffix(name) {
        return false;
    }
    let mut globals: FxHashSet<&str> = script_scopes::TEST_NAMES.iter().copied().collect();
    if parsed.text.contains("import") && imports_resolve_framework(parsed, &mut globals) {
        return true;
    }
    globals.iter().any(|name| has_identifier(&parsed.text, name))
}

fn imports_resolve_framework(parsed: &ParsedFile, globals: &mut FxHashSet<&str>) -> bool {
    let root = parsed.root();
    for statement in parsed.nodes_of(&["import_statement"]) {
        let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or_default();
        let name = module.split('.').next().unwrap_or("");
        if script_scopes::FRAMEWORKS.contains(&name) || script_scopes::TEST_NAMES.contains(&name) {
            return true;
        }
        if globals.is_empty() || statement.parent() != Some(root) {
            continue;
        }
        let imported = script_scopes::imported_names(parsed, statement);
        globals.retain(|local| !imported.contains_key(*local));
    }
    false
}

fn scan_calls<'tree>(
    parsed: &'tree ParsedFile,
    calls: &[Node<'tree>],
    callbacks: &[Node<'tree>],
) -> ScriptEvidence<'tree> {
    let spans: Vec<Span> = callbacks
        .iter()
        .map(|callback| (callback.id(), callback.start_byte(), callback.end_byte()))
        .collect();
    let helpers = match parsed.text.contains("function") || parsed.text.contains("=>") {
        true => candidate_script_helpers(parsed),
        false => HelperSpans::default(),
    };
    let helper_names = helpers.names();
    let mut scan = ScriptScan::new(parsed, &helpers, &spans);
    for &call in calls {
        let callee = fast_callee(parsed, call);
        if let Some(kind) = script_call_kind(&callee, &helper_names) {
            scan.record(call, callee, kind);
        }
    }
    scan.evidence
}

pub(super) fn weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if (!parsed.text.contains("test") && !parsed.text.contains("it")) || !may_resolve_test(parsed) {
        return Vec::new();
    }
    let calls = parsed.nodes_of(&["call_expression"]);
    let callbacks = script_scopes::resolved_tests(parsed, &calls);
    if callbacks.is_empty() {
        return Vec::new();
    }
    let evidence = scan_calls(parsed, &calls, &callbacks);
    callbacks
        .into_iter()
        .filter_map(|callback| evaluate_script_callback(parsed, callback, &evidence))
        .collect()
}
