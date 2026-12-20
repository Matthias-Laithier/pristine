pub mod python;
pub mod script;

pub mod matching {
    use rustc_hash::{FxHashMap, FxHashSet};
    use tree_sitter::Node;

    use crate::clients::syntax::compact_text;
    use crate::syntax::ParsedFile;

    pub const RECEIVER: &str = "<receiver>";

    #[derive(Debug, Clone)]
    pub struct InjectedClient<'tree> {
        pub scope: Node<'tree>,
        pub path: Vec<String>,
        pub entry_point: String,
        pub line: usize,
    }

    pub fn dotted_path(parsed: &ParsedFile, callee: Option<Node<'_>>) -> Option<Vec<String>> {
        let segments: Vec<String> = compact_text(parsed, callee).split('.').map(str::to_string).collect();
        (segments.len() > 1 && segments.iter().all(|segment| valid_segment(segment))).then_some(segments)
    }

    fn valid_segment(segment: &str) -> bool {
        let mut chars = segment.chars();
        let Some(first) = chars.next() else {
            return false;
        };
        (first.is_ascii_alphabetic() || first == '_' || first == '$')
            && chars.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '$')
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
            let paths = paths_by_scope
                .entry(injected.scope.id())
                .or_insert_with(|| callee_paths(injected.scope));
            if is_called(&injected, paths) {
                out.push((injected.entry_point, injected.line));
            }
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::clients::test_support::python as parse;

        #[test]
        fn dotted_paths_require_at_least_one_dot() {
            let parsed = parse("a.py", "client.get()\n");
            let call = parsed.nodes_of(&["call"])[0];
            assert_eq!(
                dotted_path(&parsed, call.child_by_field_name("function")),
                Some(vec!["client".to_string(), "get".to_string()])
            );
            assert_eq!(dotted_path(&parsed, None), None);
        }

        #[test]
        fn is_called_requires_a_longer_path_with_the_injected_prefix() {
            let parsed = parse("a.py", "def f():\n    pass\n");
            let function = parsed.nodes_of(&["function_definition"])[0];
            let injected = injection(function, "client");
            let mut paths = FxHashSet::default();
            paths.insert(vec!["client".to_string(), "get".to_string()]);
            assert!(is_called(&injected, &paths));
            let same: FxHashSet<Vec<String>> = [vec!["client".to_string()]].into_iter().collect();
            assert!(!is_called(&injected, &same));
        }

        #[test]
        fn called_injections_caches_callee_paths_per_scope() {
            let parsed = parse("a.py", "def f(a, b):\n    a.get()\n    b.post()\n");
            let function = parsed.nodes_of(&["function_definition"])[0];
            let injections = vec![injection(function, "a"), injection(function, "b")];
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

        fn injection<'t>(scope: Node<'t>, name: &str) -> InjectedClient<'t> {
            InjectedClient {
                scope,
                path: vec![name.to_string()],
                entry_point: "httpx.Client".to_string(),
                line: 1,
            }
        }
    }
}
