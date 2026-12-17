use std::collections::HashMap;
use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::script_scopes::{self, ScriptResolution};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::{is_python_test_module, is_test_definition};
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "TEST-6";
const PYTHON_XFAIL: &str = "pytest.mark.xfail";
const SKIP_FIX: &str = "fix the test or remove it instead of skipping it silently";
const XFAIL_FIX: &str = "pass strict=True so an unexpected pass fails instead of acting as a silent skip";
const ONLY_FIX: &str = "remove focus markers so the rest of the test suite is not skipped";
const SCRIPT_BASES: &[&str] = &["test", "it", "describe"];
const SCRIPT_TOKENS: &[&str] = &[
    "skip",
    "runIf",
    "todo",
    "xit",
    "xtest",
    "xdescribe",
    "only",
    "fit",
    "fdescribe",
];

static SCRIPT_BARE_CALLEES: LazyLock<FxHashSet<&'static str>> =
    LazyLock::new(|| ["xit", "xtest", "xdescribe", "fit", "fdescribe"].into_iter().collect());
static SCRIPT_SKIP_CALLEES: LazyLock<FxHashSet<String>> = LazyLock::new(|| {
    let mut names = FxHashSet::default();
    for base in SCRIPT_BASES {
        for modifier in ["", ".concurrent"] {
            for suffix in ["", ".each"] {
                names.insert(format!("{base}{modifier}.skip{suffix}"));
            }
        }
    }
    names.extend(["test.todo", "it.todo", "xit", "xtest", "xdescribe"].map(str::to_string));
    names
});
static SCRIPT_SKIPIF_CALLEES: LazyLock<FxHashSet<String>> = LazyLock::new(|| {
    let mut names = FxHashSet::default();
    for base in SCRIPT_BASES {
        for modifier in ["", ".concurrent"] {
            names.insert(format!("{base}{modifier}.skipIf"));
        }
    }
    names
});
static SCRIPT_RUNIF_CALLEES: LazyLock<FxHashSet<String>> = LazyLock::new(|| {
    let mut names = FxHashSet::default();
    for base in SCRIPT_BASES {
        for modifier in ["", ".concurrent"] {
            names.insert(format!("{base}{modifier}.runIf"));
        }
    }
    names
});
static SCRIPT_ONLY_CALLEES: LazyLock<FxHashSet<String>> = LazyLock::new(|| {
    let mut names = FxHashSet::default();
    for base in SCRIPT_BASES {
        for modifier in ["", ".concurrent"] {
            for suffix in ["", ".each"] {
                names.insert(format!("{base}{modifier}.only{suffix}"));
            }
        }
    }
    names.extend(["fit", "fdescribe"].map(str::to_string));
    names
});

fn error(parsed: &ParsedFile, node: Node<'_>, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, Severity::Error, message)
}

fn unwrap_parenthesized<'tree>(mut node: Option<Node<'tree>>) -> Option<Node<'tree>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" || current.named_child_count() != 1 {
            return Some(current);
        }
        node = current.named_child(0);
    }
    node
}

fn is_python_const_bool(parsed: &ParsedFile, node: Option<Node<'_>>, expected: bool) -> bool {
    let Some(node) = unwrap_parenthesized(node) else {
        return false;
    };
    if node.kind() == if expected { "true" } else { "false" } {
        return true;
    }
    if node.kind() != "comparison_operator" || node.named_child_count() != 2 {
        return false;
    }
    let mut cursor = node.walk();
    let operators: Vec<_> = node
        .children(&mut cursor)
        .filter(|child| !child.is_named())
        .map(|child| child.kind())
        .collect();
    let same = parsed.node_text(node.named_child(0).expect("two named children"))
        == parsed.node_text(node.named_child(1).expect("two named children"));
    if expected {
        operators == ["=="] && same
    } else {
        operators == ["!="] && same
    }
}

fn is_script_const_bool(parsed: &ParsedFile, node: Option<Node<'_>>, expected: bool) -> bool {
    let Some(node) = unwrap_parenthesized(node) else {
        return false;
    };
    if node.kind() == if expected { "true" } else { "false" } {
        return true;
    }
    if node.kind() != "binary_expression" {
        return false;
    }
    let operator = parsed.text_of(node.child_by_field_name("operator")).unwrap_or("");
    let same = parsed.text_of(node.child_by_field_name("left")).unwrap_or("")
        == parsed.text_of(node.child_by_field_name("right")).unwrap_or("");
    if expected {
        matches!(operator, "===" | "==") && same
    } else {
        matches!(operator, "!==" | "!=") && same
    }
}

fn keyword_bool(parsed: &ParsedFile, arguments: Option<Node<'_>>, name: &str, expected: bool) -> bool {
    arguments.is_some_and(|arguments| {
        named_children(arguments).into_iter().any(|argument| {
            argument.kind() == "keyword_argument"
                && parsed.text_of(argument.child_by_field_name("name")) == Some(name)
                && is_python_const_bool(parsed, argument.child_by_field_name("value"), expected)
        })
    })
}

fn first_argument(arguments: Option<Node<'_>>) -> Option<Node<'_>> {
    arguments.and_then(|arguments| {
        if arguments.named_child_count() > 0 {
            arguments.named_child(0)
        } else {
            None
        }
    })
}

fn mark_skip_name(parsed: &ParsedFile, node: Node<'_>, bindings: &HashMap<String, String>) -> Option<String> {
    if node.kind() == "call" {
        let raw = callee_of(&parsed.text, node);
        let qualified = qualified_callee(&raw, bindings);
        let name = qualified.as_deref().unwrap_or(&raw);
        let arguments = node.child_by_field_name("arguments");
        if matches!(name, "pytest.mark.skip" | "unittest.skip")
            || (name == PYTHON_XFAIL && !keyword_bool(parsed, arguments, "strict", true))
        {
            return Some(name.to_string());
        }
        let first = first_argument(arguments);
        if matches!(name, "pytest.mark.skipif" | "unittest.skipIf")
            && (is_python_const_bool(parsed, first, true) || keyword_bool(parsed, arguments, "condition", true))
        {
            return Some(name.to_string());
        }
        if name == "unittest.skipUnless"
            && (is_python_const_bool(parsed, first, false) || keyword_bool(parsed, arguments, "condition", false))
        {
            return Some(name.to_string());
        }
        return None;
    }
    let nested = node.parent().is_some_and(|parent| {
        parent.kind() == "attribute"
            || (parent.kind() == "call" && parent.child_by_field_name("function") == Some(node))
    });
    if !matches!(node.kind(), "attribute" | "identifier") || nested {
        return None;
    }
    let raw = parsed.node_text(node);
    let qualified = qualified_callee(raw, bindings);
    let name = qualified.as_deref().unwrap_or(raw);
    (matches!(name, "pytest.mark.skip" | "unittest.skip") || name == PYTHON_XFAIL).then(|| name.to_string())
}

fn is_fixture(parsed: &ParsedFile, decorator: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    if decorator.kind() != "decorator" || decorator.named_child_count() == 0 {
        return false;
    }
    let Some(expression) = decorator.named_child(0) else {
        return false;
    };
    let raw = if expression.kind() == "call" {
        callee_of(&parsed.text, expression)
    } else {
        parsed.node_text(expression).into()
    };
    qualified_callee(&raw, bindings).as_deref().unwrap_or(&raw) == "pytest.fixture"
}

fn mark_error(parsed: &ParsedFile, node: Node<'_>, name: &str, module: bool) -> Finding {
    if name == PYTHON_XFAIL {
        return error(
            parsed,
            node,
            format!(
                "{}non-strict '{name}'; {XFAIL_FIX}",
                if module { "module-level " } else { "" }
            ),
        );
    }
    let message = if module {
        format!("module-level pytestmark '{name}'; {SKIP_FIX}")
    } else {
        format!("unconditional @{name}; {SKIP_FIX}")
    };
    error(parsed, node, message)
}

fn skip_call_in_statement<'tree>(
    parsed: &ParsedFile,
    statement: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Option<(Node<'tree>, String)> {
    let target = if statement.kind() == "expression_statement" && statement.named_child_count() > 0 {
        statement.named_child(0).unwrap_or(statement)
    } else {
        statement
    };
    if target.kind() != "call" {
        return None;
    }
    let callee = callee_of(&parsed.text, target);
    let qualified = qualified_callee(&callee, bindings);
    (qualified
        .as_deref()
        .is_some_and(|name| matches!(name, "pytest.skip" | "self.skipTest"))
        || matches!(callee.as_ref(), "pytest.skip" | "self.skipTest"))
    .then(|| (target, callee.into_owned()))
}

fn constant_if_skips<'tree>(
    parsed: &ParsedFile,
    statement: Node<'tree>,
    bindings: &HashMap<String, String>,
) -> Vec<(Node<'tree>, String)> {
    if statement.kind() != "if_statement"
        || !is_python_const_bool(parsed, statement.child_by_field_name("condition"), true)
    {
        return Vec::new();
    }
    let Some(consequence) = statement.child_by_field_name("consequence") else {
        return Vec::new();
    };
    named_children(consequence)
        .into_iter()
        .filter_map(|statement| skip_call_in_statement(parsed, statement, bindings))
        .collect()
}

fn function_skip_findings(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &HashMap<String, String>,
    findings: &mut Vec<Finding>,
) {
    let Some(body) = function.child_by_field_name("body") else {
        return;
    };
    for statement in named_children(body) {
        if let Some((target, callee)) = skip_call_in_statement(parsed, statement, bindings) {
            findings.push(error(parsed, target, format!("unconditional '{callee}()'; {SKIP_FIX}")));
            continue;
        }
        for (target, callee) in constant_if_skips(parsed, statement, bindings) {
            findings.push(error(parsed, target, format!("unconditional '{callee}()'; {SKIP_FIX}")));
        }
    }
}

fn python_skipped(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_test_module(parsed) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let mut findings = Vec::new();
    if parsed.text.contains('@') {
        for decorator in parsed.nodes_of(&["decorator"]) {
            if decorator.named_child_count() > 0
                && let Some(expression) = decorator.named_child(0)
                && let Some(name) = mark_skip_name(parsed, expression, &bindings)
            {
                findings.push(mark_error(parsed, decorator, &name, false));
            }
        }
    }
    if parsed.text.contains("pytestmark") {
        for assignment in parsed.nodes_of(&["assignment"]) {
            let Some(right) = assignment.child_by_field_name("right") else {
                continue;
            };
            if parsed.text_of(assignment.child_by_field_name("left")) != Some("pytestmark") {
                continue;
            }
            for node in subtree_nodes(right) {
                if let Some(name) = mark_skip_name(parsed, node, &bindings) {
                    findings.push(mark_error(parsed, node, &name, true));
                }
            }
        }
    }
    for function in parsed.nodes_of(&["function_definition"]) {
        let fixture = function.parent().is_some_and(|parent| {
            parent.kind() == "decorated_definition"
                && named_children(parent)
                    .into_iter()
                    .any(|child| is_fixture(parsed, child, &bindings))
        });
        if is_test_definition(&parsed.text, function) || fixture {
            function_skip_findings(parsed, function, &bindings, &mut findings);
        }
    }
    findings
}

fn framework_imports(parsed: &ParsedFile) -> (FxHashSet<String>, FxHashSet<String>) {
    let mut bare: FxHashSet<String> = SCRIPT_BARE_CALLEES.iter().map(|name| (*name).to_string()).collect();
    let mut roots: FxHashSet<String> = SCRIPT_BASES.iter().map(|name| (*name).to_string()).collect();
    if !parsed.text.contains("vitest") && !parsed.text.contains("@jest/globals") {
        return (bare, roots);
    }
    for statement in parsed.nodes_of(&["import_statement"]) {
        let source = parsed
            .text_of(statement.child_by_field_name("source"))
            .unwrap_or("")
            .trim_matches(|character| matches!(character, '\'' | '"' | '`'));
        if !script_scopes::FRAMEWORKS.contains(&source) {
            continue;
        }
        for (local, target) in script_scopes::imported_names(parsed, statement) {
            let name = target.split_once('.').map_or(target.as_str(), |(_, name)| name);
            if SCRIPT_BARE_CALLEES.contains(name) {
                bare.insert(local.clone());
            }
            if script_scopes::FRAMEWORKS.contains(&target.as_str()) || SCRIPT_BASES.contains(&name) {
                roots.insert(local);
            }
        }
    }
    (bare, roots)
}

fn is_script_candidate(
    parsed: &ParsedFile,
    function: Node<'_>,
    bare_names: &FxHashSet<String>,
    root_names: &FxHashSet<String>,
) -> bool {
    if function.kind() != "member_expression" {
        return function.kind() == "identifier" && bare_names.contains(parsed.node_text(function));
    }
    let property = parsed.text_of(function.child_by_field_name("property")).unwrap_or("");
    let mut object = function.child_by_field_name("object");
    if !matches!(property, "skip" | "skipIf" | "runIf" | "only" | "todo" | "each")
        || (property == "each"
            && object.is_none_or(|object| {
                !matches!(
                    parsed.text_of(object.child_by_field_name("property")),
                    Some("skip" | "only")
                )
            }))
    {
        return false;
    }
    while let Some(current) = object {
        if current.kind() != "member_expression" {
            break;
        }
        object = current.child_by_field_name("object");
    }
    object.is_some_and(|object| object.kind() == "identifier" && root_names.contains(parsed.node_text(object)))
}

fn script_finding(parsed: &ParsedFile, call: Node<'_>, name: &str) -> Option<Finding> {
    if SCRIPT_ONLY_CALLEES.contains(name) {
        return Some(error(parsed, call, format!("focused test '{name}(...)'; {ONLY_FIX}")));
    }
    let arguments = if SCRIPT_SKIPIF_CALLEES.contains(name) || SCRIPT_RUNIF_CALLEES.contains(name) {
        call.child_by_field_name("arguments")
    } else {
        None
    };
    let first = first_argument(arguments);
    let is_skip = SCRIPT_SKIP_CALLEES.contains(name)
        || (SCRIPT_SKIPIF_CALLEES.contains(name) && is_script_const_bool(parsed, first, true))
        || (SCRIPT_RUNIF_CALLEES.contains(name) && is_script_const_bool(parsed, first, false));
    if !is_skip
        || ancestors(call)
            .into_iter()
            .any(|node| matches!(node.kind(), "if_statement" | "ternary_expression" | "switch_statement"))
    {
        return None;
    }
    Some(error(parsed, call, format!("skipped test '{name}(...)'; {SKIP_FIX}")))
}

fn script_skipped(parsed: &ParsedFile) -> Vec<Finding> {
    let name = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !script_scopes::SCRIPT_TEST_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix))
    {
        return Vec::new();
    }
    let (bare_names, root_names) = framework_imports(parsed);
    let mut resolution: Option<ScriptResolution> = None;
    let mut findings = Vec::new();
    for call in parsed.nodes_of(&["call_expression"]) {
        let Some(function) = call.child_by_field_name("function") else {
            continue;
        };
        if !is_script_candidate(parsed, function, &bare_names, &root_names) {
            continue;
        }
        let resolution = resolution.get_or_insert_with(ScriptResolution::new);
        let qualified = resolution.qualified(parsed, call);
        let name = if qualified.starts_with("vitest.") || qualified.starts_with("@jest/globals.") {
            qualified.split_once('.').map_or(qualified.as_str(), |(_, name)| name)
        } else {
            qualified.as_str()
        };
        if let Some(finding) = script_finding(parsed, call, name) {
            findings.push(finding);
        }
    }
    findings
}

fn mentions_skip(parsed: &ParsedFile) -> bool {
    match parsed.language {
        Language::Python => parsed.text.contains("skip") || parsed.text.contains("xfail"),
        language if language.is_script() => SCRIPT_TOKENS.iter().any(|token| parsed.text.contains(token)),
        _ => false,
    }
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test || !mentions_skip(parsed) {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_skipped(parsed),
        language if language.is_script() => script_skipped(parsed),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::testing::suite_b::test_support::{lines, parse};

    #[test]
    fn flags_unconditional_python_skips_and_allows_conditional_skipif() {
        let source = concat!(
            "import sys\n",
            "import pytest\n",
            "@pytest.mark.skip(reason='later')\n",
            "def test_skipped() -> None:\n",
            "    assert 1 == 2\n",
            "def test_inline_skip() -> None:\n",
            "    pytest.skip('broken')\n",
            "@pytest.mark.skipif(sys.platform == 'win32', reason='posix only')\n",
            "def test_conditional() -> None:\n",
            "    if sys.platform == 'win32':\n",
            "        pytest.skip('posix only')\n",
            "    assert len('ok') == 2\n",
        );
        let parsed = parse("tests/test_skips.py", source, Language::Python);
        assert_eq!(lines(&run(&parsed)), [(3, "error"), (7, "error")]);
    }

    #[test]
    fn flags_typescript_skipped_todo_and_focused_tests() {
        let source = concat!(
            "import { describe, it, test, expect } from 'vitest';\n",
            "test.skip('broken', () => { expect(1).toBe(2); });\n",
            "it.todo('later');\n",
            "describe.skip('suite', () => { it('inner', () => { expect(1).toBe(2); }); });\n",
            "test.only('focused', () => { expect(2).toBe(2); });\n",
            "test('conditional skip', () => {\n",
            "  if (!process.env.CI) test.skip();\n",
            "  expect(2 + 2).toBe(4);\n",
            "});\n",
        );
        let parsed = parse("tests/sample.test.ts", source, Language::TypeScript);
        let findings = run(&parsed);
        assert_eq!(
            lines(&findings),
            [(2, "error"), (3, "error"), (4, "error"), (5, "error")]
        );
        assert_eq!(
            findings[3].message,
            "focused test 'test.only(...)'; remove focus markers so the rest of the test suite is not skipped"
        );
    }

    #[test]
    fn flags_pytestmark_xfail_and_fixture_skips_with_exact_messages() {
        let source = concat!(
            "import pytest\n",
            "pytestmark = [pytest.mark.skip, pytest.mark.xfail(reason='known')]\n",
            "@pytest.mark.skipif(condition=True, reason='kw')\n",
            "def test_kw() -> None:\n",
            "    assert 1 == 1\n",
            "@pytest.mark.xfail(strict=True)\n",
            "def test_strict() -> None:\n",
            "    assert 1 == 1\n",
            "@pytest.fixture\n",
            "def client() -> None:\n",
            "    if True:\n",
            "        pytest.skip('disabled fixture')\n",
        );
        let parsed = parse("tests/test_marks.py", source, Language::Python);
        let findings = run(&parsed);
        assert_eq!(
            lines(&findings),
            [(3, "error"), (2, "error"), (2, "error"), (12, "error")]
        );
        assert_eq!(
            findings[1].message,
            "module-level pytestmark 'pytest.mark.skip'; fix the test or remove it instead of skipping it silently"
        );
        assert_eq!(
            findings[2].message,
            "module-level non-strict 'pytest.mark.xfail'; pass strict=True so an unexpected pass fails instead of acting as a silent skip"
        );
    }

    #[test]
    fn resolves_concurrent_modifiers_and_constant_branches() {
        let source = concat!(
            "import { test, expect } from 'vitest';\n",
            "test.concurrent.only('a', () => { expect(1).toBe(1); });\n",
            "test.concurrent.skip('b', () => { expect(1).toBe(1); });\n",
            "test.skipIf(true)('c', () => { expect(1).toBe(1); });\n",
            "test.skipIf(process.env.CI)('d', () => { expect(1).toBe(1); });\n",
            "test.runIf(1 !== 1)('e', () => { expect(1).toBe(1); });\n",
        );
        let parsed = parse("tests/extra.test.ts", source, Language::TypeScript);
        assert_eq!(
            lines(&run(&parsed)),
            [(2, "error"), (3, "error"), (4, "error"), (6, "error")]
        );
    }

    #[test]
    fn ignores_shadowed_script_globals() {
        let source = concat!(
            "function fit(x) { return x; }\n",
            "const test = { skip: () => {} };\n",
            "fit(1);\n",
            "test.skip();\n",
        );
        let parsed = parse("tests/shadow.test.mjs", source, Language::JavaScript);
        assert!(run(&parsed).is_empty());
    }
}
