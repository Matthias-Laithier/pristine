use std::ffi::OsStr;
use std::path::Path;
use std::sync::{LazyLock, OnceLock};

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::files::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::{JSX_KINDS, compact_str, owned_nodes, subtree_nodes};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, line_of, named_children};

pub const SCRIPT_FN_KINDS: &[&str] = &["function_declaration", "arrow_function", "function_expression"];
pub const JSX_OPENING_KINDS: &[&str] = &["jsx_opening_element", "jsx_self_closing_element"];
pub const FETCH_CALLEES: &[&str] = &["fetch", "window.fetch", "globalThis.fetch"];
pub const HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];

static USE_HOOK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"use[A-Z]").expect("valid hook token regex"));

#[derive(Debug, Clone, Copy, Default)]
pub struct ScopeRole {
    pub identified: bool,
    pub component: bool,
    pub hook: bool,
}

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

    pub fn scope_role(&self, node: Node<'a>, require_jsx_for_named: bool) -> ScopeRole {
        scope_role(self.parsed, self.jsx_owners(), node, require_jsx_for_named)
    }
}

pub fn eligible(parsed: &ParsedFile) -> bool {
    parsed.language.is_script()
        && !parsed.is_test
        && !is_test_path(&parsed.path)
        && ![".d.ts", ".d.mts", ".d.cts"]
            .iter()
            .any(|suffix| parsed.path.ends_with(suffix))
}

pub fn has_hook_token(parsed: &ParsedFile) -> bool {
    parsed.text.contains("use") && (!parsed.is_ascii() || USE_HOOK_RE.is_match(&parsed.text))
}

pub fn text<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> &'a str {
    parsed.text_of(node).unwrap_or("")
}

pub fn compact_text<'a>(parsed: &'a ParsedFile, node: Option<Node<'_>>) -> std::borrow::Cow<'a, str> {
    compact_str(text(parsed, node))
}

pub fn callee_text<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> std::borrow::Cow<'a, str> {
    compact_text(parsed, call.child_by_field_name("function"))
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

pub fn non_comment_children<'a>(node: Node<'a>) -> Vec<Node<'a>> {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() != "comment")
        .collect()
}

pub fn arguments(node: Node<'_>) -> Vec<Node<'_>> {
    node.child_by_field_name("arguments")
        .map_or_else(Vec::new, named_children)
}

pub fn unwrap_parens<'a>(mut node: Option<Node<'a>>) -> Option<Node<'a>> {
    while let Some(current) = node {
        if current.kind() != "parenthesized_expression" || current.named_child_count() == 0 {
            return Some(current);
        }
        node = current.named_child(0);
    }
    None
}

pub fn enclosing_body_function<'a>(node: Node<'a>) -> Option<Node<'a>> {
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
    let callee = callee_text(parsed, call);
    HOC_WRAPPERS.contains(&callee.as_ref()).then_some(call)
}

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

fn is_hook_name(name: &str) -> bool {
    name.starts_with("use") && name.chars().count() > 3 && name.chars().nth(3).is_some_and(char::is_uppercase)
}

fn scope_role(
    parsed: &ParsedFile,
    jsx_owners: &FxHashSet<usize>,
    node: Node<'_>,
    require_jsx_for_named: bool,
) -> ScopeRole {
    let is_named = matches!(node.kind(), "function_declaration" | "function_expression");
    let declared = if is_named {
        text(parsed, node.child_by_field_name("name"))
    } else {
        ""
    };
    let holder = if declared.is_empty() {
        unwrap_hoc_holder(parsed, node)
    } else {
        None
    };
    let target = holder
        .filter(|found| found.kind() == "variable_declarator")
        .and_then(|found| found.child_by_field_name("name"));
    let assigned = target
        .filter(|found| found.kind() == "identifier")
        .map(|found| text(parsed, Some(found)))
        .unwrap_or("");
    let name = if declared.is_empty() { assigned } else { declared };
    if !name.is_empty() {
        let hook = is_hook_name(name);
        let pascal = name.chars().next().is_some_and(char::is_uppercase) && name.chars().any(char::is_lowercase);
        let component = pascal && (!require_jsx_for_named || jsx_owners.contains(&node.id()));
        return ScopeRole {
            identified: component || hook,
            component,
            hook,
        };
    }
    if holder.is_some_and(|found| found.kind() == "export_statement") && jsx_owners.contains(&node.id()) {
        return ScopeRole {
            identified: true,
            component: true,
            hook: false,
        };
    }
    ScopeRole::default()
}

pub fn assigned_call_names<'a>(parsed: &'a ParsedFile, callees: &[&str], unwrap: bool) -> FxHashSet<&'a str> {
    let mut names = FxHashSet::default();
    for decl in parsed.nodes_of(&["variable_declarator"]) {
        let target = decl.child_by_field_name("name");
        let raw_value = decl.child_by_field_name("value");
        let value = if unwrap { unwrap_parens(raw_value) } else { raw_value };
        if target.is_none_or(|node| node.kind() != "identifier")
            || value.is_none_or(|node| node.kind() != "call_expression")
        {
            continue;
        }
        let value = value.expect("checked above");
        if callees.contains(&callee_text(parsed, value).as_ref()) {
            let name = text(parsed, target);
            if !name.is_empty() {
                names.insert(name);
            }
        }
    }
    names
}

pub fn tag_name<'a>(parsed: &'a ParsedFile, element: Node<'_>) -> &'a str {
    named_children(element)
        .into_iter()
        .find(|child| child.kind() != "comment")
        .map(|child| text(parsed, Some(child)))
        .unwrap_or("")
}

fn attr_entry<'a, 'tree>(parsed: &'a ParsedFile, child: Node<'tree>) -> Option<(&'a str, Option<Node<'tree>>)> {
    let parts = non_comment_children(child);
    let name = parts.first().map(|node| text(parsed, Some(*node))).unwrap_or("");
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

pub fn jsx_attr<'a>(parsed: &'a ParsedFile, element: Node<'a>, attr_name: &str) -> Option<Node<'a>> {
    for child in named_children(element) {
        if child.kind() != "jsx_attribute" {
            continue;
        }
        let Some((name, value)) = attr_entry(parsed, child) else {
            continue;
        };
        if name == attr_name {
            return value;
        }
    }
    None
}

pub fn is_static_template(node: Node<'_>) -> bool {
    named_children(node)
        .into_iter()
        .all(|child| child.kind() != "template_substitution")
}

pub fn finding(
    parsed: &ParsedFile,
    node: Node<'_>,
    check_id: &'static str,
    severity: Severity,
    message: impl Into<String>,
) -> Finding {
    Finding::code(parsed.path.clone(), line_of(node), check_id, severity, message)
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
