mod routes;
mod settings;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use self::routes::{
    decorator_routes, dotted_name, has_py_signal, keyword_node_text, keyword_string, positional_arguments,
};
use self::settings::{assignment, record_settings_class};
use super::mounts::{Facts, Outcomes, PyFacts, is_skipped};
use crate::checks::composition::architecture_b::common::{field_children, named_children};
use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::edges::SourceFile;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::{named_subtree, node_text};

pub(super) use self::routes::{file_router_prefix, norm_route};

fn router_value(mut value: Node<'_>, annotated: bool) -> Node<'_> {
    if annotated {
        return value;
    }
    while value.kind() == "assignment" {
        let Some(right) = value.child_by_field_name("right") else {
            break;
        };
        value = right;
    }
    value
}

fn router_decl(text: &str, statement: Node<'_>) -> Option<(String, usize, String)> {
    let assignment = assignment(statement)?;
    let left = assignment
        .child_by_field_name("left")
        .filter(|left| left.kind() == "identifier")?;
    let annotated = assignment.child_by_field_name("type").is_some();
    let right = assignment.child_by_field_name("right")?;
    let value = router_value(right, annotated);
    let value = (value.kind() == "call").then_some(value)?;
    let function = value.child_by_field_name("function")?;
    if !dotted_name(text, function)?.ends_with("APIRouter") {
        return None;
    }
    Some((
        node_text(text, left).to_string(),
        statement.start_position().row + 1,
        keyword_string(text, value, "prefix"),
    ))
}

fn record_import(text: &str, statement: Node<'_>, imports: &mut FxHashMap<String, (usize, Option<String>)>) {
    let line = statement.start_position().row + 1;
    for name in field_children(statement, "name") {
        let (imported_node, alias) = if name.kind() == "aliased_import" {
            (
                name.child_by_field_name("name").unwrap_or(name),
                name.child_by_field_name("alias"),
            )
        } else {
            (name, None)
        };
        let imported = node_text(text, imported_node);
        let from_import = statement.kind() != "import_statement";
        if from_import && imported == "*" {
            continue;
        }
        let local = match alias {
            Some(node) => node_text(text, node).to_string(),
            None if !from_import => imported.split('.').next().unwrap_or("").to_string(),
            None => imported.to_string(),
        };
        let symbol = from_import.then(|| imported.to_string());
        imports.insert(local, (line, symbol));
    }
}

fn include_target(text: &str, call: Node<'_>) -> Option<String> {
    let positional = positional_arguments(call);
    let argument = positional.first().copied().or_else(|| {
        let keyword = keyword_node_text(text, call, "router")?;
        keyword.child_by_field_name("value").or(Some(keyword))
    })?;
    dotted_name(text, argument)
}

fn record_include(text: &str, node: Node<'_>, facts: &mut PyFacts) {
    let is_include = node
        .child_by_field_name("function")
        .and_then(|function| dotted_name(text, function))
        .is_some_and(|name| name.ends_with("include_router"));
    if !is_include {
        return;
    }
    facts.has_include = true;
    if let Some(target) = include_target(text, node) {
        facts.mounts.push((target, keyword_string(text, node, "prefix")));
    }
}

#[derive(Clone, Copy)]
struct VisitFlags {
    routes: bool,
    settings: bool,
    imports: bool,
}

fn visit_node(text: &str, node: Node<'_>, flags: VisitFlags, facts: &mut PyFacts) {
    match node.kind() {
        "decorator" if flags.routes => facts.routes.extend(decorator_routes(text, node)),
        "class_definition" if flags.settings => record_settings_class(text, node, &mut facts.settings),
        "import_statement" | "import_from_statement" | "future_import_statement" if flags.imports => {
            record_import(text, node, &mut facts.imports);
        }
        "call" if flags.imports => record_include(text, node, facts),
        _ => {}
    }
}

pub(crate) fn analyze_python(text: &str) -> Option<PyFacts> {
    if !has_py_signal(text) {
        return None;
    }
    let tree = parse_python_ast(text)?;
    let root = tree.root_node();
    let mut facts = PyFacts::default();
    if text.contains("APIRouter") {
        let routers = named_children(root)
            .into_iter()
            .filter_map(|statement| router_decl(text, statement));
        for (name, line, prefix) in routers {
            facts.routers.insert(name, (line, prefix));
        }
    }
    let flags = VisitFlags {
        routes: memchr::memchr(b'@', text.as_bytes()).is_some(),
        settings: text.contains("BaseSettings"),
        imports: text.contains("include_router"),
    };
    if flags.routes || flags.settings || flags.imports {
        for node in named_subtree(root) {
            visit_node(text, node, flags, &mut facts);
        }
    }
    Some(facts)
}

fn is_python_test(path: &str) -> bool {
    let (directory, name) = path.rsplit_once('/').unwrap_or(("", path));
    directory.split('/').any(holds_test_material) || name == "conftest.py" || TEST_FILE_NAME.is_match(name)
}

fn scan_python_file(source: &SourceFile) -> Option<PyFacts> {
    analyze_python(source.text())
        .filter(|info| !info.routes.is_empty() || info.has_include || !info.settings.is_empty())
}

pub(crate) fn collect_python_facts(sources: &FxHashMap<String, SourceFile>, outcomes: &Outcomes) -> Facts {
    let mut paths: Vec<&String> = sources
        .keys()
        .filter(|path| path.ends_with(".py") && !is_skipped(outcomes, path) && !is_python_test(path))
        .collect();
    paths.sort_unstable();
    let scanned: Vec<(&String, Option<PyFacts>)> = paths
        .par_iter()
        .map(|&path| (path, scan_python_file(&sources[path])))
        .collect();
    scanned
        .into_iter()
        .filter_map(|(path, info)| info.map(|info| (path.clone(), info)))
        .collect()
}
