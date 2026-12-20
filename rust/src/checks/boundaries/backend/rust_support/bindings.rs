use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::{compact, in_test_scope};
use crate::syntax::ParsedFile;

const LOCAL_DEF_KINDS: &[&str] = &["struct_item", "enum_item", "type_item", "function_item", "mod_item"];
const RELATIVE_ROOTS: &[&str] = &["crate", "self", "super"];

pub struct RustBindings {
    aliases: FxHashMap<String, String>,
    globs: FxHashSet<String>,
    roots: FxHashSet<String>,
    local_defs: FxHashSet<String>,
}

impl RustBindings {
    pub(super) fn from_container(parsed: &ParsedFile, container: Node<'_>) -> Self {
        let mut bindings = Self {
            aliases: FxHashMap::default(),
            globs: FxHashSet::default(),
            roots: FxHashSet::default(),
            local_defs: FxHashSet::default(),
        };
        let mut cursor = container.walk();
        for child in container.named_children(&mut cursor) {
            if !in_test_scope(parsed, child) {
                bindings.record_item(parsed, child);
            }
        }
        bindings
    }

    pub fn has_root(&self, roots: &[&str]) -> bool {
        roots.iter().any(|root| self.roots.contains(*root))
    }

    pub fn resolve(&self, raw: &str) -> Option<String> {
        let trimmed = raw.trim_start_matches("::");
        if let Some((head, rest)) = trimmed.split_once("::") {
            return self.aliases.get(head).map(|target| format!("{target}::{rest}"));
        }
        self.aliases.get(trimmed).cloned()
    }

    pub fn matches_any(&self, raw: &str, targets: &[&str]) -> bool {
        if let Some(absolute) = raw.strip_prefix("::") {
            return targets.contains(&absolute);
        }
        if let Some(resolved) = self.resolve(raw) {
            return targets.contains(&resolved.as_str());
        }
        let head = raw.split("::").next().unwrap_or(raw);
        if RELATIVE_ROOTS.contains(&head) || self.local_defs.contains(head) {
            return false;
        }
        targets.contains(&raw) || self.matches_glob(raw, targets)
    }

    pub fn imports_any(&self, targets: &[&str]) -> bool {
        self.aliases.values().any(|path| targets.contains(&path.as_str()))
            || self.globs.iter().any(|prefix| glob_covers_any(prefix, targets))
    }

    fn record_item(&mut self, parsed: &ParsedFile, item: Node<'_>) {
        if item.kind() == "use_declaration" {
            if let Some(arg) = item.child_by_field_name("argument") {
                self.collect_tree(parsed, arg, "");
            }
            return;
        }
        if LOCAL_DEF_KINDS.contains(&item.kind())
            && let Some(name) = item.child_by_field_name("name")
        {
            self.local_defs.insert(parsed.node_text(name).to_string());
        }
    }

    fn matches_glob(&self, trimmed: &str, targets: &[&str]) -> bool {
        self.globs.iter().any(|prefix| {
            let candidate = format!("{prefix}::{trimmed}");
            targets.contains(&candidate.as_str())
        })
    }

    fn record_root(&mut self, full: &str) {
        if let Some(root) = full
            .split("::")
            .next()
            .filter(|r| !r.is_empty() && !RELATIVE_ROOTS.contains(r))
        {
            self.roots.insert(root.to_string());
        }
    }

    fn collect_tree(&mut self, parsed: &ParsedFile, node: Node<'_>, prefix: &str) {
        match node.kind() {
            "identifier" | "scoped_identifier" | "self" => self.record_plain(parsed, node, prefix),
            "use_as_clause" => self.record_alias(parsed, node, prefix),
            "use_wildcard" => self.record_wildcard(parsed, node, prefix),
            "scoped_use_list" => self.collect_scoped_list(parsed, node, prefix),
            "use_list" => self.collect_list(parsed, node, prefix),
            _ => {}
        }
    }

    fn record_plain(&mut self, parsed: &ParsedFile, node: Node<'_>, prefix: &str) {
        let text = compact(parsed, Some(node));
        let path = join_path(prefix, &text);
        self.record_root(&path);
        if let Some(leaf) = path.rsplit("::").next().filter(|leaf| !leaf.is_empty()) {
            self.aliases.insert(leaf.to_string(), path);
        }
    }

    fn record_alias(&mut self, parsed: &ParsedFile, node: Node<'_>, prefix: &str) {
        let alias = compact(parsed, node.child_by_field_name("alias"));
        let raw_path = compact(parsed, node.child_by_field_name("path"));
        let full = join_path(prefix, &raw_path);
        self.record_root(&full);
        if !alias.is_empty() && alias != "_" && !full.is_empty() {
            self.aliases.insert(alias, full);
        }
    }

    fn record_wildcard(&mut self, parsed: &ParsedFile, node: Node<'_>, prefix: &str) {
        let mut cursor = node.walk();
        let inner = node
            .named_children(&mut cursor)
            .next()
            .map(|child| compact(parsed, Some(child)))
            .unwrap_or_default();
        let full = join_path(prefix, &inner);
        if !full.is_empty() {
            self.record_root(&full);
            self.globs.insert(full);
        }
    }

    fn collect_scoped_list(&mut self, parsed: &ParsedFile, node: Node<'_>, prefix: &str) {
        let raw_path = compact(parsed, node.child_by_field_name("path"));
        let next_prefix = join_path(prefix, &raw_path);
        if let Some(list) = node.child_by_field_name("list") {
            self.collect_list(parsed, list, &next_prefix);
        }
    }

    fn collect_list(&mut self, parsed: &ParsedFile, list: Node<'_>, prefix: &str) {
        let mut cursor = list.walk();
        for item in list.named_children(&mut cursor) {
            self.collect_tree(parsed, item, prefix);
        }
    }
}

fn glob_covers_any(prefix: &str, targets: &[&str]) -> bool {
    targets
        .iter()
        .any(|target| *target == prefix || target.strip_prefix(prefix).is_some_and(|rest| rest.starts_with("::")))
}

fn join_path(prefix: &str, segment: &str) -> String {
    let segment = segment.trim_start_matches("::");
    if segment.is_empty() || (segment == "self" && !prefix.is_empty()) {
        return prefix.to_string();
    }
    if prefix.is_empty() {
        segment.to_string()
    } else {
        format!("{prefix}::{segment}")
    }
}
