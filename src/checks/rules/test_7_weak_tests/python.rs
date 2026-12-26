use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{PY_EMPTY_FIX, Weakness, fast_callee, finding, has_identifier};
use super::python_asserts::{PythonCallKind, is_existence_only_assert, pytest_assertion_callees, python_call_kind};
use super::python_evidence::{local_python_helpers, scan_python_single_pass};
use super::python_scope::{PythonFunctionRecord, PythonScan, is_fixture_decorated, python_candidate};
use crate::clients::syntax::import_bindings;
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;

const PYTHON_EVIDENCE_MARKERS: &[&str] = &["assert", "expect", "pytest", "fail"];

type Helpers<'a> = (&'a FxHashSet<String>, Option<&'a FxHashSet<String>>);

fn is_asserting_callee(helpers: Helpers<'_>, callee: &str) -> bool {
    helpers.0.contains(callee) || helpers.1.is_some_and(|class| class.contains(callee))
}

struct TargetStats {
    has_other: bool,
    has_mock: bool,
    all_guarded: bool,
}

fn record_classified_call(
    callee: &str,
    guarded: bool,
    pytest_callees: &FxHashSet<String>,
    candidates: &FxHashSet<String>,
    helpers: Helpers<'_>,
    stats: &mut TargetStats,
) {
    if candidates.contains(callee) {
        if is_asserting_callee(helpers, callee) {
            stats.has_other = true;
            stats.all_guarded &= guarded;
        }
        return;
    }
    match python_call_kind(callee, pytest_callees) {
        Some(PythonCallKind::Direct) => {
            stats.has_other = true;
            stats.all_guarded &= guarded;
        }
        Some(PythonCallKind::Mock) => {
            stats.has_mock = true;
            stats.all_guarded &= guarded;
        }
        None => {}
    }
}

fn classify_calls(
    parsed: &ParsedFile,
    record: &PythonFunctionRecord<'_>,
    pytest_callees: &FxHashSet<String>,
    candidates: &FxHashSet<String>,
    helpers: Helpers<'_>,
) -> TargetStats {
    let mut stats = TargetStats {
        has_other: false,
        has_mock: false,
        all_guarded: record.asserts.iter().all(|(_, guarded)| *guarded),
    };
    for &(call, guarded) in &record.calls {
        let callee = fast_callee(parsed, call);
        record_classified_call(
            callee.as_ref(),
            guarded,
            pytest_callees,
            candidates,
            helpers,
            &mut stats,
        );
    }
    stats
}

fn weakness(parsed: &ParsedFile, record: &PythonFunctionRecord<'_>, stats: &TargetStats) -> Option<Weakness> {
    if record.asserts.is_empty() && !stats.has_other && !stats.has_mock {
        return Some(Weakness::Empty);
    }
    if stats.has_mock {
        return (record.asserts.is_empty() && !stats.has_other).then_some(Weakness::Mock);
    }
    if stats.has_other {
        return None;
    }
    record
        .asserts
        .iter()
        .all(|(statement, _)| is_existence_only_assert(parsed, *statement))
        .then_some(Weakness::Existence)
}

fn evaluate_python_test(
    parsed: &ParsedFile,
    function: Node<'_>,
    name: &str,
    record: &PythonFunctionRecord<'_>,
    pytest_callees: &FxHashSet<String>,
    candidates: &FxHashSet<String>,
    helpers: Helpers<'_>,
) -> Option<Finding> {
    let stats = classify_calls(parsed, record, pytest_callees, candidates, helpers);
    let weakness = weakness(parsed, record, &stats).or_else(|| stats.all_guarded.then_some(Weakness::Guarded))?;
    Some(finding(
        parsed,
        function,
        weakness.severity(),
        weakness.message(Some(name), PY_EMPTY_FIX),
    ))
}

fn evaluate_targets<'tree>(
    parsed: &'tree ParsedFile,
    scan: PythonScan<'tree>,
    bindings: &FxHashMap<String, String>,
) -> Vec<Finding> {
    let pytest = pytest_assertion_callees(bindings);
    let (module_helpers, class_helpers) = local_python_helpers(parsed, &scan, &pytest);
    let mut findings = Vec::new();
    for (fn_idx, function, name, class, _) in scan.targets {
        let class_asserting = class.and_then(|class| class_helpers.get(&class.id()));
        findings.extend(evaluate_python_test(
            parsed,
            function,
            name,
            &scan.functions[fn_idx],
            &pytest,
            &scan.candidates,
            (&module_helpers, class_asserting),
        ));
    }
    findings
}

fn load_bindings(parsed: &ParsedFile, scan: &PythonScan<'_>, has_marker: bool) -> FxHashMap<String, String> {
    let needs_fixture = parsed.text.contains("fixture") && scan.targets.iter().any(|t| t.4.is_some());
    if has_marker || needs_fixture {
        import_bindings(parsed)
    } else {
        FxHashMap::default()
    }
}

fn empty_findings(parsed: &ParsedFile, targets: Vec<super::python_scope::PythonTarget<'_>>) -> Vec<Finding> {
    let weakness = Weakness::Empty;
    targets
        .into_iter()
        .map(|(_, function, name, _, _)| {
            finding(
                parsed,
                function,
                weakness.severity(),
                weakness.message(Some(name), PY_EMPTY_FIX),
            )
        })
        .collect()
}

pub(super) fn weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !python_candidate(parsed) {
        return Vec::new();
    }
    let has_marker = PYTHON_EVIDENCE_MARKERS
        .iter()
        .any(|marker| has_identifier(&parsed.text, marker));
    let mut scan = scan_python_single_pass(parsed, has_marker);
    if scan.targets.is_empty() {
        return Vec::new();
    }
    let bindings = load_bindings(parsed, &scan, has_marker);
    if parsed.text.contains("fixture") {
        scan.targets
            .retain(|(_, _, _, _, decorated)| !is_fixture_decorated(parsed, *decorated, &bindings));
        if scan.targets.is_empty() {
            return Vec::new();
        }
    }
    match has_marker {
        true => evaluate_targets(parsed, scan, &bindings),
        false => empty_findings(parsed, scan.targets),
    }
}
