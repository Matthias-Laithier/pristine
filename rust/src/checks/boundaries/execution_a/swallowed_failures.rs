//! SAFE-4: handlers that hide a failure.

use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{self, Bindings, body_text, call_function, compact_node, normalized, statements_of, text};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::clients::script_calls::{DECLARATION_FIELDS, bound_names, declaration_names};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{module_statements, subtree_nodes};
use crate::syntax::python_scopes::all_parameter_names;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-4";
const PROPAGATE_HINT: &str = "handle a specific recoverable case, translate it while keeping the cause, or let it propagate — do NOT silence it by logging before returning a fallback or listing broad exception tuples";
const NARROW_HINT: &str = "narrow the catch to the expected error, or let the failure propagate — do NOT silence it by logging and returning a fallback";
const RETURN_KEYWORD: &str = "return ";

const EXPECTED_EXCEPTIONS: &[&str] = &[
    "FileNotFoundError",
    "FileExistsError",
    "ProcessLookupError",
    "StopIteration",
    "StopAsyncIteration",
    "CancelledError",
    "ImportError",
    "ModuleNotFoundError",
    "NameError",
    "KeyboardInterrupt",
    "EOFError",
    "Empty",
    "QueueEmpty",
];
const FAILING_ASSERTIONS: &[&str] = &["fail", "pytest.fail"];
const ASSERTION_CATCHERS: &[&str] = &["", "BaseException", "AssertionError"];

const LOGGING_LEVELS: &[&str] = &[
    "debug",
    "info",
    "warning",
    "warn",
    "error",
    "exception",
    "critical",
    "fatal",
    "log",
];
const LOGGER_FACTORIES: &[&str] = &[
    "logging.getLogger",
    "structlog.get_logger",
    "structlog.getLogger",
    "structlog.stdlib.get_logger",
];
const LOGGER_DERIVATIONS: &[&str] = &["bind", "new", "opt", "getChild"];
const BROAD_EXCEPTIONS: &[&str] = &["", "Exception", "BaseException"];
const SILENT_BODIES: &[&str] = &["pass", "..."];
const EMPTY_RESULT_BODIES: &[&str] = &[
    "continue",
    "return",
    "return None",
    "return []",
    "return {}",
    "return \"\"",
    "return ''",
    "return ()",
    "return set()",
    "return False",
];
const LOGGED_DEFAULT_EXTRAS: &[&str] = &["return 0"];

const SCRIPT_EMPTY_BODIES: &[&str] = &[
    "",
    "return",
    "return null",
    "return undefined",
    "return []",
    "return {}",
    "return \"\"",
    "return ''",
    "return ``",
];
const SCRIPT_LOGGED_EXTRAS: &[&str] = &["return false", "return 0"];

static LOGGING_FUNCTIONS: LazyLock<FxHashSet<String>> =
    LazyLock::new(|| LOGGING_LEVELS.iter().map(|level| format!("logging.{level}")).collect());

struct HandlerScope {
    logging_callees: FxHashSet<String>,
    default_constants: FxHashSet<String>,
}

#[inline]
fn in_list(values: &[&str], value: &str) -> bool {
    values.contains(&value)
}

fn python_logged_defaults() -> FxHashSet<&'static str> {
    let mut values: FxHashSet<&'static str> = EMPTY_RESULT_BODIES
        .iter()
        .copied()
        .filter(|body| *body != "continue" && *body != "return")
        .collect();
    values.extend(LOGGED_DEFAULT_EXTRAS);
    values
}

fn script_logged_defaults() -> FxHashSet<&'static str> {
    let mut values: FxHashSet<&'static str> = SCRIPT_EMPTY_BODIES
        .iter()
        .copied()
        .filter(|body| !body.is_empty() && *body != "return")
        .collect();
    values.extend(SCRIPT_LOGGED_EXTRAS);
    values
}

fn returned_values(defaults: &FxHashSet<&'static str>) -> FxHashSet<String> {
    defaults
        .iter()
        .filter_map(|body| body.strip_prefix(RETURN_KEYWORD))
        .map(str::to_string)
        .collect()
}

fn is_default_return_candidate(
    parsed: &ParsedFile,
    last: Node<'_>,
    defaults: &FxHashSet<&'static str>,
) -> Option<String> {
    if last.kind() != "return_statement" {
        return None;
    }
    let result = normalized(parsed, last);
    if defaults.contains(result.as_str()) {
        return Some(result);
    }
    if last.named_child_count() == 1 && last.named_child(0).is_some_and(|child| child.kind() == "identifier") {
        return Some(result);
    }
    None
}

fn logged_default(
    parsed: &ParsedFile,
    log_fns: &[Node<'_>],
    result: &str,
    defaults: &FxHashSet<&'static str>,
    scope: &HandlerScope,
) -> Option<String> {
    if !log_fns
        .iter()
        .all(|function| scope.logging_callees.contains(compact_node(parsed, *function).as_str()))
    {
        return None;
    }
    let returned = result.strip_prefix(RETURN_KEYWORD).unwrap_or(result);
    let is_default = defaults.contains(result) || (returned != result && scope.default_constants.contains(returned));
    is_default.then(|| result.to_string())
}

fn asserts_failure(parsed: &ParsedFile, clause: Node<'_>, names: &FxHashSet<String>) -> bool {
    if names.iter().any(|name| in_list(ASSERTION_CATCHERS, name)) {
        return false;
    }
    let Some(attempt) = clause.parent() else {
        return false;
    };
    let bodies: Vec<Node<'_>> = named_children(attempt)
        .into_iter()
        .filter(|child| child.kind() == "block")
        .collect();
    let statements = bodies.first().map(|body| statements_of(*body)).unwrap_or_default();
    let Some(last) = statements.last() else {
        return false;
    };
    let call = if last.kind() == "expression_statement" {
        named_children(*last).into_iter().next()
    } else {
        Some(*last)
    };
    let Some(call) = call else {
        return false;
    };
    crate::syntax::CALL_KINDS.contains(&call.kind())
        && FAILING_ASSERTIONS.contains(&normalized(parsed, call).split('(').next().unwrap_or(""))
}

fn qualified_of(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings) -> String {
    common::qualified(&compact_node(parsed, node), bindings).unwrap_or_default()
}

fn is_logger(parsed: &ParsedFile, node: Node<'_>, bindings: &Bindings, loggers: &FxHashSet<String>) -> bool {
    if node.kind() != "call" {
        return loggers.contains(&compact_node(parsed, node))
            || qualified_of(parsed, node, bindings) == "loguru.logger";
    }
    let Some(function) = node.child_by_field_name("function") else {
        return false;
    };
    if LOGGER_FACTORIES.contains(&qualified_of(parsed, function, bindings).as_str()) {
        return true;
    }
    let receiver = (function.kind() == "attribute")
        .then(|| function.child_by_field_name("object"))
        .flatten();
    receiver.is_some_and(|receiver| {
        LOGGER_DERIVATIONS.contains(&text(parsed, function.child_by_field_name("attribute")))
            && is_logger(parsed, receiver, bindings, loggers)
    })
}

fn is_logging_callee(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &Bindings,
    loggers: &FxHashSet<String>,
) -> bool {
    let receiver = (function.kind() == "attribute")
        .then(|| function.child_by_field_name("object"))
        .flatten();
    let qualified = qualified_of(parsed, function, bindings);
    LOGGING_FUNCTIONS.contains(&qualified)
        || receiver.is_some_and(|receiver| is_logger(parsed, receiver, bindings, loggers))
}

fn default_constants(
    parsed: &ParsedFile,
    counts: &FxHashMap<String, usize>,
    default_values: &FxHashSet<String>,
    left_field: &str,
    right_field: &str,
    assignment_kind: &str,
) -> FxHashSet<String> {
    module_statements(parsed.root())
        .into_iter()
        .filter(|statement| statement.kind() == assignment_kind)
        .filter_map(|statement| {
            let left = statement.child_by_field_name(left_field)?;
            if left.kind() != "identifier" {
                return None;
            }
            let right = statement.child_by_field_name(right_field)?;
            let name = parsed.node_text(left);
            (default_values.contains(normalized(parsed, right).as_str()) && counts.get(name).copied().unwrap_or(0) == 1)
                .then(|| name.to_string())
        })
        .collect()
}

fn python_scope(parsed: &ParsedFile, default_values: &FxHashSet<String>) -> HandlerScope {
    let pairs: Vec<(String, Node<'_>)> = parsed
        .nodes_of(&["assignment"])
        .into_iter()
        .filter_map(|node| {
            let left = node.child_by_field_name("left")?;
            let right = node.child_by_field_name("right")?;
            Some((compact_node(parsed, left), right))
        })
        .collect();
    let params = all_parameter_names(parsed);
    let shadowed: FxHashSet<&str> = pairs
        .iter()
        .map(|(target, _)| target.as_str())
        .chain(params.iter().map(String::as_str))
        .collect();
    let bindings: Bindings = common::python_bindings(parsed)
        .into_iter()
        .filter(|(name, _)| !shadowed.contains(name.as_str()))
        .collect();
    let mut loggers: FxHashSet<String> = FxHashSet::default();
    loop {
        let mut found: FxHashSet<String> = FxHashSet::default();
        for (target, value) in &pairs {
            if is_logger(parsed, *value, &bindings, &loggers) {
                found.insert(target.clone());
            }
        }
        let grows = found.iter().any(|target| !loggers.contains(target));
        loggers.extend(found);
        if !grows {
            break;
        }
    }
    let not_loggers: FxHashSet<String> = pairs
        .iter()
        .filter(|(_, value)| !is_logger(parsed, *value, &bindings, &loggers))
        .map(|(target, _)| target.clone())
        .collect();
    loggers.retain(|target| !not_loggers.contains(target) && !params.contains(target));

    let mut callees: FxHashSet<String> = parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("function"))
        .filter(|function| is_logging_callee(parsed, *function, &bindings, &loggers))
        .map(|function| compact_node(parsed, function))
        .collect();
    let definitions: FxHashSet<&str> = parsed
        .nodes_of(&["function_definition", "class_definition"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("name"))
        .map(|name| parsed.node_text(name))
        .collect();
    let print_shadowed = bindings.contains_key("print")
        || definitions.contains("print")
        || pairs.iter().any(|(target, _)| target == "print")
        || params.iter().any(|param| param == "print");
    if !print_shadowed {
        callees.insert("print".to_string());
    }
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    for (target, _) in &pairs {
        *counts.entry(target.clone()).or_default() += 1;
    }
    for param in &params {
        *counts.entry(param.clone()).or_default() += 1;
    }
    HandlerScope {
        logging_callees: callees,
        default_constants: default_constants(parsed, &counts, default_values, "left", "right", "assignment"),
    }
}

fn caught_names(parsed: &ParsedFile, caught: Option<Node<'_>>) -> FxHashSet<String> {
    let caught = caught.map(|node| {
        if node.kind() == "as_pattern" {
            named_children(node).into_iter().next().unwrap_or(node)
        } else {
            node
        }
    });
    let Some(caught) = caught else {
        return [String::new()].into_iter().collect();
    };
    normalized(parsed, caught)
        .trim_matches(|ch| matches!(ch, '(' | ')'))
        .split(',')
        .map(|name| {
            let name = name.trim();
            name.rsplit('.').next().unwrap_or(name).to_string()
        })
        .collect()
}

fn falls_back(clause: Node<'_>) -> bool {
    let Some(attempt) = clause.parent() else {
        return false;
    };
    let Some(body) = attempt.child_by_field_name("body") else {
        return false;
    };
    named_children(attempt)
        .iter()
        .any(|child| child.kind() == "else_clause")
        || subtree_nodes(body)
            .into_iter()
            .any(|node| node.kind() == "return_statement")
}

fn python_verdict(
    parsed: &ParsedFile,
    clause: Node<'_>,
    names: &FxHashSet<String>,
    body: Option<&str>,
) -> Option<(Severity, String)> {
    let body = body?;
    let silent = in_list(SILENT_BODIES, body);
    if !silent && !in_list(EMPTY_RESULT_BODIES, body) {
        return None;
    }
    if asserts_failure(parsed, clause, names) {
        return None;
    }
    let is_broad = names.iter().any(|name| in_list(BROAD_EXCEPTIONS, name));
    if silent && is_broad {
        return Some((
            Severity::Error,
            format!("swallows every failure with '{body}'; catch only what this code can recover from"),
        ));
    }
    if silent && !names.iter().all(|name| in_list(EXPECTED_EXCEPTIONS, name)) && !falls_back(clause) {
        return Some((
            Severity::Warning,
            format!("discards the failure with '{body}'; {PROPAGATE_HINT}, or state it with suppress"),
        ));
    }
    if !silent && is_broad {
        return Some((
            Severity::Warning,
            format!("turns every failure into '{body}'; {PROPAGATE_HINT}"),
        ));
    }
    None
}

fn logged_verdict(
    parsed: &ParsedFile,
    names: &FxHashSet<String>,
    statements: &[Node<'_>],
    scope: &HandlerScope,
    defaults: &FxHashSet<&'static str>,
) -> Option<(Severity, String)> {
    if statements.len() <= 1 || !names.iter().any(|name| in_list(BROAD_EXCEPTIONS, name)) {
        return None;
    }
    let last = *statements.last()?;
    let candidate = is_default_return_candidate(parsed, last, defaults)?;
    let log_fns: Vec<Node<'_>> = statements[..statements.len() - 1]
        .iter()
        .filter_map(|statement| call_function(*statement))
        .collect();
    if log_fns.len() != statements.len() - 1 {
        return None;
    }
    let result = logged_default(parsed, &log_fns, &candidate, defaults, scope)?;
    Some((
        Severity::Warning,
        format!("only logs, then does '{result}', which hides the failure; {NARROW_HINT}"),
    ))
}

fn python_swallows(parsed: &ParsedFile, clauses: &[Node<'_>]) -> Vec<Finding> {
    let defaults = python_logged_defaults();
    let returned = returned_values(&defaults);
    let mut scope: Option<HandlerScope> = None;
    let mut findings = Vec::new();
    for clause in clauses {
        let caught = clause.child_by_field_name("value");
        let Some(block) = named_children(*clause).last().copied() else {
            continue;
        };
        let names = caught_names(parsed, caught);
        let statements = statements_of(block);
        let body = body_text(parsed, &statements);
        let verdict = python_verdict(parsed, *clause, &names, body.as_deref()).or_else(|| {
            if scope.is_none() {
                scope = Some(python_scope(parsed, &returned));
            }
            logged_verdict(
                parsed,
                &names,
                &statements,
                scope.as_ref().expect("scope computed"),
                &defaults,
            )
        });
        if let Some((severity, detail)) = verdict {
            let head = match caught {
                Some(caught) => format!("except {}", {
                    let value = parsed.node_text(caught);
                    value.split_whitespace().collect::<Vec<_>>().join(" ")
                }),
                None => "except".to_string(),
            };
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(*clause),
                severity,
                format!("'{head}' {detail}"),
            ));
        }
    }
    findings
}

fn script_bound_counts(parsed: &ParsedFile) -> FxHashMap<String, usize> {
    let mut counts: FxHashMap<String, usize> = FxHashMap::default();
    let kinds: Vec<&str> = DECLARATION_FIELDS
        .iter()
        .map(|(kind, _)| *kind)
        .chain(["formal_parameters", "import_statement"])
        .collect();
    for kind in kinds {
        for node in parsed.nodes_of(&[kind]) {
            let names = if kind == "formal_parameters" {
                bound_names(parsed, Some(node))
            } else {
                declaration_names(parsed, node, true)
            };
            for name in names {
                *counts.entry(name).or_default() += 1;
            }
        }
    }
    counts
}

fn script_logging_callees(parsed: &ParsedFile, names: &FxHashMap<String, usize>) -> FxHashSet<String> {
    if names.get("console").copied().unwrap_or(0) > 0 {
        return FxHashSet::default();
    }
    parsed
        .nodes_of(&["call_expression"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("function"))
        .filter(|function| {
            function.kind() == "member_expression" && text(parsed, function.child_by_field_name("object")) == "console"
        })
        .map(|function| compact_node(parsed, function))
        .collect()
}

fn script_default_constants(
    parsed: &ParsedFile,
    names: &FxHashMap<String, usize>,
    default_values: &FxHashSet<String>,
) -> FxHashSet<String> {
    let mut constants = FxHashSet::default();
    for statement in module_statements(parsed.root()) {
        if statement.kind() != "lexical_declaration" || statement.child(0).is_none_or(|child| child.kind() != "const") {
            continue;
        }
        for declarator in named_children(statement) {
            let Some(name) = declarator.child_by_field_name("name") else {
                continue;
            };
            if name.kind() != "identifier" {
                continue;
            }
            let Some(value) = declarator.child_by_field_name("value") else {
                continue;
            };
            let name_text = parsed.node_text(name);
            if default_values.contains(normalized(parsed, value).as_str())
                && names.get(name_text).copied().unwrap_or(0) == 1
            {
                constants.insert(name_text.to_string());
            }
        }
    }
    constants
}

fn script_scope(parsed: &ParsedFile, default_values: &FxHashSet<String>) -> HandlerScope {
    let names = script_bound_counts(parsed);
    HandlerScope {
        logging_callees: script_logging_callees(parsed, &names),
        default_constants: script_default_constants(parsed, &names, default_values),
    }
}

fn console_log_fns<'a>(parsed: &ParsedFile, statements: &[Node<'a>]) -> Option<Vec<Node<'a>>> {
    let mut functions = Vec::with_capacity(statements.len());
    for statement in statements {
        let function = call_function(*statement)?;
        if function.kind() != "member_expression" || text(parsed, function.child_by_field_name("object")) != "console" {
            return None;
        }
        functions.push(function);
    }
    Some(functions)
}

fn hidden_shape(
    parsed: &ParsedFile,
    body: Node<'_>,
    scope: &mut Option<HandlerScope>,
    defaults: &FxHashSet<&'static str>,
    returned: &FxHashSet<String>,
) -> Option<String> {
    let statements = statements_of(body);
    let body_text = body_text(parsed, &statements);
    match body_text.as_deref() {
        Some("") => return Some("is empty".to_string()),
        Some(value) if in_list(SCRIPT_EMPTY_BODIES, value) => {
            return Some(format!("only does '{value}'"));
        }
        Some(_) => return None,
        None => {}
    }
    let candidate = is_default_return_candidate(parsed, *statements.last()?, defaults)?;
    let log_fns = console_log_fns(parsed, &statements[..statements.len() - 1])?;
    if scope.is_none() {
        *scope = Some(script_scope(parsed, returned));
    }
    let result = logged_default(
        parsed,
        &log_fns,
        &candidate,
        defaults,
        scope.as_ref().expect("scope computed"),
    )?;
    Some(format!("only logs, then does '{result}'"))
}

fn script_swallows(parsed: &ParsedFile, clauses: &[Node<'_>]) -> Vec<Finding> {
    let defaults = script_logged_defaults();
    let returned = returned_values(&defaults);
    let mut scope: Option<HandlerScope> = None;
    let mut findings = Vec::new();
    for clause in clauses {
        let body = clause.child_by_field_name("body").unwrap_or(*clause);
        if let Some(shape) = hidden_shape(parsed, body, &mut scope, &defaults, &returned) {
            findings.push(common::finding(
                parsed,
                CHECK_ID,
                line_of(*clause),
                Severity::Warning,
                format!("catch block {shape}, which hides the failure; {NARROW_HINT}"),
            ));
        }
    }
    findings
}

pub fn check_swallowed_failures(parsed: &ParsedFile) -> Vec<Finding> {
    match parsed.language {
        Language::Python => {
            let clauses = parsed.nodes_of(&["except_clause"]);
            python_swallows(parsed, &clauses)
        }
        language if language.is_script() => {
            let clauses = parsed.nodes_of(&["catch_clause"]);
            script_swallows(parsed, &clauses)
        }
        _ => Vec::new(),
    }
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Swallowed Failures",
    summary: "Handlers that hide a failure: silent Python excepts and empty or empty-returning JS/TS/JSX/TSX catches.",
    languages: CheckLanguages::All,
    run: check_swallowed_failures,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn findings(path: &str, language: Language, source: &str) -> Vec<Finding> {
        check_swallowed_failures(&common::parse(path, language, source))
    }

    fn script_findings(body: &str) -> Vec<Finding> {
        findings(
            "load.ts",
            Language::TypeScript,
            &format!("try {{ read(path); }} catch (error) {body}\n"),
        )
    }

    const LOGGING_HEAD: &str = "import logging\n\nLOG = logging.getLogger(__name__)\nFALLBACK = None\n";

    fn python_except(caught: &str, body: &str, tail: &str, head: &str) -> String {
        format!("{head}def load(path):\n    try:\n        read(path)\n    {caught}:\n        {body}\n{tail}")
    }

    #[test]
    fn python_silent_and_empty_returns_are_reported() {
        let cases = [
            (python_except("except", "pass", "", ""), Some((4, Severity::Error))),
            (
                python_except("except Exception as error", "...", "", ""),
                Some((4, Severity::Error)),
            ),
            (
                python_except("except (KeyError, BaseException)", "return []", "", ""),
                Some((4, Severity::Warning)),
            ),
            (
                python_except("except Exception", "continue", "", ""),
                Some((4, Severity::Warning)),
            ),
            (
                python_except("except Exception", "return False", "", ""),
                Some((4, Severity::Warning)),
            ),
            (python_except("except Exception", "return True", "", ""), None),
            (
                python_except("except Exception", "log(path)\n        raise", "", ""),
                None,
            ),
            (
                python_except("except ValueError", "pass", "", ""),
                Some((4, Severity::Warning)),
            ),
            (python_except("except ValueError", "return None", "", ""), None),
            (
                python_except("except (FileNotFoundError, DocumentNotFoundError)", "pass", "", ""),
                Some((4, Severity::Warning)),
            ),
            (
                python_except(
                    "except ValueError",
                    "pass",
                    "    else:\n        raise Rejected(path)\n",
                    "",
                ),
                None,
            ),
        ];
        for (source, expected) in cases {
            let found = findings("load.py", Language::Python, &source);
            let actual = found.first().map(|finding| (finding.line, finding.severity));
            assert_eq!(actual, expected, "{source}");
            assert!(found.len() <= 1, "{source}");
        }
    }

    #[test]
    fn python_assertions_and_narrow_fallbacks_are_exempt() {
        let asserted = python_except("except ValueError", "pass", "", "")
            .replace("read(path)", "read(path)\n        pytest.fail(path)");
        assert!(findings("load.py", Language::Python, &asserted).is_empty());
        let bare_asserted =
            python_except("except", "pass", "", "").replace("read(path)", "read(path)\n        pytest.fail(path)");
        assert_eq!(
            findings("load.py", Language::Python, &bare_asserted)
                .first()
                .map(|finding| (finding.line, finding.severity)),
            Some((5, Severity::Error))
        );
        let fallback = "def port(text):\n    try:\n        return int(text)\n    except ValueError:\n        pass\n    return 80\n";
        assert!(findings("port.py", Language::Python, fallback).is_empty());
    }

    #[test]
    fn python_logging_that_returns_a_fallback_is_reported() {
        let source = python_except("except Exception", "print(path)\n        return None", "", "");
        assert_eq!(
            findings("load.py", Language::Python, &source)
                .first()
                .map(|finding| (finding.line, finding.severity)),
            Some((4, Severity::Warning))
        );
        let with_logging = python_except(
            "except Exception",
            "logging.exception(path)\n        return None",
            "",
            LOGGING_HEAD,
        );
        assert_eq!(
            findings("load.py", Language::Python, &with_logging)
                .first()
                .map(|finding| (finding.line, finding.severity)),
            Some((8, Severity::Warning))
        );
        let with_logger = python_except(
            "except Exception",
            "logger.error(path)\n        return None",
            "",
            LOGGING_HEAD,
        );
        assert!(findings("load.py", Language::Python, &with_logger).is_empty());
        let constant_fallback = python_except(
            "except (KeyError, Exception)",
            "LOG.warning(path)\n        return FALLBACK",
            "",
            LOGGING_HEAD,
        );
        let integer_fallback = format!("{LOGGING_HEAD}FALLBACK = 80\n")
            + &python_except("except Exception", "LOG.warning(path)\n        return FALLBACK", "", "");
        assert_eq!(
            findings("load.py", Language::Python, &constant_fallback)
                .first()
                .map(|finding| (finding.line, finding.severity)),
            Some((8, Severity::Warning))
        );
        assert!(findings("load.py", Language::Python, &integer_fallback).is_empty());
    }

    #[test]
    fn python_unknown_loggers_are_not_logging() {
        let shadowed = python_except(
            "except Exception",
            "logger.error(path)\n        return 0",
            "def report(logger):\n    logger.info(1)\n",
            "from loguru import logger\n",
        );
        assert!(findings("load.py", Language::Python, &shadowed).is_empty());
        let loguru = python_except(
            "except Exception",
            "logger.error(path)\n        return 0",
            "",
            "from loguru import logger\n",
        );
        assert_eq!(
            findings("load.py", Language::Python, &loguru)
                .first()
                .map(|finding| (finding.line, finding.severity)),
            Some((5, Severity::Warning))
        );
        let built_up = python_except(
            "except Exception",
            "self.log.bind(path=path).error(path)\n        return []",
            "",
            "import structlog\n\nself.log = structlog.get_logger()\n",
        );
        assert_eq!(
            findings("load.py", Language::Python, &built_up)
                .first()
                .map(|finding| (finding.line, finding.severity)),
            Some((7, Severity::Warning))
        );
    }

    #[test]
    fn script_catch_bodies_are_classified() {
        let cases = [
            ("{}", Some((1, Severity::Warning))),
            ("{ /* best effort */ }", Some((1, Severity::Warning))),
            ("{ return null; }", Some((1, Severity::Warning))),
            ("{ return {}; }", Some((1, Severity::Warning))),
            ("{ return false; }", None),
            ("{ throw new LoadFailed(path, { cause: error }); }", None),
            ("{ console.error(error); return null; }", Some((1, Severity::Warning))),
            ("{ logger.warn(error); return null; }", None),
            (
                "{ console.error(error); return Response.json({ error: 'failed' }, { status: 500 }); }",
                None,
            ),
            ("{ console.error(error); throw error; }", None),
        ];
        for (body, expected) in cases {
            let found = script_findings(body);
            assert_eq!(
                found.first().map(|finding| (finding.line, finding.severity)),
                expected,
                "{body}"
            );
        }
    }

    #[test]
    fn script_logged_default_constants_resolve_console_and_shadowing() {
        let body = "try { read(path); } catch (error) { console.warn(error); return defaultConfig; }\n";
        for (head, expected) in [
            ("const defaultConfig = {};\n", Some((2, Severity::Warning))),
            ("const defaultConfig = { retries: 3 };\n", None),
            ("let defaultConfig = {};\n", None),
            (
                "const defaultConfig = {};\nimport { console } from './terminal';\n",
                None,
            ),
        ] {
            let source = format!("{head}{body}");
            let found = findings("load.ts", Language::TypeScript, &source);
            assert_eq!(
                found.first().map(|finding| (finding.line, finding.severity)),
                expected,
                "{head}"
            );
        }
    }
}
