use std::borrow::Cow;
use std::collections::HashMap;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::script_scopes::{self, ScriptTests};
use crate::clients::literals::string_content;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_calls::{import_bindings, qualified_callee};
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "TEST-7";
const WEAK_FIX: &str = "assert the expected value or contract invariant instead of bare existence or truthiness — do NOT add dummy/tautological assertions like assert True or assert x == x";
const MOCK_ONLY_FIX: &str = "assert observable return values, outputs, or state instead of only mock interactions — do NOT add dummy assertions to silence this";
const GUARDED_FIX: &str =
    "add an unconditional assertion so the test cannot pass silently when the branch or loop is skipped";
const PY_EMPTY_FIX: &str = "assert observable outputs, state transitions, or expected errors";
const SCRIPT_EMPTY_FIX: &str = "assert observable outputs, state transitions, or thrown errors";
const PYTHON_GUARD_KINDS: &[&str] = &["if_statement", "for_statement", "while_statement"];
const SCRIPT_GUARD_KINDS: &[&str] = &[
    "if_statement",
    "for_statement",
    "for_in_statement",
    "while_statement",
    "do_statement",
];
const MOCK_ASSERT_METHODS: &[&str] = &[
    "assert_called",
    "assert_called_once",
    "assert_called_with",
    "assert_called_once_with",
    "assert_any_call",
    "assert_has_calls",
    "assert_not_called",
    "assert_awaited",
    "assert_awaited_once",
    "assert_awaited_with",
    "assert_awaited_once_with",
];
const EXPECT_CALLEES: &[&str] = &["expect", "expect.soft", "expect.poll", "expect.element"];

fn finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), CHECK_ID, severity, message)
}

fn fast_callee<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    callee_of(&parsed.text, call)
}

fn enclosing_function_ids(node: Node<'_>) -> Vec<usize> {
    ancestors(node)
        .into_iter()
        .filter(|node| node.kind() == "function_definition")
        .map(|node| node.id())
        .collect()
}

fn direct_enclosing_class<'tree>(function: Node<'tree>) -> Option<Node<'tree>> {
    let parent = function.parent();
    let statement = parent
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(function);
    let body = statement.parent()?;
    if body.kind() != "block" {
        return None;
    }
    body.parent().filter(|owner| owner.kind() == "class_definition")
}

fn test_owner<'tree>(parsed: &ParsedFile, function: Node<'tree>, name: &str) -> (bool, Option<Node<'tree>>) {
    if !name.starts_with("test_") {
        return (false, None);
    }
    let parent = function.parent();
    let statement = parent
        .filter(|parent| parent.kind() == "decorated_definition")
        .unwrap_or(function);
    if statement.parent().is_some_and(|parent| parent.kind() == "module") {
        return (true, None);
    }
    let Some(class) = direct_enclosing_class(function) else {
        return (false, None);
    };
    if ancestors(class)
        .into_iter()
        .any(|holder| holder.kind() == "function_definition")
    {
        return (false, None);
    }
    let class_name = parsed.text_of(class.child_by_field_name("name")).unwrap_or("");
    if class_name.starts_with("Test") || class_name.ends_with("TestCase") {
        (true, Some(class))
    } else {
        (false, None)
    }
}

fn is_fixture_decorated(parsed: &ParsedFile, function: Node<'_>, bindings: &HashMap<String, String>) -> bool {
    let Some(parent) = function
        .parent()
        .filter(|parent| parent.kind() == "decorated_definition")
    else {
        return false;
    };
    for child in named_children(parent) {
        if child.kind() != "decorator" || child.named_child_count() == 0 {
            continue;
        }
        let Some(expression) = child.named_child(0) else {
            continue;
        };
        let raw = if expression.kind() == "call" {
            fast_callee(parsed, expression)
        } else {
            Cow::Borrowed(parsed.node_text(expression))
        };
        let qualified = qualified_callee(&raw, bindings);
        let qualified = qualified.as_deref().unwrap_or(&raw);
        if matches!(qualified, "pytest.fixture" | "pytest_asyncio.fixture") || raw.rsplit('.').next() == Some("fixture")
        {
            return true;
        }
    }
    false
}

#[derive(Default)]
struct PythonEvidence<'tree> {
    asserts: FxHashMap<usize, Vec<Node<'tree>>>,
    direct: FxHashMap<usize, Vec<Node<'tree>>>,
    mocks: FxHashMap<usize, Vec<Node<'tree>>>,
    others: FxHashMap<usize, Vec<(Node<'tree>, String)>>,
}

fn pytest_assertion_callees(bindings: &HashMap<String, String>) -> FxHashSet<String> {
    let mut callees = FxHashSet::default();
    if bindings.get("pytest").map_or("pytest", String::as_str) == "pytest" {
        callees.extend(["pytest.raises", "pytest.warns", "pytest.fail"].map(str::to_string));
    }
    for (local, target) in bindings {
        if target == "pytest" {
            callees.extend(["raises", "warns", "fail"].map(|name| format!("{local}.{name}")));
        } else if matches!(target.as_str(), "pytest.raises" | "pytest.warns" | "pytest.fail") {
            callees.insert(local.clone());
        }
    }
    callees
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PythonCallKind {
    Direct,
    Mock,
}

fn python_call_kind(callee: &str, pytest_callees: &FxHashSet<String>) -> Option<PythonCallKind> {
    if pytest_callees.contains(callee) {
        return Some(PythonCallKind::Direct);
    }
    if !callee.contains("assert") && !callee.contains("expect") && !callee.ends_with(".fail") {
        return None;
    }
    let method = callee.rsplit('.').next().unwrap_or(callee);
    if MOCK_ASSERT_METHODS.contains(&method) {
        return Some(PythonCallKind::Mock);
    }
    if callee.starts_with("self.") && (method.starts_with("assert") || method == "fail") {
        return Some(PythonCallKind::Direct);
    }
    let helper = method.trim_start_matches('_');
    (helper.starts_with("assert_") || helper.starts_with("expect_")).then_some(PythonCallKind::Direct)
}

fn record_python_call<'tree>(
    evidence: &mut PythonEvidence<'tree>,
    call: Node<'tree>,
    callee: &str,
    pytest_callees: &FxHashSet<String>,
    candidate_helpers: &FxHashSet<String>,
) {
    let owners = enclosing_function_ids(call);
    if candidate_helpers.contains(callee) {
        for owner in owners {
            evidence
                .others
                .entry(owner)
                .or_default()
                .push((call, callee.to_string()));
        }
        return;
    }
    match python_call_kind(callee, pytest_callees) {
        Some(PythonCallKind::Direct) => {
            for owner in owners {
                evidence.direct.entry(owner).or_default().push(call);
            }
        }
        Some(PythonCallKind::Mock) => {
            for owner in owners {
                evidence.mocks.entry(owner).or_default().push(call);
            }
        }
        None => {}
    }
}

fn index_python_evidence<'tree>(
    parsed: &'tree ParsedFile,
    pytest_callees: &FxHashSet<String>,
    candidate_helpers: &FxHashSet<String>,
) -> PythonEvidence<'tree> {
    let mut evidence = PythonEvidence::default();
    for statement in parsed.nodes_of(&["assert_statement"]) {
        for owner in enclosing_function_ids(statement) {
            evidence.asserts.entry(owner).or_default().push(statement);
        }
    }
    for call in parsed.nodes_of(&["call"]) {
        let callee = fast_callee(parsed, call);
        record_python_call(&mut evidence, call, &callee, pytest_callees, candidate_helpers);
    }
    evidence
}

fn local_python_helpers<'tree>(
    functions: &[(Node<'tree>, String)],
    evidence: &PythonEvidence<'tree>,
) -> (FxHashSet<String>, FxHashMap<usize, FxHashSet<String>>) {
    let mut module_helpers = FxHashSet::default();
    let mut class_helpers: FxHashMap<usize, FxHashSet<String>> = FxHashMap::default();
    for (function, name) in functions {
        if name.is_empty()
            || name.starts_with("test_")
            || (!evidence.asserts.contains_key(&function.id())
                && !evidence.direct.contains_key(&function.id())
                && !evidence.mocks.contains_key(&function.id()))
        {
            continue;
        }
        if let Some(class) = direct_enclosing_class(*function) {
            class_helpers
                .entry(class.id())
                .or_default()
                .insert(format!("self.{name}"));
        } else {
            module_helpers.insert(name.clone());
        }
    }
    (module_helpers, class_helpers)
}

fn is_trivial_len_check(parsed: &ParsedFile, operators: &[&str], left: Node<'_>, right: Node<'_>) -> bool {
    if left.kind() != "call" || fast_callee(parsed, left) != "len" {
        return false;
    }
    let right = parsed.node_text(right).replace(' ', "");
    (operators == [">="] && right == "0") || (operators == [">"] && right == "-1")
}

fn is_existence_only_assert(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    if statement.named_child_count() == 0 {
        return false;
    }
    let Some(mut condition) = statement.named_child(0) else {
        return false;
    };
    while condition.kind() == "parenthesized_expression" && condition.named_child_count() == 1 {
        let Some(inner) = condition.named_child(0) else {
            break;
        };
        condition = inner;
    }
    if matches!(condition.kind(), "identifier" | "true") {
        return true;
    }
    if condition.kind() != "comparison_operator" || condition.named_child_count() != 2 {
        return false;
    }
    let mut cursor = condition.walk();
    let operators: Vec<_> = condition
        .children(&mut cursor)
        .filter(|child| !child.is_named())
        .map(|child| child.kind())
        .collect();
    let (Some(left), Some(right)) = (condition.named_child(0), condition.named_child(1)) else {
        return false;
    };
    if operators == ["is not"] && right.kind() == "none" {
        return true;
    }
    if operators == ["=="]
        && left.kind() == "identifier"
        && right.kind() == "identifier"
        && parsed.node_text(left) == parsed.node_text(right)
    {
        return true;
    }
    is_trivial_len_check(parsed, &operators, left, right)
}

fn python_integer(node: Option<Node<'_>>, parsed: &ParsedFile) -> Option<i128> {
    let node = node?;
    if node.kind() != "integer" {
        return None;
    }
    let raw = parsed.node_text(node);
    let cleaned: String = raw.chars().filter(|character| *character != '_').collect();
    let (negative, unsigned) = cleaned
        .strip_prefix('-')
        .map_or((false, cleaned.as_str()), |rest| (true, rest));
    let unsigned = unsigned.strip_prefix('+').unwrap_or(unsigned);
    let (radix, digits) = if let Some(digits) = unsigned.strip_prefix("0x").or_else(|| unsigned.strip_prefix("0X")) {
        (16, digits)
    } else if let Some(digits) = unsigned.strip_prefix("0b").or_else(|| unsigned.strip_prefix("0B")) {
        (2, digits)
    } else if let Some(digits) = unsigned.strip_prefix("0o").or_else(|| unsigned.strip_prefix("0O")) {
        (8, digits)
    } else {
        (10, unsigned)
    };
    if digits.is_empty()
        || (radix == 10 && digits.len() > 1 && digits.starts_with('0') && digits.bytes().any(|digit| digit != b'0'))
    {
        return None;
    }
    let value = i128::from_str_radix(digits, radix).ok()?;
    if negative { value.checked_neg() } else { Some(value) }
}

fn is_nonempty_range(parsed: &ParsedFile, arguments: Node<'_>) -> bool {
    if arguments.named_child_count() == 1 {
        return python_integer(arguments.named_child(0), parsed).is_some_and(|value| value > 0);
    }
    if arguments.named_child_count() == 2 {
        let start = python_integer(arguments.named_child(0), parsed);
        let stop = python_integer(arguments.named_child(1), parsed);
        return start.zip(stop).is_some_and(|(start, stop)| stop > start);
    }
    false
}

fn is_nonempty_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let (Some(function), Some(arguments)) = (
        node.child_by_field_name("function"),
        node.child_by_field_name("arguments"),
    ) else {
        return false;
    };
    let name = parsed.node_text(function);
    if matches!(name, "enumerate" | "reversed") && arguments.named_child_count() >= 1 {
        return is_nonempty_iterable(parsed, arguments.named_child(0));
    }
    name == "range" && is_nonempty_range(parsed, arguments)
}

fn is_nonempty_iterable(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "parenthesized_expression" && node.named_child_count() == 1 {
        return is_nonempty_iterable(parsed, node.named_child(0));
    }
    if matches!(node.kind(), "tuple" | "list" | "set" | "dictionary" | "array") {
        return node.named_child_count() > 0;
    }
    node.kind() == "call" && is_nonempty_call(parsed, node)
}

fn is_effective_guard(parsed: &ParsedFile, parent: Node<'_>, guard_kinds: &[&str]) -> bool {
    if !guard_kinds.contains(&parent.kind()) {
        return false;
    }
    !(matches!(parent.kind(), "for_statement" | "for_in_statement")
        && is_nonempty_iterable(parsed, parent.child_by_field_name("right")))
}

fn is_guarded(parsed: &ParsedFile, node: Node<'_>, owner_id: usize, guard_kinds: &[&str]) -> bool {
    let mut parent = node.parent();
    while let Some(current) = parent {
        if current.id() == owner_id {
            break;
        }
        if is_effective_guard(parsed, current, guard_kinds) {
            return true;
        }
        parent = current.parent();
    }
    false
}

fn evaluate_python_test(
    parsed: &ParsedFile,
    function: Node<'_>,
    name: &str,
    evidence: &PythonEvidence<'_>,
    asserting: &FxHashSet<String>,
) -> Option<Finding> {
    let empty = Vec::new();
    let asserts = evidence.asserts.get(&function.id()).unwrap_or(&empty);
    let direct = evidence.direct.get(&function.id()).unwrap_or(&empty);
    let mocks = evidence.mocks.get(&function.id()).unwrap_or(&empty);
    let mut non_mock = direct.to_vec();
    if let Some(others) = evidence.others.get(&function.id()) {
        non_mock.extend(
            others
                .iter()
                .filter(|(_, callee)| asserting.contains(callee))
                .map(|(node, _)| *node),
        );
    }
    let mut all_nodes = asserts.to_vec();
    all_nodes.extend(non_mock.iter().copied());
    all_nodes.extend(mocks.iter().copied());
    if all_nodes.is_empty() {
        return Some(finding(
            parsed,
            function,
            Severity::Error,
            format!("test '{name}' has no assertions; {PY_EMPTY_FIX}"),
        ));
    }
    if !asserts.is_empty()
        && non_mock.is_empty()
        && mocks.is_empty()
        && asserts
            .iter()
            .all(|statement| is_existence_only_assert(parsed, *statement))
    {
        return Some(finding(
            parsed,
            function,
            Severity::Warning,
            format!("test '{name}' only asserts existence or truthiness; {WEAK_FIX}"),
        ));
    }
    if !mocks.is_empty() && asserts.is_empty() && non_mock.is_empty() {
        return Some(finding(
            parsed,
            function,
            Severity::Warning,
            format!("test '{name}' only asserts mock calls; {MOCK_ONLY_FIX}"),
        ));
    }
    if all_nodes
        .iter()
        .all(|node| is_guarded(parsed, *node, function.id(), PYTHON_GUARD_KINDS))
    {
        return Some(finding(
            parsed,
            function,
            Severity::Warning,
            format!("test '{name}' guards every assertion inside a conditional or loop; {GUARDED_FIX}"),
        ));
    }
    None
}

fn python_weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    let name = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("");
    if !(name.starts_with("test_") || name.ends_with("_test.py")) || !is_python_test_module(parsed) {
        return Vec::new();
    }
    let functions: Vec<_> = parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .map(|function| {
            let name = parsed
                .text_of(function.child_by_field_name("name"))
                .unwrap_or("")
                .to_string();
            (function, name)
        })
        .collect();
    let bindings = import_bindings(parsed);
    let targets: Vec<_> = functions
        .iter()
        .filter_map(|(function, name)| {
            let (owned, class) = test_owner(parsed, *function, name);
            (owned && !is_fixture_decorated(parsed, *function, &bindings)).then_some((*function, name.clone(), class))
        })
        .collect();
    if targets.is_empty() {
        return Vec::new();
    }
    let candidates: FxHashSet<String> = functions
        .iter()
        .filter(|(_, name)| !name.is_empty() && !name.starts_with("test_"))
        .map(|(function, name)| {
            if direct_enclosing_class(*function).is_some() {
                format!("self.{name}")
            } else {
                name.clone()
            }
        })
        .collect();
    let evidence = index_python_evidence(parsed, &pytest_assertion_callees(&bindings), &candidates);
    let (module_helpers, class_helpers) = local_python_helpers(&functions, &evidence);
    let mut findings = Vec::new();
    for (function, name, owner_class) in targets {
        let mut asserting = module_helpers.clone();
        if let Some(class) = owner_class
            && let Some(class_helpers) = class_helpers.get(&class.id())
        {
            asserting.extend(class_helpers.iter().cloned());
        }
        if let Some(found) = evaluate_python_test(parsed, function, &name, &evidence, &asserting) {
            findings.push(found);
        }
    }
    findings
}

#[derive(Default)]
struct ScriptEvidence<'tree> {
    asserting_locals: FxHashSet<String>,
    callback_expects: FxHashMap<usize, Vec<(Node<'tree>, Vec<String>)>>,
    callback_other_nodes: FxHashMap<usize, Vec<Node<'tree>>>,
    callback_local_calls: FxHashMap<usize, Vec<(Node<'tree>, String)>>,
}

fn expect_matcher_chain(parsed: &ParsedFile, expect_call: Node<'_>) -> Vec<String> {
    let mut chain = Vec::new();
    let mut current = expect_call;
    while let Some(member) = current.parent().filter(|parent| parent.kind() == "member_expression") {
        if let Some(property) = member.child_by_field_name("property") {
            chain.push(parsed.node_text(property).to_string());
        }
        current = member
            .parent()
            .filter(|parent| parent.kind() == "call_expression")
            .unwrap_or(member);
    }
    chain
}

fn is_existence_matcher(chain: &[String]) -> bool {
    let Some(matcher) = chain.last().map(String::as_str) else {
        return false;
    };
    let negated = chain.iter().any(|part| part == "not");
    (matches!(matcher, "toBeDefined" | "toBeTruthy") && !negated)
        || (matches!(matcher, "toBeNull" | "toBeUndefined" | "toBeFalsy") && negated)
}

fn is_existence_expect(parsed: &ParsedFile, call: Node<'_>, chain: &[String]) -> bool {
    if is_existence_matcher(chain) {
        return true;
    }
    if !chain
        .last()
        .is_some_and(|matcher| matches!(matcher.as_str(), "toEqual" | "toStrictEqual" | "toMatchObject"))
    {
        return false;
    }
    let mut outer = call.parent();
    while let Some(current) = outer {
        if current.kind() == "call_expression" {
            break;
        }
        outer = current.parent();
    }
    let arguments = outer.and_then(|outer| outer.child_by_field_name("arguments"));
    arguments.is_some_and(|arguments| {
        arguments.named_child_count() == 1
            && arguments
                .named_child(0)
                .is_some_and(|argument| parsed.node_text(argument) == "expect.anything()")
    })
}

fn is_mock_matcher(chain: &[String]) -> bool {
    chain
        .last()
        .is_some_and(|matcher| matcher.starts_with("toHaveBeenCalled") || matcher.starts_with("toBeCalled"))
}

fn is_named_helper(callee: &str) -> bool {
    let name = callee.rsplit('.').next().unwrap_or(callee).trim_start_matches('_');
    name != "assert"
        && name != "expect"
        && ["assert", "expect"]
            .into_iter()
            .any(|prefix| name.starts_with(prefix) && name.len() > prefix.len())
}

fn candidate_script_helpers(parsed: &ParsedFile) -> FxHashMap<usize, String> {
    let mut helpers = FxHashMap::default();
    for node in parsed.nodes_of(&["function_declaration", "variable_declarator"]) {
        let Some(name_node) = node.child_by_field_name("name") else {
            continue;
        };
        let owner = if node.kind() == "function_declaration" {
            Some(node)
        } else {
            node.child_by_field_name("value")
        };
        let Some(owner) = owner else {
            continue;
        };
        if !matches!(
            owner.kind(),
            "function_declaration" | "arrow_function" | "function_expression"
        ) || name_node.kind() != "identifier"
        {
            continue;
        }
        helpers.insert(owner.id(), parsed.node_text(name_node).to_string());
    }
    helpers
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ScriptCallKind {
    Expect,
    Assert,
    Named,
    Local,
}

fn script_call_kind(callee: &str, helper_names: &FxHashSet<String>) -> Option<ScriptCallKind> {
    if helper_names.contains(callee) {
        return Some(ScriptCallKind::Local);
    }
    if !callee.contains("expect") && !callee.contains("assert") {
        return None;
    }
    if EXPECT_CALLEES.contains(&callee) {
        return Some(ScriptCallKind::Expect);
    }
    if callee == "assert" || callee.starts_with("assert.") {
        return Some(ScriptCallKind::Assert);
    }
    is_named_helper(callee).then_some(ScriptCallKind::Named)
}

fn record_script_call<'tree>(
    parsed: &ParsedFile,
    call: Node<'tree>,
    callee: &str,
    helper_bodies: &FxHashMap<usize, String>,
    callback_ids: &FxHashSet<usize>,
    evidence: &mut ScriptEvidence<'tree>,
    kind: ScriptCallKind,
) {
    let chain = (kind == ScriptCallKind::Expect).then(|| expect_matcher_chain(parsed, call));
    let marks_helper = matches!(kind, ScriptCallKind::Expect | ScriptCallKind::Assert);
    let mut ancestor = call.parent();
    while let Some(current) = ancestor {
        let id = current.id();
        if marks_helper && let Some(name) = helper_bodies.get(&id) {
            evidence.asserting_locals.insert(name.clone());
        }
        if callback_ids.contains(&id) {
            if let Some(chain) = &chain {
                evidence
                    .callback_expects
                    .entry(id)
                    .or_default()
                    .push((call, chain.clone()));
            } else if matches!(kind, ScriptCallKind::Assert | ScriptCallKind::Named) {
                evidence.callback_other_nodes.entry(id).or_default().push(call);
            } else {
                evidence
                    .callback_local_calls
                    .entry(id)
                    .or_default()
                    .push((call, callee.to_string()));
            }
        }
        ancestor = current.parent();
    }
}

fn evaluate_script_callback(parsed: &ParsedFile, callback: Node<'_>, evidence: &ScriptEvidence<'_>) -> Option<Finding> {
    let empty_expects = Vec::new();
    let expects = evidence.callback_expects.get(&callback.id()).unwrap_or(&empty_expects);
    let mut other_nodes = evidence
        .callback_other_nodes
        .get(&callback.id())
        .cloned()
        .unwrap_or_default();
    if let Some(locals) = evidence.callback_local_calls.get(&callback.id()) {
        other_nodes.extend(
            locals
                .iter()
                .filter(|(_, name)| evidence.asserting_locals.contains(name))
                .map(|(node, _)| *node),
        );
    }
    let mut all_nodes: Vec<_> = expects.iter().map(|(node, _)| *node).collect();
    all_nodes.extend(other_nodes.iter().copied());
    if all_nodes.is_empty() {
        return Some(finding(
            parsed,
            callback,
            Severity::Error,
            format!("test has no assertions; {SCRIPT_EMPTY_FIX}"),
        ));
    }
    if !expects.is_empty()
        && other_nodes.is_empty()
        && expects
            .iter()
            .all(|(call, chain)| is_existence_expect(parsed, *call, chain))
    {
        return Some(finding(
            parsed,
            callback,
            Severity::Warning,
            format!("test only asserts existence or truthiness; {WEAK_FIX}"),
        ));
    }
    if !expects.is_empty() && other_nodes.is_empty() && expects.iter().all(|(_, chain)| is_mock_matcher(chain)) {
        return Some(finding(
            parsed,
            callback,
            Severity::Warning,
            format!("test only asserts mock calls; {MOCK_ONLY_FIX}"),
        ));
    }
    if all_nodes
        .iter()
        .all(|node| is_guarded(parsed, *node, callback.id(), SCRIPT_GUARD_KINDS))
    {
        return Some(finding(
            parsed,
            callback,
            Severity::Warning,
            format!("test guards every assertion inside a conditional or loop; {GUARDED_FIX}"),
        ));
    }
    None
}

fn may_resolve_test(parsed: &ParsedFile) -> bool {
    if !script_scopes::SCRIPT_TEST_SUFFIXES
        .iter()
        .any(|suffix| parsed.path.ends_with(suffix))
    {
        return false;
    }
    let mut globals_left: FxHashSet<&str> = script_scopes::TEST_NAMES.iter().copied().collect();
    let root = parsed.root();
    for statement in parsed.nodes_of(&["import_statement"]) {
        let module = string_content(parsed, statement.child_by_field_name("source")).unwrap_or_default();
        let root_name = module.split('.').next().unwrap_or("");
        if script_scopes::FRAMEWORKS.contains(&root_name) || script_scopes::TEST_NAMES.contains(&root_name) {
            return true;
        }
        if !globals_left.is_empty() && statement.parent() == Some(root) {
            for local in script_scopes::imported_names(parsed, statement).keys() {
                globals_left.remove(local.as_str());
            }
        }
    }
    !globals_left.is_empty()
        && parsed
            .nodes_of(&["identifier"])
            .into_iter()
            .any(|node| globals_left.contains(parsed.node_text(node)))
}

fn script_weak_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !may_resolve_test(parsed) {
        return Vec::new();
    }
    let ScriptTests { resolution, callbacks } = script_scopes::resolved_tests(parsed);
    drop(resolution);
    if callbacks.is_empty() {
        return Vec::new();
    }
    let callback_ids: FxHashSet<usize> = callbacks.iter().map(|callback| callback.id()).collect();
    let helper_bodies = candidate_script_helpers(parsed);
    let helper_names: FxHashSet<String> = helper_bodies.values().cloned().collect();
    let mut evidence = ScriptEvidence::default();
    for call in parsed.nodes_of(&["call_expression"]) {
        let callee = fast_callee(parsed, call);
        if let Some(kind) = script_call_kind(&callee, &helper_names) {
            record_script_call(
                parsed,
                call,
                &callee,
                &helper_bodies,
                &callback_ids,
                &mut evidence,
                kind,
            );
        }
    }
    callbacks
        .into_iter()
        .filter_map(|callback| evaluate_script_callback(parsed, callback, &evidence))
        .collect()
}

pub(super) fn run(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test {
        return Vec::new();
    }
    match parsed.language {
        Language::Python => python_weak_tests(parsed),
        language if language.is_script() => script_weak_tests(parsed),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::testing::suite_b::test_support::{lines, parse};

    #[test]
    fn flags_assertion_free_and_existence_only_python_tests() {
        let source = concat!(
            "def compute(x: int) -> int:\n",
            "    return x + 1\n",
            "def test_no_assertions() -> None:\n",
            "    compute(1)\n",
            "def test_only_not_none() -> None:\n",
            "    result = compute(1)\n",
            "    assert result is not None\n",
            "def test_real_assertion() -> None:\n",
            "    assert compute(1) == 2\n",
        );
        let parsed = parse("tests/test_quality.py", source, Language::Python);
        let findings = run(&parsed);
        assert_eq!(lines(&findings), [(3, "error"), (5, "warning")]);
        assert_eq!(
            findings[0].message,
            "test 'test_no_assertions' has no assertions; assert observable outputs, state transitions, or expected errors"
        );
    }

    #[test]
    fn flags_assertion_free_and_existence_only_typescript_tests() {
        let source = concat!(
            "import { test, expect } from 'vitest';\n",
            "const work = (value: number) => value + 1;\n",
            "test('empty', () => {\n",
            "  work(1);\n",
            "});\n",
            "test('weak', () => {\n",
            "  const result = work(1);\n",
            "  expect(result).toBeDefined();\n",
            "});\n",
            "test('strong', () => {\n",
            "  expect(work(1)).toBe(2);\n",
            "});\n",
        );
        let parsed = parse("tests/quality.test.ts", source, Language::TypeScript);
        assert_eq!(lines(&run(&parsed)), [(3, "error"), (6, "warning")]);
    }

    #[test]
    fn allows_local_assertion_helpers_and_expect_element() {
        let python = concat!(
            "import pytest\n",
            "@pytest.fixture\n",
            "def test_server_settings() -> int:\n",
            "    return 1\n",
            "def _verify_result(value: int) -> None:\n",
            "    assert value == 2\n",
            "def test_delegates() -> None:\n",
            "    _verify_result(2)\n",
        );
        let parsed = parse("tests/test_helpers.py", python, Language::Python);
        assert!(run(&parsed).is_empty());

        let script = concat!(
            "import { test, expect } from 'vitest';\n",
            "const runCheck = (value: number): void => { expect(value).toBe(2); };\n",
            "const waitFor = async (fn: () => void): Promise<void> => { fn(); };\n",
            "test('delegates', () => { runCheck(2); });\n",
            "test('waitFor and soft expect', async () => { await waitFor(() => { expect.soft(2).toBe(2); }); });\n",
            "test('browser', async () => { await expect.element(document.body).toBeVisible(); });\n",
        );
        let parsed = parse("tests/helpers.test.ts", script, Language::TypeScript);
        assert!(run(&parsed).is_empty());
    }

    #[test]
    fn flags_mock_only_and_guarded_python_assertions() {
        let source = concat!(
            "import pytest\n",
            "def test_mock_only(client) -> None:\n",
            "    client.send()\n",
            "    client.send.assert_called_once()\n",
            "def test_mock_and_value(client) -> None:\n",
            "    res = client.send()\n",
            "    client.send.assert_called_once()\n",
            "    assert res == 200\n",
            "def test_if_guarded(flag: bool) -> None:\n",
            "    if flag:\n",
            "        assert 1 == 1\n",
            "def test_loop_guarded(items: list[int]) -> None:\n",
            "    for item in items:\n",
            "        assert item > 0\n",
            "def test_raises(flag: bool) -> None:\n",
            "    with pytest.raises(ValueError):\n",
            "        raise ValueError('bad')\n",
            "def test_top_level_plus_loop(items: list[int]) -> None:\n",
            "    assert len(items) > 0\n",
            "    for item in items:\n",
            "        assert item > 0\n",
        );
        let parsed = parse("tests/test_weak_more.py", source, Language::Python);
        assert_eq!(lines(&run(&parsed)), [(2, "warning"), (9, "warning"), (12, "warning")]);
    }

    #[test]
    fn flags_mock_only_and_guarded_typescript_assertions() {
        let source = concat!(
            "import { test, expect } from 'vitest';\n",
            "test('mock only', () => {\n",
            "  send();\n",
            "  expect(send).toHaveBeenCalledTimes(1);\n",
            "});\n",
            "test('mock plus value', () => {\n",
            "  const res = send();\n",
            "  expect(send).toBeCalledWith('a');\n",
            "  expect(res).toBe(200);\n",
            "});\n",
            "test('if guarded', () => {\n",
            "  if (ready) { expect(1).toBe(1); }\n",
            "});\n",
            "test('loop guarded', () => {\n",
            "  for (const x of items) { expect(x).toBeGreaterThan(0); }\n",
            "});\n",
            "test('top level plus loop', () => {\n",
            "  expect(items.length).toBeGreaterThan(0);\n",
            "  for (const x of items) { expect(x).toBeGreaterThan(0); }\n",
            "});\n",
        );
        let parsed = parse("tests/weak_more.test.ts", source, Language::TypeScript);
        assert_eq!(lines(&run(&parsed)), [(2, "warning"), (11, "warning"), (14, "warning")]);
    }

    #[test]
    fn scopes_class_helpers_and_ignores_nonempty_static_loops() {
        let source = concat!(
            "def testdata_path() -> str:\n",
            "    return '/tmp/data'\n",
            "class FakeClient:\n",
            "    def test_connection(self) -> bool:\n",
            "        return True\n",
            "def test_outer() -> None:\n",
            "    def test_nested() -> int:\n",
            "        return 1\n",
            "    assert test_nested() == 1\n",
            "class TestOrders:\n",
            "    def _check_total(self, val: int) -> None:\n",
            "        assert val == 10\n",
            "    def test_uses_helper(self) -> None:\n",
            "        self._check_total(10)\n",
            "    def test_empty_method(self) -> None:\n",
            "        testdata_path()\n",
            "def test_static_loop() -> None:\n",
            "    for item in [1]:\n",
            "        assert item == 1\n",
        );
        let parsed = parse("tests/test_scoped.py", source, Language::Python);
        assert_eq!(lines(&run(&parsed)), [(15, "error")]);
    }
}
