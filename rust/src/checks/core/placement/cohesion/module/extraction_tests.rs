use super::input::{
    extract_cohesion_facts, extract_cohesion_facts_with_script_specs, extract_cohesion_facts_with_tree,
};
use super::python::{python_clusters, python_clusters_with_tree};
use super::symbols::{encoded_script_imports, named_imports_at};
use crate::checks::core::placement::common::test_support::{context, no_outcomes, owned_fixture, parse};
use crate::checks::rules::str_19_module_cohesion::check_module_cohesion_at;
use crate::imports::python_statements::parse_python_ast;
use crate::imports::script_imports::specifiers::{encode_script_named_imports, raw_script_specifiers, script_named_at};
use crate::reports::findings::Severity;
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::syntax::Language;

const TREE_A: &str = "def b2() -> int:\n    return 2\ndef a2() -> int:\n    return 2\ndef b1() -> int:\n    return 1\ndef a1() -> int:\n    return 1\n";
const TREE_B: &str = "def a1() -> int:\n    return 1\ndef a2() -> int:\n    return a1()\ndef a3() -> int:\n    return a2()\ndef a4() -> int:\n    return a3()\n";
const TREE_C: &str = "def _shared() -> int:\n    return 1\ndef a1() -> int:\n    return _shared()\ndef a2() -> int:\n    return _shared()\ndef b1() -> int:\n    return _shared()\ndef b2() -> int:\n    return _shared()\n";
const TREE_CASES: &[(&str, &str)] = &[(TREE_A, "a1|a2|b1|b2"), (TREE_B, ""), (TREE_C, "")];
const ENCODING_SOURCES: &[&str] = &[
    "import { Alpha, Beta } from './a';\nimport './side';\nimport {\n  Gamma,\n  Delta as E,\n} from './c';\n",
    "import { Alpha } from \"./a\";\r\nconst x = require('./b');\r\nexport { Gamma } from './c';\r\n",
    "const x = 1;\n",
    "import './only-side';\n",
    "import {\n A,\n B,\n C,\n D,\n E,\n F,\n G,\n H,\n I,\n J,\n K,\n L,\n M,\n N,\n O,\n P,\n Q,\n R,\n S,\n T,\n U,\n} from './long';\n",
];
const ASSIGNMENTS: &str = concat!(
    "type ReasonOutcome = encoded_outcome | outcome_record\nREASON_OUTCOMES: dict[str, type[ReasonOutcome]] = {}\n",
    "OUTCOME_KINDS = REASON_OUTCOMES\ndef encoded_outcome() -> int:\n    return 1\ndef outcome_record() -> int:\n    return 2\n",
    "def decoded_body() -> int:\n    return encoded_outcome()\ndef decoded_checked() -> int:\n    return outcome_record()\n",
    "def decoded_finding() -> dict:\n    return REASON_OUTCOMES\ndef decoded_outcome() -> dict:\n    return OUTCOME_KINDS\n",
);
const TREE_SOURCE: &str = "def a1() -> int:\n    return 1\ndef a2() -> int:\n    return a1()\ndef b1() -> int:\n    return 2\ndef b2() -> int:\n    return b1()\n";
const SCRIPT_SOURCE: &str = "import { alpha } from './alpha';\nexport const a1 = 1;\nexport const a2 = () => a1;\nexport const b1 = 2;\nexport const b2 = () => b1;\n";

#[test]
fn python_assignments_and_type_aliases_bridge_public_functions() {
    assert_eq!(python_clusters(ASSIGNMENTS), "");
    assert_eq!(
        extract_cohesion_facts("src/pristine/reports/outcome_lines.py", ASSIGNMENTS),
        Some((String::new(), String::new()))
    );
    let actual = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/pristine/reports/outcome_lines.py"
    ));
    assert_eq!(python_clusters(actual), "");
}

#[test]
fn tree_based_extraction_matches_legacy_extraction() {
    let tree = parse_python_ast(TREE_SOURCE).expect("parse fixture");
    assert_eq!(
        extract_cohesion_facts_with_tree("src/shared/mixed.py", TREE_SOURCE, &tree),
        extract_cohesion_facts("src/shared/mixed.py", TREE_SOURCE)
    );
    assert_eq!(
        extract_cohesion_facts_with_tree("src/shared/mixed.py", TREE_SOURCE, &tree),
        Some(("a1,a2|b1,b2".to_string(), String::new()))
    );
    for (source, expected) in TREE_CASES {
        let tree = parse_python_ast(source).expect("parse fixture");
        assert_eq!(python_clusters_with_tree(source, &tree), *expected);
    }
}

#[test]
fn script_tree_extraction_matches_legacy_extraction() {
    let parsed = parse("src/shared/mixed.ts", SCRIPT_SOURCE, Language::TypeScript);
    let legacy = extract_cohesion_facts("src/shared/mixed.ts", SCRIPT_SOURCE);
    assert_eq!(
        extract_cohesion_facts_with_tree("src/shared/mixed.ts", SCRIPT_SOURCE, &parsed.tree),
        legacy
    );
    assert_eq!(
        extract_cohesion_facts_with_script_specs(
            "src/shared/mixed.ts",
            SCRIPT_SOURCE,
            &raw_script_specifiers(SCRIPT_SOURCE)
        ),
        legacy
    );
    assert_eq!(legacy, Some(("a1,a2|b1,b2".to_string(), "\n1:alpha\n".to_string())));
}

fn assert_encoding(source: &str) {
    let specs = raw_script_specifiers(source);
    let lines: Vec<String> = source.lines().map(str::to_string).collect();
    let mut reversed = specs.clone();
    reversed.reverse();
    let mut zeroed = specs.clone();
    if let Some(first) = zeroed.first_mut() {
        first.1 = 0;
    }
    let candidates: [Option<&[(String, usize)]>; 4] = [None, Some(&specs), Some(&reversed), Some(&zeroed)];
    for candidates in candidates {
        assert_eq!(
            encoded_script_imports(source, candidates),
            encode_script_named_imports(source, candidates)
        );
    }
    for line in 0..lines.len() + 3 {
        assert_eq!(
            named_imports_at(source, line),
            script_named_at(&lines, line),
            "{line}: {source:?}"
        );
    }
}

#[test]
fn encoded_script_imports_match_the_specifier_encoding() {
    for source in ENCODING_SOURCES {
        assert_encoding(source);
    }
}

fn checked_py_outcome(clusters: &str, imported: Option<&str>) -> Outcome {
    let mut checked = CheckedOutcome::new(Vec::new());
    checked.cohesion_facts = Some((clusters.to_string(), String::new()));
    if let Some(symbol) = imported {
        checked.py_imports = vec![(1, 0, "src.shared.mixed".to_string(), vec![symbol.to_string()])];
    }
    Outcome::checked(checked)
}

#[test]
fn reuses_checked_outcome_py_imports_without_re_parsing() {
    let files = vec![
        ("src/__init__.py".to_string(), String::new()),
        ("src/shared/__init__.py".to_string(), String::new()),
        ("src/shared/mixed.py".to_string(), TREE_SOURCE.to_string()),
        (
            "src/auth/login.py".to_string(),
            "from src.shared.mixed import a2\nX = a2()\n".to_string(),
        ),
        (
            "src/billing/invoice.py".to_string(),
            "from src.shared.mixed import b2\nY = b2()\n".to_string(),
        ),
    ];
    let (repo, paths) = owned_fixture("cohesion-py-outcomes", &files);
    let mut outcomes = no_outcomes();
    outcomes.insert(
        "src/shared/mixed.py".to_string(),
        checked_py_outcome("a1,a2|b1,b2", None),
    );
    outcomes.insert("src/auth/login.py".to_string(), checked_py_outcome("", Some("a2")));
    outcomes.insert("src/billing/invoice.py".to_string(), checked_py_outcome("", Some("b2")));
    let findings = check_module_cohesion_at(&context(&paths, &outcomes), repo.root());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].path, "src/shared/mixed.py");
    assert_eq!(findings[0].severity, Severity::Warning);
}
