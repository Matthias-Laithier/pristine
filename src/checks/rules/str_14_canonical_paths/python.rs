use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::python_literals::py_str;
use super::shared::{TRIVIAL_LITERALS, expand_bindings, has_open_word, matching_calls, path_finding};
use crate::reports::findings::Finding;
use crate::syntax::ParsedFile;
use crate::syntax::python_calls::{import_bindings_ref, keyword_values, positional_arguments};

const PYTHON_PATH_CALLS: &[&str] = &["pathlib.Path", "os.path.join", "os.path.abspath", "os.path.expanduser"];
const PY_IMPORT_MODS: &[&str] = &["pathlib", "os", "os.path", "builtins"];

fn hardcoded_path_arg(argument: Node<'_>, parsed: &ParsedFile) -> bool {
    (argument.kind() == "identifier" && parsed.node_text(argument) == "__file__")
        || py_str(parsed, argument).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str()))
}

fn hardcoded_open_arg(arguments: &[Node<'_>], parsed: &ParsedFile) -> bool {
    let positional = positional_arguments(arguments);
    let target = positional
        .first()
        .copied()
        .or_else(|| keyword_values(&parsed.text, arguments).get("file").copied());
    target.is_some_and(|target| py_str(parsed, target).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str())))
}

fn import_matches(statement: Node<'_>, parsed: &ParsedFile) -> bool {
    if statement.kind() == "import_from_statement" {
        return statement
            .child_by_field_name("module_name")
            .is_some_and(|module| PY_IMPORT_MODS.contains(&parsed.node_text(module)));
    }
    parsed.child_nodes_by_field(statement, "name").into_iter().any(|name| {
        let text = parsed.node_text(name);
        let head = text.split('.').next().unwrap_or("").split(' ').next().unwrap_or("");
        PY_IMPORT_MODS.contains(&head)
    })
}

fn hardcoded_py_args(arguments: &[Node<'_>], parsed: &ParsedFile, is_path: bool) -> bool {
    if is_path {
        positional_arguments(arguments)
            .into_iter()
            .any(|argument| hardcoded_path_arg(argument, parsed))
    } else {
        hardcoded_open_arg(arguments, parsed)
    }
}

fn has_py_path_import(parsed: &ParsedFile) -> bool {
    let text = &parsed.text;
    if !text.contains("import") || !(text.contains("pathlib") || text.contains("os") || text.contains("builtins")) {
        return false;
    }
    parsed
        .nodes_of(&["import_from_statement", "import_statement"])
        .into_iter()
        .any(|statement| import_matches(statement, parsed))
}

fn python_targets(parsed: &ParsedFile) -> (FxHashSet<String>, FxHashSet<String>) {
    let mut path_targets = FxHashSet::default();
    let mut open_targets = FxHashSet::default();
    if has_py_path_import(parsed) {
        let bindings = import_bindings_ref(parsed);
        path_targets = expand_bindings(bindings, PYTHON_PATH_CALLS, &["pathlib", "os", "os.path"]);
        open_targets = expand_bindings(bindings, &["builtins.open"], &["builtins"]);
    }
    if parsed.text.contains("open") && (parsed.text.contains("open(") || has_open_word(&parsed.text)) {
        open_targets.extend(["open".to_string(), "builtins.open".to_string()]);
    }
    (path_targets, open_targets)
}

pub(super) fn python_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let (path_targets, open_targets) = python_targets(parsed);
    if path_targets.is_empty() && open_targets.is_empty() {
        return Vec::new();
    }
    let targets = if path_targets.is_empty() {
        open_targets
    } else if open_targets.is_empty() {
        path_targets.clone()
    } else {
        path_targets.union(&open_targets).cloned().collect()
    };
    matching_calls(parsed, parsed.nodes_of(&["call"]), &targets)
        .into_iter()
        .filter(|(_, callee, arguments)| hardcoded_py_args(arguments, parsed, path_targets.contains(callee)))
        .map(|(node, callee, _)| path_finding(parsed, node, &callee))
        .collect()
}
