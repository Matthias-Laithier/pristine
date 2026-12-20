use std::sync::LazyLock;

use rayon::prelude::*;
use regex::Regex;
use tree_sitter::Node;

use super::{PYTHON_INIT, PathSet, Sources};
use crate::checks::composition::architecture_b::common::named_children;
use crate::imports::paths::basename;
use crate::imports::python_statements::parse_python_ast;
use crate::syntax::node_text;

static MAIN_GUARD: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r#"(?m)^if\s+__name__\s*==\s*['\"]__main__['\"]\s*:"#).ok());

fn is_root_init(path: &str, sources: &Sources) -> bool {
    if basename(path) != PYTHON_INIT {
        return false;
    }
    let Some(slash) = path.rfind('/').filter(|slash| *slash != 0) else {
        return true;
    };
    let parent_init = match path[..slash].rfind('/') {
        Some(index) if index > 0 => format!("{}/{PYTHON_INIT}", &path[..index]),
        Some(0) => format!("/{PYTHON_INIT}"),
        _ => PYTHON_INIT.to_string(),
    };
    !sources.contains_key(&parent_init)
}

fn assignment_has_all(text: &str, statement: Node<'_>) -> bool {
    let Some(mut assignment) = (match statement.kind() {
        "assignment" => Some(statement),
        "expression_statement" => match named_children(statement).as_slice() {
            [assignment] if assignment.kind() == "assignment" => Some(*assignment),
            _ => None,
        },
        _ => None,
    }) else {
        return false;
    };
    loop {
        let all = assignment
            .child_by_field_name("left")
            .is_some_and(|left| left.kind() == "identifier" && node_text(text, left) == "__all__");
        if all {
            return true;
        }
        if assignment.child_by_field_name("type").is_some() {
            return false;
        }
        assignment = match assignment.child_by_field_name("right") {
            Some(right) if right.kind() == "assignment" => right,
            _ => return false,
        };
    }
}

fn defines_dunder_all(text: &str) -> bool {
    if !text.contains("__all__") {
        return false;
    }
    let Some(tree) = parse_python_ast(text) else {
        return false;
    };
    named_children(tree.root_node())
        .into_iter()
        .any(|statement| assignment_has_all(text, statement))
}

fn is_python_content_root(path: &str, sources: &Sources) -> bool {
    let root_init = is_root_init(path, sources);
    let text = sources[path].text();
    let has_main = text.starts_with("#!")
        || MAIN_GUARD
            .as_ref()
            .is_some_and(|pattern| text.contains("__main__") && pattern.is_match(text));
    has_main || (root_init && defines_dunder_all(text))
}

pub(crate) fn find_python_content_roots(candidates: &[String], sources: &Sources) -> PathSet {
    if candidates.len() >= 8 {
        return candidates
            .par_iter()
            .filter(|path| is_python_content_root(path, sources))
            .cloned()
            .collect();
    }
    candidates
        .iter()
        .filter(|path| is_python_content_root(path, sources))
        .cloned()
        .collect()
}
