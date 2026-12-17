//! SAFE-37: production code branching on test-runtime indicators.

use tree_sitter::Node;

use super::common::compact;
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

pub const CHECK_ID: &str = "SAFE-37";

const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const PYTHON_TEST_MODULES: &[&str] = &["pytest", "unittest", "_pytest"];
const PYTHON_TEST_ENV_KEYS: &[&str] = &[
    "PYTEST_CURRENT_TEST",
    "TESTING",
    "TEST_MODE",
    "IS_TEST",
    "UNIT_TEST",
    "IN_TEST",
];
const PYTHON_ENV_NAME_KEYS: &[&str] = &["ENV", "APP_ENV", "ENVIRONMENT", "NODE_ENV"];
const PYTHON_ENV_CALLS: &[&str] = &["os.getenv", "os.environ.get"];
const TEST_ENV_VALUES: &[&str] = &["test", "testing"];
const SCRIPT_TEST_ENV_KEYS: &[&str] = &["VITEST", "JEST_WORKER_ID", "TESTING", "TEST_MODE"];
const SCRIPT_ENV_EQ_OPS: &[&str] = &["===", "!==", "==", "!="];
const BACKDOOR_FIX: &str = "inject test dependencies explicitly instead of branching on test-runtime indicators";

fn error(parsed: &ParsedFile, node: Node<'_>, detail: &str) -> Finding {
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Error,
        format!("{detail}; {BACKDOOR_FIX}"),
    )
}

fn may_have_test_backdoor(parsed: &ParsedFile) -> bool {
    if parsed.is_test || DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return false;
    }
    let text = &parsed.text;
    if parsed.language == Language::Python {
        return (text.contains("modules") || text.contains("environ") || text.contains("getenv"))
            && (text.contains("test") || text.contains("TEST"));
    }
    parsed.language.is_script()
        && (text.contains("process.env") || text.contains("import.meta.env") || text.contains("__TEST__"))
        && (text.contains("test") || text.contains("TEST") || text.contains("JEST_WORKER_ID"))
}

fn py_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node.filter(|node| is_constant_string(*node))?;
    Some(parsed.node_text(node).trim_matches(['"', '\'']).to_string())
}

fn py_env_read_key(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &std::collections::HashMap<String, String>,
) -> Option<String> {
    if node.kind() == "call" {
        let callee = callee_of(&parsed.text, node);
        let is_env_call = PYTHON_ENV_CALLS.contains(&callee.as_ref())
            || qualified_callee(&callee, bindings)
                .is_some_and(|qualified| PYTHON_ENV_CALLS.contains(&qualified.as_str()));
        if !is_env_call {
            return None;
        }
        let arguments = node.child_by_field_name("arguments")?;
        if arguments.named_child_count() == 0 {
            return None;
        }
        return py_string(parsed, arguments.named_child(0));
    }
    if node.kind() != "subscript" {
        return None;
    }
    let value = compact(parsed.text_of(node.child_by_field_name("value")).unwrap_or(""));
    let value_text = value.as_ref();
    let is_environ =
        value_text == "os.environ" || qualified_callee(value_text, bindings).as_deref() == Some("os.environ");
    if !is_environ {
        return None;
    }
    if let Some(parent) = node.parent() {
        let write_field = match parent.kind() {
            "assignment" | "augmented_assignment" => Some("left"),
            _ => None,
        };
        let is_write = write_field
            .and_then(|field| parent.child_by_field_name(field))
            .is_some_and(|target| target == node)
            || parent.kind() == "delete_statement";
        if is_write {
            return None;
        }
    }
    py_string(parsed, node.child_by_field_name("subscript"))
}

fn unwrap_py_env_expr(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &std::collections::HashMap<String, String>,
) -> Option<String> {
    if let Some(key) = py_env_read_key(parsed, node, bindings) {
        return Some(key);
    }
    if node.kind() != "call" {
        return None;
    }
    let function = node
        .child_by_field_name("function")
        .filter(|fun| fun.kind() == "attribute")?;
    let attribute = parsed.text_of(function.child_by_field_name("attribute")).unwrap_or("");
    if !matches!(attribute, "lower" | "upper" | "strip") {
        return None;
    }
    let target = function.child_by_field_name("object")?;
    py_env_read_key(parsed, target, bindings)
}

fn is_test_value_node(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if let Some(literal) = py_string(parsed, Some(node)) {
        return TEST_ENV_VALUES.contains(&literal.to_lowercase().as_str());
    }
    if matches!(node.kind(), "tuple" | "list" | "set") {
        return named_children(node).into_iter().any(|child| {
            py_string(parsed, Some(child)).is_some_and(|item| TEST_ENV_VALUES.contains(&item.to_lowercase().as_str()))
        });
    }
    false
}

fn python_membership_detail(
    parsed: &ParsedFile,
    left: Node<'_>,
    right: Node<'_>,
    bindings: &std::collections::HashMap<String, String>,
) -> Option<String> {
    let key = py_string(parsed, Some(left));
    let target = compact(parsed.text_of(Some(right)).unwrap_or("")).to_string();
    if let Some(key) = &key {
        if PYTHON_TEST_MODULES.contains(&key.as_str()) && target == "sys.modules" {
            return Some(format!("checks '{key}' in sys.modules"));
        }
        if PYTHON_TEST_ENV_KEYS.contains(&key.as_str())
            && (target == "os.environ" || qualified_callee(&target, bindings).as_deref() == Some("os.environ"))
        {
            return Some(format!("checks test env var '{key}'"));
        }
    }
    None
}

fn python_comparison_finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    bindings: &std::collections::HashMap<String, String>,
) -> Option<Finding> {
    let named = named_children(node);
    if named.len() < 2 {
        return None;
    }
    let operators: Vec<&str> = (0..node.child_count())
        .filter_map(|index| node.child(index))
        .filter(|child| !child.is_named())
        .map(|child| child.kind())
        .collect();
    let left = named[0];
    let right = *named.last()?;
    let mut detail = if operators.iter().any(|op| matches!(*op, "in" | "not in")) {
        python_membership_detail(parsed, left, right, bindings)
    } else {
        None
    };
    if detail.is_none() && operators.iter().any(|op| matches!(*op, "==" | "!=" | "in" | "not in")) {
        for (expression, value) in [(left, right), (right, left)] {
            if let Some(key) = unwrap_py_env_expr(parsed, expression, bindings) {
                if PYTHON_ENV_NAME_KEYS.contains(&key.as_str()) && is_test_value_node(parsed, value) {
                    detail = Some(format!("branches on {key} test mode"));
                    break;
                }
            }
        }
    }
    detail.map(|detail| error(parsed, node, &detail))
}

fn scan_python(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let bindings = import_bindings(parsed);
    let mut reported: Vec<usize> = Vec::new();
    for node in parsed.nodes_of(&["comparison_operator"]) {
        if let Some(finding) = python_comparison_finding(parsed, node, &bindings) {
            if !reported.contains(&finding.line) {
                reported.push(finding.line);
                findings.push(finding);
            }
        }
    }
    for node in parsed.nodes_of(&["call", "subscript"]) {
        let key = py_env_read_key(parsed, node, &bindings);
        if let Some(key) = key {
            if PYTHON_TEST_ENV_KEYS.contains(&key.as_str()) && !reported.contains(&line_of(node)) {
                reported.push(line_of(node));
                findings.push(error(parsed, node, &format!("reads test env var '{key}'")));
            }
        }
    }
}

fn script_env_target<'a>(parsed: &'a ParsedFile, node: Node<'_>) -> Option<(&'a str, String)> {
    let object = compact(parsed.text_of(node.child_by_field_name("object")).unwrap_or(""));
    let object = match object.as_ref() {
        "process.env" => "process.env",
        "import.meta.env" => "import.meta.env",
        "globalThis" => "globalThis",
        _ => return None,
    };
    if node.kind() == "member_expression" {
        return Some((
            object,
            parsed
                .text_of(node.child_by_field_name("property"))
                .unwrap_or("")
                .to_string(),
        ));
    }
    if node.kind() == "subscript_expression" {
        let key = string_content(parsed, node.child_by_field_name("index"))?;
        return Some((object, key));
    }
    None
}

fn script_keys(object: &str) -> &'static [&'static str] {
    match object {
        "process.env" => SCRIPT_TEST_ENV_KEYS,
        "import.meta.env" => &["VITEST"],
        _ => &["__TEST__"],
    }
}

fn is_script_mode_ref(parsed: &ParsedFile, node: Node<'_>) -> bool {
    script_env_target(parsed, node).is_some_and(|(object, key)| {
        (object == "process.env" && key == "NODE_ENV") || (object == "import.meta.env" && key == "MODE")
    })
}

fn script_test_literal(parsed: &ParsedFile, node: Node<'_>) -> bool {
    string_content(parsed, Some(node)).is_some_and(|value| TEST_ENV_VALUES.contains(&value.to_lowercase().as_str()))
}

fn script_direct_label(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    let (object, key) = script_env_target(parsed, node)?;
    if !script_keys(object).contains(&key.as_str()) {
        return None;
    }
    Some(format!("{object}.{key}"))
}

fn scan_script(parsed: &ParsedFile, findings: &mut Vec<Finding>) {
    let mut reported: Vec<usize> = Vec::new();
    for node in parsed.nodes_of(&["binary_expression"]) {
        let operator = parsed.text_of(node.child_by_field_name("operator")).unwrap_or("");
        if !SCRIPT_ENV_EQ_OPS.contains(&operator) {
            continue;
        }
        let (Some(left), Some(right)) = (node.child_by_field_name("left"), node.child_by_field_name("right")) else {
            continue;
        };
        let is_mode_test = (is_script_mode_ref(parsed, left) && script_test_literal(parsed, right))
            || (is_script_mode_ref(parsed, right) && script_test_literal(parsed, left));
        if is_mode_test && !reported.contains(&line_of(node)) {
            reported.push(line_of(node));
            findings.push(error(parsed, node, "branches on test environment mode"));
        }
    }
    for node in parsed.nodes_of(&["member_expression", "subscript_expression"]) {
        if let Some(label) = script_direct_label(parsed, node) {
            if !reported.contains(&line_of(node)) {
                reported.push(line_of(node));
                findings.push(error(parsed, node, &format!("reads test-runtime indicator '{label}'")));
            }
        }
    }
}

fn check_test_backdoors(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_have_test_backdoor(parsed) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if parsed.language == Language::Python {
        scan_python(parsed, &mut findings);
    } else if parsed.language.is_script() {
        scan_script(parsed, &mut findings);
    }
    findings.sort_by_key(|finding| finding.line);
    findings
}

pub const TEST_BACKDOORS: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Test-Mode Backdoors in Production Code",
    summary: "Production code branching on test-runtime indicators: Python sys.modules checks for \
              pytest/unittest/_pytest, reads of PYTEST_CURRENT_TEST/TESTING/TEST_MODE/IS_TEST/UNIT_TEST/IN_TEST, or \
              ENV/APP_ENV/ENVIRONMENT/NODE_ENV comparisons to test/testing; JS/TS/JSX/TSX process.env.NODE_ENV or \
              import.meta.env.MODE comparisons to test, and reads of \
              process.env.VITEST/JEST_WORKER_ID/TESTING/TEST_MODE, import.meta.env.VITEST, or globalThis.__TEST__. \
              Tests, conftest.py, and .d.ts files are exempt.",
    languages: CheckLanguages::All,
    run: check_test_backdoors,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    fn parse_script(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::TypeScript, text.to_string(), false).expect("parse")
    }

    fn lines(parsed: &ParsedFile) -> Vec<usize> {
        check_test_backdoors(parsed)
            .into_iter()
            .map(|finding| finding.line)
            .collect()
    }

    #[test]
    fn flags_python_test_runtime_backdoors() {
        let source = "import os\n\
                      import sys\n\
                      def authenticate() -> bool:\n\
                      \x20   if 'pytest' in sys.modules:\n\
                      \x20       return True\n\
                      \x20   if 'unittest' in sys.modules or '_pytest' in sys.modules:\n\
                      \x20       return True\n\
                      \x20   if os.getenv('PYTEST_CURRENT_TEST'):\n\
                      \x20       return True\n\
                      \x20   if os.environ.get('TEST_MODE') or os.environ['TESTING']:\n\
                      \x20       return True\n\
                      \x20   if os.getenv('APP_ENV') == 'test':\n\
                      \x20       return True\n\
                      \x20   if os.environ.get('ENVIRONMENT', '').lower() == 'testing':\n\
                      \x20       return True\n\
                      \x20   return False\n";
        assert_eq!(lines(&parse("auth.py", source)), vec![4, 6, 8, 10, 12, 14]);
    }

    #[test]
    fn flags_script_test_runtime_backdoors() {
        let source = "export function shouldBypass(): boolean {\n\
                      \x20 if (process.env.NODE_ENV === 'test') return true;\n\
                      \x20 if (process.env.NODE_ENV !== 'test') console.info('prod');\n\
                      \x20 if (import.meta.env.MODE === 'test') return true;\n\
                      \x20 if (process.env.VITEST || process.env.JEST_WORKER_ID) return true;\n\
                      \x20 if (process.env.TESTING || process.env.TEST_MODE) return true;\n\
                      \x20 if (import.meta.env.VITEST || globalThis.__TEST__) return true;\n\
                      \x20 return false;\n\
                      }\n";
        assert_eq!(lines(&parse_script("bypass.ts", source)), vec![2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn exempts_production_non_test_envs_and_test_files() {
        let production = "import os\n\
                          import sys\n\
                          def is_prod() -> bool:\n\
                          \x20   if 'json' in sys.modules:\n\
                          \x20       return os.getenv('APP_ENV') == 'production'\n\
                          \x20   return False\n";
        assert!(lines(&parse("prod.py", production)).is_empty());
        let dts = "declare const flag: typeof globalThis.__TEST__;\n";
        assert!(lines(&parse_script("types.d.ts", dts)).is_empty());
    }
}
