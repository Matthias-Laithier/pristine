//! Matching injected clients against calls made in their scope.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::syntax::compact_text;
use crate::syntax::ParsedFile;

pub const RECEIVER: &str = "<receiver>";

static DOTTED_PATH: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z_$][\w$]*(?:\.[A-Za-z_$][\w$]*)+$").expect("dotted path regex is valid"));

#[derive(Debug, Clone)]
pub struct InjectedClient<'tree> {
    pub scope: Node<'tree>,
    pub path: Vec<String>,
    pub entry_point: String,
    pub line: usize,
}

pub fn dotted_path(parsed: &ParsedFile, callee: Option<Node<'_>>) -> Option<Vec<String>> {
    let text = compact_text(parsed, callee);
    if !DOTTED_PATH.is_match(&text) {
        return None;
    }
    Some(text.split('.').map(str::to_string).collect())
}

pub fn is_called(injected: &InjectedClient<'_>, paths: &FxHashSet<Vec<String>>) -> bool {
    let size = injected.path.len();
    paths
        .iter()
        .any(|path| path.len() > size && path[..size] == injected.path)
}

pub fn called_injections<'tree>(
    injections: Vec<InjectedClient<'tree>>,
    mut callee_paths: impl FnMut(Node<'tree>) -> FxHashSet<Vec<String>>,
) -> Vec<(String, usize)> {
    let mut paths_by_scope: FxHashMap<usize, FxHashSet<Vec<String>>> = FxHashMap::default();
    let mut out = Vec::new();
    for injected in injections {
        let scope_id = injected.scope.id();
        let paths = match paths_by_scope.get(&scope_id) {
            Some(paths) => paths.clone(),
            None => {
                let paths = callee_paths(injected.scope);
                paths_by_scope.insert(scope_id, paths.clone());
                paths
            }
        };
        if is_called(&injected, &paths) {
            out.push((injected.entry_point, injected.line));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    #[test]
    fn dotted_paths_require_at_least_one_dot() {
        let parsed = ParsedFile::parse(
            "a.py".to_string(),
            Language::Python,
            "client.get()\n".to_string(),
            false,
        )
        .expect("parse");
        let call = parsed.nodes_of(&["call"])[0];
        assert_eq!(
            dotted_path(&parsed, call.child_by_field_name("function")),
            Some(vec!["client".to_string(), "get".to_string()])
        );
        assert_eq!(dotted_path(&parsed, None), None);
    }

    #[test]
    fn is_called_requires_a_longer_path_with_the_injected_prefix() {
        let parsed = ParsedFile::parse(
            "a.py".to_string(),
            Language::Python,
            "def f():\n    pass\n".to_string(),
            false,
        )
        .expect("parse");
        let function = parsed.nodes_of(&["function_definition"])[0];
        let injected = InjectedClient {
            scope: function,
            path: vec!["client".to_string()],
            entry_point: "httpx.Client".to_string(),
            line: 1,
        };
        let mut paths = FxHashSet::default();
        paths.insert(vec!["client".to_string(), "get".to_string()]);
        assert!(is_called(&injected, &paths));
        let same = [vec!["client".to_string()]].into_iter().collect();
        assert!(!is_called(&injected, &same));
    }

    #[test]
    fn called_injections_caches_callee_paths_per_scope() {
        let parsed = ParsedFile::parse(
            "a.py".to_string(),
            Language::Python,
            "def f(a, b):\n    a.get()\n    b.post()\n".to_string(),
            false,
        )
        .expect("parse");
        let function = parsed.nodes_of(&["function_definition"])[0];
        let injections = vec![
            InjectedClient {
                scope: function,
                path: vec!["a".to_string()],
                entry_point: "httpx.Client".to_string(),
                line: 1,
            },
            InjectedClient {
                scope: function,
                path: vec!["b".to_string()],
                entry_point: "httpx.Client".to_string(),
                line: 1,
            },
        ];
        let mut calls = 0usize;
        let found = called_injections(injections, |_scope| {
            calls += 1;
            [
                vec!["a".to_string(), "get".to_string()],
                vec!["b".to_string(), "post".to_string()],
            ]
            .into_iter()
            .collect()
        });
        assert_eq!(
            found,
            vec![("httpx.Client".to_string(), 1), ("httpx.Client".to_string(), 1)]
        );
        assert_eq!(calls, 1);
    }
}
