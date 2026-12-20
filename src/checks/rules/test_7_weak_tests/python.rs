use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{PY_EMPTY_FIX, Weakness, fast_callee, finding, has_identifier, is_guarded, recorded};
use super::python_evidence::{
    PythonEvidence, index_python_evidence, is_existence_only_assert, local_python_helpers, pytest_assertion_callees,
};
use super::python_scope::{PythonScan, is_fixture_decorated, python_candidate, python_functions, scan_python};
use crate::clients::syntax::import_bindings;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const PYTHON_EVIDENCE_MARKERS: &[&str] = &["assert", "expect", "pytest", "fail"];
const PYTHON_GUARD_KINDS: &[&str] = &["if_statement", "for_statement", "while_statement"];

type Helpers<'a> = (&'a FxHashSet<String>, Option<&'a FxHashSet<String>>);

fn is_asserting(parsed: &ParsedFile, helpers: Helpers<'_>, node: Node<'_>) -> bool {
    let callee = fast_callee(parsed, node);
    helpers.0.contains(callee.as_ref()) || helpers.1.is_some_and(|class| class.contains(callee.as_ref()))
}

fn all_guarded(parsed: &ParsedFile, evidence: &PythonEvidence<'_>, owner: usize, helpers: Helpers<'_>) -> bool {
    let mut nodes: Vec<Node<'_>> = recorded(&evidence.asserts, owner).to_vec();
    nodes.extend_from_slice(recorded(&evidence.direct, owner));
    for node in recorded(&evidence.helpers, owner) {
        if is_asserting(parsed, helpers, *node) {
            nodes.push(*node);
        }
    }
    nodes.extend_from_slice(recorded(&evidence.mocks, owner));
    nodes
        .iter()
        .all(|node| is_guarded(parsed, *node, owner, PYTHON_GUARD_KINDS))
}

fn weakness(
    parsed: &ParsedFile,
    evidence: &PythonEvidence<'_>,
    owner: usize,
    helpers: Helpers<'_>,
) -> Option<Weakness> {
    let asserts = recorded(&evidence.asserts, owner);
    let mocks = recorded(&evidence.mocks, owner);
    let mut other = !recorded(&evidence.direct, owner).is_empty();
    for node in recorded(&evidence.helpers, owner) {
        other |= is_asserting(parsed, helpers, *node);
    }
    if asserts.is_empty() && !other && mocks.is_empty() {
        return Some(Weakness::Empty);
    }
    if !mocks.is_empty() {
        return (asserts.is_empty() && !other).then_some(Weakness::Mock);
    }
    if other {
        return None;
    }
    asserts
        .iter()
        .all(|statement| is_existence_only_assert(parsed, *statement))
        .then_some(Weakness::Existence)
}

fn evaluate_python_test(
    parsed: &ParsedFile,
    function: Node<'_>,
    name: &str,
    evidence: &PythonEvidence<'_>,
    helpers: Helpers<'_>,
) -> Option<Finding> {
    let owner = function.id();
    let weakness = weakness(parsed, evidence, owner, helpers)
        .or_else(|| all_guarded(parsed, evidence, owner, helpers).then_some(Weakness::Guarded))?;
    Some(finding(
        parsed,
        function,
        weakness.severity(),
        weakness.message(Some(name), PY_EMPTY_FIX),
    ))
}

fn evaluate_targets<'tree>(
    parsed: &'tree ParsedFile,
    functions: &[(Node<'tree>, &'tree str)],
    scan: PythonScan<'tree>,
    bindings: &FxHashMap<String, String>,
) -> Vec<Finding> {
    let pytest = pytest_assertion_callees(bindings);
    let evidence = index_python_evidence(parsed, &pytest, &scan.candidates);
    let (module_helpers, class_helpers) = local_python_helpers(functions, &evidence);
    let mut findings = Vec::new();
    for (function, name, class) in scan.targets {
        let class_asserting = class.and_then(|class| class_helpers.get(&class.id()));
        findings.extend(evaluate_python_test(
            parsed,
            function,
            name,
            &evidence,
            (&module_helpers, class_asserting),
        ));
    }
    findings
}

pub(super) fn weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !python_candidate(parsed) {
        return Vec::new();
    }
    let functions = python_functions(parsed);
    let bindings = import_bindings(parsed);
    let mut scan = scan_python(parsed, &functions);
    scan.targets
        .retain(|(function, _, _)| !is_fixture_decorated(parsed, *function, &bindings));
    if scan.targets.is_empty() {
        return Vec::new();
    }
    let weak = !PYTHON_EVIDENCE_MARKERS
        .iter()
        .any(|marker| has_identifier(&parsed.text, marker));
    if !weak {
        return evaluate_targets(parsed, &functions, scan, &bindings);
    }
    let weakness = Weakness::Empty;
    let mut findings = Vec::new();
    for (function, name, _) in scan.targets {
        let message = weakness.message(Some(name), PY_EMPTY_FIX);
        findings.push(finding(parsed, function, weakness.severity(), message));
    }
    findings
}
