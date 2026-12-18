use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use crate::clients::syntax::{ancestors, compact_text, dotted_prefixes, field_children, node_text, typed_nodes};
use crate::syntax::{ParsedFile, line_of};

pub const TYPE_CHECKING_CONDITIONS: &[&str] = &["TYPE_CHECKING", "typing.TYPE_CHECKING"];
pub const PLAIN_IMPORT_KIND: &str = "import_statement";
pub const FROM_IMPORT_KIND: &str = "import_from_statement";
pub const IF_KIND: &str = "if_statement";
pub const RAISE_KIND: &str = "raise_statement";

pub type AttributeUses = FxHashMap<String, FxHashSet<String>>;

pub use crate::clients::syntax::{bound_name, imported_locals, imported_name, qualified};

pub fn is_type_checking_only(parsed: &ParsedFile, node: Node<'_>) -> bool {
    ancestors(node).into_iter().any(|ancestor| {
        ancestor.kind() == IF_KIND
            && ancestor
                .child_by_field_name("condition")
                .is_some_and(|condition| TYPE_CHECKING_CONDITIONS.contains(&node_text(parsed, condition)))
    })
}

pub fn attribute_uses(parsed: &ParsedFile) -> AttributeUses {
    let mut uses: AttributeUses = FxHashMap::default();
    for node in typed_nodes(parsed, &["attribute"]) {
        let Some(owner) = node.child_by_field_name("object") else {
            continue;
        };
        let attribute = node
            .child_by_field_name("attribute")
            .map(|attribute| node_text(parsed, attribute))
            .unwrap_or("");
        uses.entry(node_text(parsed, owner).to_string())
            .or_default()
            .insert(attribute.to_string());
    }
    uses
}

pub fn called_references(parsed: &ParsedFile) -> FxHashSet<String> {
    let mut refs = FxHashSet::default();
    for call in typed_nodes(parsed, &["call"]) {
        let raised = call.parent().is_some_and(|parent| parent.kind() == RAISE_KIND);
        if raised {
            continue;
        }
        let callee = compact_text(parsed, call.child_by_field_name("function"));
        refs.extend(dotted_prefixes(callee.split('(').next().unwrap_or("")));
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
    for name in field_children(statement, "name") {
        let module = imported_name(parsed, name);
        let bound = bound_name(parsed, name);
        let Some(attributes) = uses.get(&bound) else {
            continue;
        };
        targets.extend(
            attributes
                .iter()
                .filter(|attribute| called.contains(&qualified(&bound, attribute)))
                .map(|attribute| qualified(&module, attribute)),
        );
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
        let module = statement
            .child_by_field_name("module_name")
            .map(|module| node_text(parsed, module))
            .filter(|module| !module.is_empty());
        return module
            .map(|module| vec![module.split('.').next().unwrap_or("").to_string()])
            .unwrap_or_default();
    }
    field_children(statement, "name")
        .into_iter()
        .map(|name| imported_name(parsed, name))
        .filter(|module| !module.is_empty())
        .map(|module| module.split('.').next().unwrap_or("").to_string())
        .collect()
}

fn statement_matches(parsed: &ParsedFile, statement: Node<'_>, heads: &FxHashSet<String>) -> bool {
    statement_heads(parsed, statement)
        .iter()
        .any(|head| heads.contains(head))
}

fn package_heads(packages: &FxHashSet<String>) -> FxHashSet<String> {
    packages
        .iter()
        .map(|package| package.split('.').next().unwrap_or("").to_string())
        .collect()
}

fn candidate_statements<'t>(parsed: &'t ParsedFile, packages: Option<&FxHashSet<String>>) -> Vec<Node<'t>> {
    let heads = packages.map(package_heads);
    typed_nodes(parsed, &[PLAIN_IMPORT_KIND, FROM_IMPORT_KIND])
        .into_iter()
        .filter(|statement| !is_type_checking_only(parsed, *statement))
        .filter(|statement| {
            heads
                .as_ref()
                .is_none_or(|heads| statement_matches(parsed, *statement, heads))
        })
        .collect()
}

fn statement_targets(
    parsed: &ParsedFile,
    statement: Node<'_>,
    uses: &AttributeUses,
    called: &FxHashSet<String>,
) -> Vec<String> {
    if statement.kind() == PLAIN_IMPORT_KIND {
        plain_import_targets(parsed, statement, uses, called)
    } else {
        from_import_targets(parsed, statement, called)
    }
}

fn relevant_uses(parsed: &ParsedFile, statements: &[Node<'_>]) -> AttributeUses {
    if statements.iter().any(|statement| statement.kind() == PLAIN_IMPORT_KIND) {
        attribute_uses(parsed)
    } else {
        AttributeUses::default()
    }
}

pub fn python_import_targets(parsed: &ParsedFile, packages: Option<&FxHashSet<String>>) -> Vec<(String, usize)> {
    let statements = candidate_statements(parsed, packages);
    if statements.is_empty() {
        return Vec::new();
    }
    let called = called_references(parsed);
    let uses = relevant_uses(parsed, &statements);
    statements
        .into_iter()
        .flat_map(|statement| {
            let line = line_of(statement);
            statement_targets(parsed, statement, &uses, &called)
                .into_iter()
                .map(move |target| (target, line))
        })
        .collect()
}

#[cfg(test)]
#[path = "python_imports_tests.rs"]
mod tests;
