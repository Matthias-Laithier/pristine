pub(crate) mod common {
    pub(crate) use crate::checks::boundaries::frontend_a::common::{
        JSX_OPENING_KINDS, JsxAttrs, LazySet, Names, NodeMap, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, ScopeRole,
        ScriptContext, callee_text, check_finding, enclosing_body_function, finding, has_hook_token, is_eligible,
        is_static_template, jsx_attr, jsx_attributes, lazy_set, non_comment_children, outer_nodes, parent_member_call,
        tag_name, text_of as text, unwrap_parens,
    };
    use crate::contract::{contract_relative, load_contract, matches_glob};
    use crate::syntax::parsing::{compact_str, owned_nodes, subtree_nodes};
    use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, named_children};
    use std::ffi::OsStr;
    use std::path::Path;
    use tree_sitter::Node;

    pub const FETCH_CALLEES: &[&str] = &["fetch", "window.fetch", "globalThis.fetch"];

    pub fn scope_role<'a>(cx: &ScriptContext<'a>, node: Node<'a>, require_jsx: bool) -> ScopeRole<'a> {
        cx.scope_role(node, require_jsx)
    }

    pub fn eligible(parsed: &ParsedFile) -> bool {
        is_eligible(parsed, SCRIPT_LANGUAGES_SET, true)
    }

    pub fn compact_text<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> std::borrow::Cow<'a, str> {
        compact_str(text(parsed, node))
    }

    pub fn tail(callee: &str) -> &str {
        callee.rsplit('.').next().unwrap_or(callee)
    }

    pub fn trim_quotes(value: &str) -> &str {
        value.trim_matches(['"', '\''])
    }

    pub fn children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
        (0..node.child_count()).filter_map(|index| node.child(index)).collect()
    }

    pub fn arguments(node: Node<'_>) -> Vec<Node<'_>> {
        node.child_by_field_name("arguments")
            .map_or_else(Vec::new, named_children)
    }

    pub fn enclosing_function<'a>(node: Node<'a>) -> Option<Node<'a>> {
        let mut holder = node.parent();
        while let Some(current) = holder {
            if FUNCTION_KINDS.contains(&current.kind()) {
                return Some(current);
            }
            holder = current.parent();
        }
        None
    }

    fn assigned_call_name<'a>(
        parsed: &'a ParsedFile,
        decl: Node<'a>,
        callees: &[&str],
        unwrap: bool,
    ) -> Option<&'a str> {
        let target = decl.child_by_field_name("name")?;
        if target.kind() != "identifier" {
            return None;
        }
        let raw_value = decl.child_by_field_name("value");
        let value = if unwrap { unwrap_parens(raw_value) } else { raw_value };
        let value = value?;
        if value.kind() != "call_expression" || !callees.contains(&callee_text(parsed, value).as_ref()) {
            return None;
        }
        let name = text(parsed, Some(target));
        (!name.is_empty()).then_some(name)
    }

    pub fn assigned_call_names<'a>(parsed: &'a ParsedFile, callees: &[&str], unwrap: bool) -> Names<'a> {
        parsed
            .nodes_of(&["variable_declarator"])
            .into_iter()
            .filter_map(|decl| assigned_call_name(parsed, decl, callees, unwrap))
            .collect()
    }

    pub fn parent_has(path: &Path, expected: &str) -> bool {
        path.parent().is_some_and(|parent| {
            parent
                .components()
                .any(|component| component.as_os_str() == OsStr::new(expected))
        })
    }

    pub fn file_name(path: &Path) -> &str {
        path.file_name().and_then(OsStr::to_str).unwrap_or("")
    }

    pub fn is_jsx_language(language: Language) -> bool {
        matches!(language, Language::Tsx | Language::JavaScript)
    }

    pub fn owned(node: Node<'_>) -> Vec<Node<'_>> {
        owned_nodes(node, FUNCTION_KINDS)
    }

    pub fn subtree(node: Node<'_>) -> Vec<Node<'_>> {
        subtree_nodes(node)
    }

    pub fn is_in_service_dir(path: &str) -> bool {
        let path_ref = Path::new(path);
        if parent_has(path_ref, "services") {
            return true;
        }
        let Ok(contract) = load_contract(Some(path_ref)) else {
            return false;
        };
        contract.service_dirs.iter().any(|entry| {
            let cleaned = entry.trim().trim_matches('/');
            if cleaned.is_empty() {
                return false;
            }
            if !cleaned.contains('/') && !cleaned.contains('*') {
                return parent_has(path_ref, cleaned);
            }
            let relative = contract_relative(path, contract.root_dir.as_deref());
            matches_glob(&relative, cleaned) || matches_glob(&relative, &format!("{cleaned}/**"))
        })
    }
}
#[cfg(test)]
mod tests {
    use crate::checks::definitions::CheckLanguages;
    use crate::checks::registry::file_checks;

    #[test]
    fn exports_exact_check_metadata() {
        let expected = ["SAFE-34", "SAFE-35", "SAFE-36", "SAFE-41"];
        let checks: Vec<_> = expected
            .iter()
            .map(|id| {
                *file_checks()
                    .iter()
                    .find(|check| check.check_id == *id)
                    .expect("registered check")
            })
            .collect();
        assert_eq!(checks.len(), 4);
        assert!(checks.iter().all(|check| check.languages == CheckLanguages::ScriptOnly));
        assert_eq!(
            checks[0].title,
            "React Render Purity, Context Stability, and Allocations"
        );
        assert_eq!(checks[1].title, "TanStack Query Keys, Cancellation, and Waterfalls");
        assert_eq!(checks[2].title, "UI Network Isolation and React Router Hygiene");
        assert_eq!(checks[3].title, "React, Next.js, and Frontend Agent Patterns");
    }
}
