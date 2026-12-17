//! Shared JSX/script helpers for the frontend boundary checks.
//!
//! Ports `checks/boundaries/frontend/jsx_nodes.py` and the small helpers the
//! frontend checks share, without depending on other boundary modules.

use std::borrow::Cow;
use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::files::is_test_path;
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, named_children};

pub const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub const SCRIPT_LANGUAGES_SET: &[Language] = &[Language::JavaScript, Language::TypeScript, Language::Tsx];
pub const JSX_LANGUAGES: &[Language] = &[Language::JavaScript, Language::Tsx];
pub const TS_LANGUAGES: &[Language] = &[Language::TypeScript, Language::Tsx];
pub const SCRIPT_FN_KINDS: &[&str] = &["function_declaration", "arrow_function", "function_expression"];
pub const JSX_OPENING_KINDS: &[&str] = &["jsx_opening_element", "jsx_self_closing_element"];
pub const HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
pub const CLASS_HELPER_NAMES: &[&str] = &["cn", "clsx", "classNames", "classnames", "twMerge", "twJoin", "cva"];
pub const COMPARISON_OPS: &[&str] = &["==", "===", "!=", "!=="];
pub const DEFAULT_EXPORT_LABEL: &str = "<default export>";

static USE_HOOK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"use[A-Z]").expect("valid hook token regex"));

/// `jsx_nodes.is_eligible`: script language, not a declaration file, and not a
/// test when the check skips tests.
pub fn is_eligible(parsed: &ParsedFile, languages: &[Language], skip_tests: bool) -> bool {
    if !languages.contains(&parsed.language) {
        return false;
    }
    if DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix)) {
        return false;
    }
    !(skip_tests && (parsed.is_test || is_test_path(&parsed.path)))
}

pub fn has_hook_token(parsed: &ParsedFile) -> bool {
    parsed.text.contains("use") && (!parsed.is_ascii() || USE_HOOK_RE.is_match(&parsed.text))
}

pub fn is_hook_name(name: &str) -> bool {
    name.starts_with("use") && name.chars().count() > 3 && name.chars().nth(3).is_some_and(char::is_uppercase)
}

pub fn text_of<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    parsed.text_of(node).unwrap_or("")
}

pub fn callee_text<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Cow<'a, str> {
    parsed.compact_text(call.child_by_field_name("function"))
}

pub fn non_comment_children(node: Node<'_>) -> Vec<Node<'_>> {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect()
}

pub fn unwrap_parens(mut node: Option<Node<'_>>) -> Option<Node<'_>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" || current.named_child_count() == 0 {
            return Some(current);
        }
        node = current.named_child(0);
    }
    None
}

/// Innermost function whose body directly contains `node`, if any.
pub fn enclosing_body_function(node: Node<'_>) -> Option<Node<'_>> {
    let mut child = node;
    let mut holder = node.parent();
    while let Some(current) = holder {
        if FUNCTION_KINDS.contains(&current.kind()) {
            return (current.child_by_field_name("body") == Some(child)).then_some(current);
        }
        child = current;
        holder = current.parent();
    }
    None
}

pub fn tag_name<'a>(parsed: &'a ParsedFile, element: Node<'_>) -> &'a str {
    named_children(element)
        .into_iter()
        .find(|child| child.kind() != "comment")
        .map(|child| parsed.node_text(child))
        .unwrap_or("")
}

pub fn has_spread_props(element: Node<'_>) -> bool {
    named_children(element).iter().any(|child| {
        child.kind() == "jsx_expression"
            && named_children(*child)
                .iter()
                .any(|inner| inner.kind() == "spread_element")
    })
}

fn attr_entry<'a, 'tree>(parsed: &'a ParsedFile, child: Node<'tree>) -> Option<(&'a str, Option<Node<'tree>>)> {
    let parts = non_comment_children(child);
    let name = parts.first().map(|node| parsed.node_text(*node)).unwrap_or("");
    (!name.is_empty()).then(|| (name, parts.get(1).copied()))
}

pub fn jsx_attributes<'a, 'tree>(
    parsed: &'a ParsedFile,
    element: Node<'tree>,
) -> FxHashMap<&'a str, Option<Node<'tree>>> {
    let mut attrs = FxHashMap::default();
    for child in named_children(element) {
        if child.kind() == "jsx_attribute"
            && let Some((name, value)) = attr_entry(parsed, child)
        {
            attrs.insert(name, value);
        }
    }
    attrs
}

pub fn jsx_attr<'tree>(parsed: &ParsedFile, element: Node<'tree>, attr_name: &str) -> Option<Node<'tree>> {
    for child in named_children(element) {
        if child.kind() != "jsx_attribute" {
            continue;
        }
        if let Some((name, value)) = attr_entry(parsed, child)
            && name == attr_name
        {
            return value;
        }
    }
    None
}

pub fn is_static_template(node: Node<'_>) -> bool {
    named_children(node)
        .iter()
        .all(|child| child.kind() != "template_substitution")
}

/// Whether `node` sits in a `className` value or a class-helper call argument.
pub fn in_class_context(parsed: &ParsedFile, node: Node<'_>, stop_kinds: &[&str]) -> bool {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(parent) = holder {
        let kind = parent.kind();
        if stop_kinds.contains(&kind) {
            return false;
        }
        if kind == "binary_expression"
            && parent
                .child_by_field_name("operator")
                .map(|operator| parsed.node_text(operator))
                .is_some_and(|operator| COMPARISON_OPS.contains(&operator))
        {
            return false;
        }
        if kind == "ternary_expression" && parent.child_by_field_name("condition") == Some(current) {
            return false;
        }
        if kind == "jsx_attribute" {
            return parent
                .named_child(0)
                .is_some_and(|name| parsed.node_text(name) == "className");
        }
        if kind == "call_expression" {
            let callee = callee_text(parsed, parent);
            return CLASS_HELPER_NAMES.contains(&callee.rsplit('.').next().unwrap_or(""));
        }
        current = parent;
        holder = parent.parent();
    }
    false
}

fn hoc_call_node<'a>(parsed: &ParsedFile, holder: Node<'a>, arg: Node<'a>) -> Option<Node<'a>> {
    if holder.kind() != "arguments" {
        return None;
    }
    let call = holder.parent()?;
    if call.kind() != "call_expression" {
        return None;
    }
    let args = non_comment_children(holder);
    if args.first() != Some(&arg) {
        return None;
    }
    HOC_WRAPPERS
        .contains(&callee_text(parsed, call).as_ref())
        .then_some(call)
}

/// Holder node above a function after unwrapping parentheses and HOC calls.
pub fn unwrap_hoc_holder<'a>(parsed: &ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    let mut current = node;
    let mut holder = node.parent();
    while let Some(found) = holder {
        if found.kind() == "parenthesized_expression" {
            current = found;
            holder = found.parent();
        } else if let Some(wrapped) = hoc_call_node(parsed, found, current) {
            current = wrapped;
            holder = wrapped.parent();
        } else {
            return Some(found);
        }
    }
    None
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScopeRole<'a> {
    pub label: Option<&'a str>,
    pub component: bool,
    pub hook: bool,
}

/// Lazily shared traversal state for a script file.
pub struct ScriptContext<'a> {
    pub parsed: &'a ParsedFile,
    jsx_owners: OnceLock<FxHashSet<usize>>,
    jsx_openings: OnceLock<Vec<Node<'a>>>,
    has_jsx: OnceLock<bool>,
}

impl<'a> ScriptContext<'a> {
    pub fn new(parsed: &'a ParsedFile) -> Self {
        Self {
            parsed,
            jsx_owners: OnceLock::new(),
            jsx_openings: OnceLock::new(),
            has_jsx: OnceLock::new(),
        }
    }

    pub fn has_jsx(&self) -> bool {
        *self
            .has_jsx
            .get_or_init(|| JSX_KINDS.iter().any(|kind| self.parsed.has_kind(kind)))
    }

    pub fn jsx_openings(&self) -> &[Node<'a>] {
        self.jsx_openings
            .get_or_init(|| self.parsed.nodes_of(JSX_OPENING_KINDS))
    }

    fn jsx_owners(&self) -> &FxHashSet<usize> {
        self.jsx_owners.get_or_init(|| {
            self.parsed
                .nodes_of(JSX_KINDS)
                .into_iter()
                .filter(|node| node.parent().is_none_or(|parent| !JSX_KINDS.contains(&parent.kind())))
                .filter_map(enclosing_body_function)
                .map(|node| node.id())
                .collect()
        })
    }

    pub fn scope_role(&self, node: Node<'a>, require_jsx_for_named: bool) -> ScopeRole<'a> {
        let is_named = matches!(node.kind(), "function_declaration" | "function_expression");
        let declared = if is_named {
            text_of(self.parsed, node.child_by_field_name("name"))
        } else {
            ""
        };
        let holder = if declared.is_empty() {
            unwrap_hoc_holder(self.parsed, node)
        } else {
            None
        };
        let target = holder
            .filter(|found| found.kind() == "variable_declarator")
            .and_then(|found| found.child_by_field_name("name"));
        let assigned = target
            .filter(|found| found.kind() == "identifier")
            .map(|found| self.parsed.node_text(found))
            .unwrap_or("");
        let name = if declared.is_empty() { assigned } else { declared };
        if !name.is_empty() {
            let hook = is_hook_name(name);
            let pascal = name.chars().next().is_some_and(char::is_uppercase) && name.chars().any(char::is_lowercase);
            let component = pascal && (!require_jsx_for_named || self.jsx_owners().contains(&node.id()));
            return ScopeRole {
                label: (component || hook).then_some(name),
                component,
                hook,
            };
        }
        if holder.is_some_and(|found| found.kind() == "export_statement") && self.jsx_owners().contains(&node.id()) {
            return ScopeRole {
                label: Some(DEFAULT_EXPORT_LABEL),
                component: true,
                hook: false,
            };
        }
        ScopeRole::default()
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn parse(path: &str, language: Language, text: &str) -> ParsedFile {
        ParsedFile::parse(path.to_string(), language, text.to_string(), is_test_path(path)).expect("fixture must parse")
    }

    #[test]
    fn eligibility_respects_declarations_and_tests() {
        let source = "export const a = 1;\n";
        assert!(is_eligible(
            &parse("src/a.ts", Language::TypeScript, source),
            TS_LANGUAGES,
            true
        ));
        assert!(!is_eligible(
            &parse("src/a.d.ts", Language::TypeScript, source),
            TS_LANGUAGES,
            true
        ));
        assert!(!is_eligible(
            &parse("src/a.test.ts", Language::TypeScript, source),
            TS_LANGUAGES,
            true
        ));
        assert!(is_eligible(
            &parse("src/a.test.ts", Language::TypeScript, source),
            TS_LANGUAGES,
            false
        ));
        assert!(!is_eligible(
            &parse("src/a.ts", Language::TypeScript, source),
            JSX_LANGUAGES,
            false
        ));
    }

    #[test]
    fn jsx_attributes_read_names_and_values() {
        let parsed = parse(
            "src/a.tsx",
            Language::Tsx,
            "const a = <img /* c */ src='/a.png' alt='' {...props} />;\n",
        );
        let element = parsed.nodes_of(JSX_OPENING_KINDS)[0];
        let attrs = jsx_attributes(&parsed, element);
        assert_eq!(attrs.len(), 2);
        assert!(attrs.contains_key("src"));
        assert!(attrs.contains_key("alt"));
        assert_eq!(tag_name(&parsed, element), "img");
        assert!(has_spread_props(element));
        assert_eq!(
            jsx_attr(&parsed, element, "src").map(|node| parsed.node_text(node)),
            Some("'/a.png'")
        );
        assert!(jsx_attr(&parsed, element, "missing").is_none());
    }

    #[test]
    fn class_context_follows_helpers_and_guards_comparisons() {
        let parsed = parse(
            "src/a.tsx",
            Language::Tsx,
            "const a = <div className={cn('p-4')} />;\nconst b = x === `p-4` ? 1 : 2;\nconst c = 'p-4';\n",
        );
        let literal = parsed.nodes_of(&["string"])[0];
        assert!(in_class_context(&parsed, literal, &["statement_block", "program"]));
        let template = parsed.nodes_of(&["template_string"])[0];
        assert!(!in_class_context(&parsed, template, &["statement_block", "program"]));
        let bare = parsed.nodes_of(&["string"])[1];
        assert!(!in_class_context(&parsed, bare, &["statement_block", "program"]));
    }

    #[test]
    fn scope_roles_cover_named_hoc_and_default_export_components() {
        let parsed = parse(
            "src/a.tsx",
            Language::Tsx,
            "export function Panel() { return <div />; }\nexport const Card = memo(() => <div />);\nexport default memo(() => <div />);\nexport function plainHelper() { return 1; }\n",
        );
        let cx = ScriptContext::new(&parsed);
        let functions = parsed.nodes_of(FUNCTION_KINDS);
        let roles: Vec<_> = functions.iter().map(|node| cx.scope_role(*node, false)).collect();
        assert_eq!(roles[0].label, Some("Panel"));
        assert!(roles[0].component);
        assert_eq!(roles[1].label, Some("Card"));
        assert!(roles[1].component);
        assert_eq!(roles[2].label, Some(DEFAULT_EXPORT_LABEL));
        assert!(roles[2].component);
        assert_eq!(roles[3].label, None);
        assert!(!roles[3].component);
        assert!(!roles[3].hook);
    }

    #[test]
    fn hook_names_and_tokens() {
        assert!(is_hook_name("useState"));
        assert!(!is_hook_name("use"));
        assert!(!is_hook_name("useful"));
        let parsed = parse("src/a.tsx", Language::Tsx, "const a = useThing();\n");
        assert!(has_hook_token(&parsed));
    }
}
