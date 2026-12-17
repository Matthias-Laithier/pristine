//! Python client import target detection.

use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::syntax::{ancestors, compact_text, field_children, node_text, typed_nodes};
use crate::syntax::{ParsedFile, line_of};

pub const TYPE_CHECKING_CONDITIONS: &[&str] = &["TYPE_CHECKING", "typing.TYPE_CHECKING"];
pub const PLAIN_IMPORT_KIND: &str = "import_statement";
pub const FROM_IMPORT_KIND: &str = "import_from_statement";
pub const IF_KIND: &str = "if_statement";
pub const RAISE_KIND: &str = "raise_statement";

pub type AttributeUses = FxHashMap<String, FxHashSet<String>>;

pub fn is_type_checking_only(parsed: &ParsedFile, node: Node<'_>) -> bool {
    ancestors(node).into_iter().any(|ancestor| {
        ancestor.kind() == IF_KIND
            && ancestor
                .child_by_field_name("condition")
                .map(|condition| node_text(parsed, condition))
                .is_some_and(|condition| TYPE_CHECKING_CONDITIONS.contains(&condition))
    })
}

pub fn attribute_uses(parsed: &ParsedFile) -> AttributeUses {
    let mut uses: AttributeUses = FxHashMap::default();
    for node in typed_nodes(parsed, &["attribute"]) {
        let owner = node
            .child_by_field_name("object")
            .map(|object| node_text(parsed, object));
        if let Some(owner) = owner {
            uses.entry(owner.to_string()).or_default().insert(
                node.child_by_field_name("attribute")
                    .map(|attribute| node_text(parsed, attribute))
                    .unwrap_or("")
                    .to_string(),
            );
        }
    }
    uses
}

pub fn imported_name(parsed: &ParsedFile, name: Node<'_>) -> String {
    name.child_by_field_name("name")
        .map(|node| node_text(parsed, node))
        .unwrap_or_else(|| node_text(parsed, name))
        .to_string()
}

pub fn bound_name(parsed: &ParsedFile, name: Node<'_>) -> String {
    name.child_by_field_name("alias")
        .map(|alias| node_text(parsed, alias).to_string())
        .unwrap_or_else(|| imported_name(parsed, name))
}

pub fn qualified(module: &str, name: &str) -> String {
    if name.is_empty() {
        module.to_string()
    } else {
        format!("{module}.{name}")
    }
}

pub fn called_references(parsed: &ParsedFile) -> FxHashSet<String> {
    let mut refs = FxHashSet::default();
    for call in typed_nodes(parsed, &["call"]) {
        if call.parent().is_none_or(|parent| parent.kind() == RAISE_KIND) {
            continue;
        }
        let callee = compact_text(parsed, call.child_by_field_name("function"));
        let head = callee.split('(').next().unwrap_or("");
        let mut prefix = String::new();
        for part in head.split('.') {
            if prefix.is_empty() {
                prefix = part.to_string();
            } else {
                prefix.push('.');
                prefix.push_str(part);
            }
            refs.insert(prefix.clone());
        }
    }
    refs
}

pub fn plain_import_targets(
    parsed: &ParsedFile,
    statement: Node<'_>,
    uses: &AttributeUses,
    called: &FxHashSet<String>,
) -> Vec<String> {
    let mut targets = Vec::new();
    let empty: FxHashSet<String> = [String::new()].into_iter().collect();
    for name in field_children(statement, "name") {
        let module = imported_name(parsed, name);
        let bound = bound_name(parsed, name);
        let attributes = uses.get(&bound).unwrap_or(&empty);
        for attribute in attributes {
            if called.contains(&qualified(&bound, attribute)) {
                targets.push(qualified(&module, attribute));
            }
        }
    }
    targets
}

pub fn from_import_targets(parsed: &ParsedFile, statement: Node<'_>, called: &FxHashSet<String>) -> Vec<String> {
    let module = statement
        .child_by_field_name("module_name")
        .map(|module| node_text(parsed, module))
        .unwrap_or("");
    let mut targets = Vec::new();
    for name in field_children(statement, "name") {
        if called.contains(&bound_name(parsed, name)) {
            targets.push(qualified(module, &imported_name(parsed, name)));
        }
    }
    targets
}

fn statement_heads(parsed: &ParsedFile, statement: Node<'_>) -> Vec<String> {
    if statement.kind() == FROM_IMPORT_KIND {
        return statement
            .child_by_field_name("module_name")
            .map(|module| node_text(parsed, module))
            .filter(|module| !module.is_empty())
            .map(|module| vec![module.split('.').next().unwrap_or("").to_string()])
            .unwrap_or_default();
    }
    let mut heads = Vec::new();
    for name in field_children(statement, "name") {
        let module = imported_name(parsed, name);
        if !module.is_empty() {
            heads.push(module.split('.').next().unwrap_or("").to_string());
        }
    }
    heads
}

pub fn python_import_targets(parsed: &ParsedFile, packages: Option<&FxHashSet<String>>) -> Vec<(String, usize)> {
    let package_heads: Option<FxHashSet<String>> = packages.map(|packages| {
        packages
            .iter()
            .map(|package| package.split('.').next().unwrap_or("").to_string())
            .collect()
    });
    let statements: Vec<Node<'_>> = typed_nodes(parsed, &[PLAIN_IMPORT_KIND, FROM_IMPORT_KIND])
        .into_iter()
        .filter(|statement| {
            package_heads.as_ref().is_none_or(|heads| {
                statement_heads(parsed, *statement)
                    .iter()
                    .any(|head| heads.contains(head))
            })
        })
        .filter(|statement| !is_type_checking_only(parsed, *statement))
        .collect();
    if statements.is_empty() {
        return Vec::new();
    }
    let called = called_references(parsed);
    let uses = if statements.iter().any(|statement| statement.kind() == PLAIN_IMPORT_KIND) {
        attribute_uses(parsed)
    } else {
        AttributeUses::default()
    };
    let mut out = Vec::new();
    for statement in statements {
        let targets = if statement.kind() == PLAIN_IMPORT_KIND {
            plain_import_targets(parsed, statement, &uses, &called)
        } else {
            from_import_targets(parsed, statement, &called)
        };
        let line = line_of(statement);
        out.extend(targets.into_iter().map(|target| (target, line)));
    }
    out
}

/// Imported local names for a statement, used only by tests and diagnostics.
pub fn imported_locals(parsed: &ParsedFile, statement: Node<'_>) -> Vec<String> {
    field_children(statement, "name")
        .into_iter()
        .map(|name| bound_name(parsed, name))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::Language;

    fn parse(name: &str, text: &str) -> ParsedFile {
        ParsedFile::parse(name.to_string(), Language::Python, text.to_string(), false).expect("parse")
    }

    fn targets(text: &str) -> Vec<String> {
        python_import_targets(&parse("a.py", text), None)
            .into_iter()
            .map(|(target, _)| target)
            .collect()
    }

    #[test]
    fn plain_imports_require_an_attribute_call() {
        let found = targets("import httpx\nhttpx.get('/x')\n");
        assert_eq!(found, vec!["httpx.get"]);
        assert!(targets("import httpx\nvalue = 1\n").is_empty());
    }

    #[test]
    fn from_imports_require_the_bound_name_to_be_called() {
        let found = targets("from httpx import AsyncClient\nclient = AsyncClient()\n");
        assert_eq!(found, vec!["httpx.AsyncClient"]);
        assert!(targets("from httpx import AsyncClient\nvalue = AsyncClient\n").is_empty());
    }

    #[test]
    fn dotted_imports_use_full_module_names() {
        let found = targets("import urllib.request\nurllib.request.urlopen('/x')\n");
        assert!(found.contains(&"urllib.request.urlopen".to_string()));
    }

    #[test]
    fn type_checking_only_imports_are_ignored() {
        assert!(targets("from typing import TYPE_CHECKING\nif TYPE_CHECKING:\n    import httpx\n").is_empty());
        assert!(targets("import typing\nif typing.TYPE_CHECKING:\n    import httpx\n").is_empty());
    }

    #[test]
    fn raise_statements_do_not_count_as_calls() {
        assert!(targets("import httpx\nraise httpx.HTTPError('x')\n").is_empty());
    }

    #[test]
    fn package_filter_limits_statements_by_head() {
        let parsed = parse(
            "a.py",
            "import httpx\nhttpx.get('/x')\nimport requests\nrequests.get('/y')\n",
        );
        let packages: FxHashSet<String> = ["httpx".to_string()].into_iter().collect();
        let found = python_import_targets(&parsed, Some(&packages));
        assert_eq!(found, vec![("httpx.get".to_string(), 1)]);
    }

    #[test]
    fn imported_locals_and_qualified_helpers() {
        let parsed = parse("a.py", "from pkg import first as renamed\n");
        let statement = parsed.nodes_of(&[FROM_IMPORT_KIND])[0];
        assert_eq!(imported_locals(&parsed, statement), vec!["renamed"]);
        assert_eq!(qualified("pkg", ""), "pkg");
        assert_eq!(qualified("pkg", "first"), "pkg.first");
    }
}
