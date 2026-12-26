use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{SCRIPT_EMPTY_FIX, Weakness, finding, has_identifier, recorded};
use super::script_evidence::{ScriptEvidence, index_script_evidence};
use super::script_matchers::{HelperMap, MatcherChain, candidate_script_helpers_from};
use crate::checks::testing::suite_b::script_scopes;
use crate::clients::literals::string_content;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::kinds::kind_id_for;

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
    let call_id = kind_id_for(parsed.language, "call_expression");
    let args_field = field_ids(parsed.language).arguments;
    let outer = std::iter::successors(call.parent(), |current| current.parent())
        .find(|current| current.kind_id() == call_id)
        .and_then(|outer| child_by_field_id(outer, args_field));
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
    expects: &'a [(Node<'tree>, MatcherChain<'tree>, bool)],
    others: &'a [(Node<'tree>, bool)],
    locals: Vec<bool>,
}

impl<'a, 'tree> CallbackEvidence<'a, 'tree> {
    fn read(evidence: &'a ScriptEvidence<'tree>, id: usize) -> Self {
        let locals = recorded(&evidence.callback_local_calls, id)
            .iter()
            .filter(|(_, name, _)| evidence.asserting_locals.contains(name.as_ref()))
            .map(|(_, _, guarded)| *guarded)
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
            .all(|(call, chain, _)| is_existence_expect(parsed, *call, chain))
        {
            return Some(Weakness::Existence);
        }
        self.expects
            .iter()
            .all(|(_, chain, _)| is_mock_matcher(chain))
            .then_some(Weakness::Mock)
    }

    fn all_guarded(&self) -> bool {
        self.expects.iter().all(|(_, _, guarded)| *guarded)
            && self.others.iter().all(|(_, guarded)| *guarded)
            && self.locals.iter().all(|guarded| *guarded)
    }
}

fn evaluate_script_callback(parsed: &ParsedFile, callback: Node<'_>, evidence: &ScriptEvidence<'_>) -> Option<Finding> {
    let callback_evidence = CallbackEvidence::read(evidence, callback.id());
    let weakness = callback_evidence
        .weakness(parsed)
        .or_else(|| callback_evidence.all_guarded().then_some(Weakness::Guarded))?;
    Some(finding(
        parsed,
        callback,
        weakness.severity(),
        weakness.message(None, SCRIPT_EMPTY_FIX),
    ))
}

pub(super) fn is_script_candidate(parsed: &ParsedFile) -> bool {
    if !parsed.text.contains("test") && !parsed.text.contains("it") {
        return false;
    }
    let name = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    script_scopes::is_test_suffix(name)
}

fn may_resolve_test(parsed: &ParsedFile, imports: &[Node<'_>]) -> bool {
    let mut globals: FxHashSet<&str> = script_scopes::TEST_NAMES.iter().copied().collect();
    if parsed.text.contains("import") && imports_resolve_framework(parsed, imports, &mut globals) {
        return true;
    }
    globals.iter().any(|name| has_identifier(&parsed.text, name))
}

fn imports_resolve_framework(parsed: &ParsedFile, imports: &[Node<'_>], globals: &mut FxHashSet<&str>) -> bool {
    let root = parsed.root();
    let source_field = field_ids(parsed.language).source;
    for &statement in imports {
        let module = string_content(parsed, child_by_field_id(statement, source_field)).unwrap_or_default();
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

fn top_level_callbacks<'t>(callbacks: &[Node<'t>], callback_ids: &FxHashSet<usize>) -> Vec<Node<'t>> {
    callbacks
        .iter()
        .copied()
        .filter(|cb| !std::iter::successors(cb.parent(), |n| n.parent()).any(|p| callback_ids.contains(&p.id())))
        .collect()
}

fn scan_calls<'tree>(
    parsed: &'tree ParsedFile,
    callbacks: &[Node<'tree>],
    helper_nodes: &[Node<'tree>],
) -> ScriptEvidence<'tree> {
    let callback_ids: FxHashSet<usize> = callbacks.iter().map(|cb| cb.id()).collect();
    let top_level = top_level_callbacks(callbacks, &callback_ids);
    let helpers = match parsed.text.contains("function") || parsed.text.contains("=>") {
        true => candidate_script_helpers_from(parsed, helper_nodes),
        false => HelperMap::default(),
    };
    index_script_evidence(parsed, &helpers, &top_level, &callback_ids)
}

pub(super) fn weak_tests_from_nodes(
    parsed: &ParsedFile,
    imports: &[Node<'_>],
    calls: &[Node<'_>],
    helper_nodes: &[Node<'_>],
) -> Vec<Finding> {
    if !may_resolve_test(parsed, imports) {
        return Vec::new();
    }
    let callbacks = script_scopes::resolved_tests(parsed, calls);
    if callbacks.is_empty() {
        return Vec::new();
    }
    let evidence = scan_calls(parsed, &callbacks, helper_nodes);
    callbacks
        .into_iter()
        .filter_map(|callback| evaluate_script_callback(parsed, callback, &evidence))
        .collect()
}
