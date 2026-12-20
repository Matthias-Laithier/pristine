use std::sync::LazyLock;

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::HandlerScope;
use super::verdicts::python_default_constants;
use crate::checks::boundaries::execution_a::common::{self, Bindings, compact_node, text};
use crate::syntax::ParsedFile;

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

static LOGGING_FUNCTIONS: LazyLock<FxHashSet<String>> =
    LazyLock::new(|| LOGGING_LEVELS.iter().map(|level| format!("logging.{level}")).collect());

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
    let receiver = function
        .child_by_field_name("object")
        .filter(|_| function.kind() == "attribute");
    receiver.is_some_and(|receiver| {
        LOGGER_DERIVATIONS.contains(&text(parsed, function.child_by_field_name("attribute")))
            && is_logger(parsed, receiver, bindings, loggers)
    })
}

fn logger_bindings(parsed: &ParsedFile, pairs: &[(String, Node<'_>)], params: &[String]) -> Bindings {
    let shadowed: FxHashSet<&str> = pairs
        .iter()
        .map(|(target, _)| target.as_str())
        .chain(params.iter().map(String::as_str))
        .collect();
    parsed
        .import_bindings_ref()
        .iter()
        .filter(|(name, _)| !shadowed.contains(name.as_str()))
        .map(|(name, target)| (name.clone(), target.clone()))
        .collect()
}

fn collect_loggers(
    parsed: &ParsedFile,
    pairs: &[(String, Node<'_>)],
    bindings: &Bindings,
    params: &[String],
) -> FxHashSet<String> {
    let mut loggers = FxHashSet::default();
    loop {
        let found: FxHashSet<String> = pairs
            .iter()
            .filter(|(_, value)| is_logger(parsed, *value, bindings, &loggers))
            .map(|(target, _)| target.clone())
            .collect();
        let previous = loggers.len();
        loggers.extend(found);
        if loggers.len() == previous {
            break;
        }
    }
    let not_loggers: FxHashSet<String> = pairs
        .iter()
        .filter(|(_, value)| !is_logger(parsed, *value, bindings, &loggers))
        .map(|(target, _)| target.clone())
        .collect();
    loggers.retain(|target| !not_loggers.contains(target) && !params.contains(target));
    loggers
}

fn is_logging_callee(
    parsed: &ParsedFile,
    function: Node<'_>,
    bindings: &Bindings,
    loggers: &FxHashSet<String>,
) -> bool {
    let receiver = function
        .child_by_field_name("object")
        .filter(|_| function.kind() == "attribute");
    let qualified = qualified_of(parsed, function, bindings);
    LOGGING_FUNCTIONS.contains(&qualified)
        || receiver.is_some_and(|receiver| is_logger(parsed, receiver, bindings, loggers))
}

fn logging_callees(
    parsed: &ParsedFile,
    pairs: &[(String, Node<'_>)],
    params: &[String],
    bindings: &Bindings,
    loggers: &FxHashSet<String>,
) -> FxHashSet<String> {
    let mut callees: FxHashSet<String> = parsed
        .nodes_of(&["call"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("function"))
        .filter(|function| is_logging_callee(parsed, *function, bindings, loggers))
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
    callees.extend((!print_shadowed).then(|| "print".to_string()));
    callees
}

pub fn python_scope(parsed: &ParsedFile, default_values: &FxHashSet<String>) -> HandlerScope {
    let pairs: Vec<(String, Node<'_>)> = parsed
        .nodes_of(&["assignment"])
        .into_iter()
        .filter_map(|node| {
            let left = node.child_by_field_name("left")?;
            let right = node.child_by_field_name("right")?;
            Some((compact_node(parsed, left), right))
        })
        .collect();
    let params = parsed.all_parameter_names_ref();
    let bindings = logger_bindings(parsed, &pairs, params);
    let loggers = collect_loggers(parsed, &pairs, &bindings, params);
    let callees = logging_callees(parsed, &pairs, params, &bindings, &loggers);
    let mut counts = FxHashMap::default();
    for name in pairs.iter().map(|(target, _)| target).chain(params.iter()) {
        *counts.entry(name.clone()).or_default() += 1;
    }
    HandlerScope {
        logging_callees: callees,
        default_constants: python_default_constants(parsed, &counts, default_values, "left", "right", "assignment"),
    }
}
