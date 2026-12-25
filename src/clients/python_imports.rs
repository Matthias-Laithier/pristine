use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::{Node, TreeCursor};

use crate::clients::syntax::{ancestors, compact_text, dotted_prefixes, field_children, node_text};
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::kinds::kind_id_for;
use crate::syntax::{Language, ParsedFile, line_of};

pub const TYPE_CHECKING_CONDITIONS: &[&str] = &["TYPE_CHECKING", "typing.TYPE_CHECKING"];
pub const PLAIN_IMPORT_KIND: &str = "import_statement";
pub const FROM_IMPORT_KIND: &str = "import_from_statement";
pub const IF_KIND: &str = "if_statement";
pub const RAISE_KIND: &str = "raise_statement";
pub type AttributeUses = FxHashMap<String, FxHashSet<String>>;
pub use crate::clients::syntax::{bound_name, imported_locals, imported_name, qualified};

struct Ids(u16, u16, u16, u16, u16, u16, &'static FieldIds);

impl Ids {
    fn load() -> Self {
        Self(
            kind_id_for(Language::Python, PLAIN_IMPORT_KIND),
            kind_id_for(Language::Python, FROM_IMPORT_KIND),
            kind_id_for(Language::Python, IF_KIND),
            kind_id_for(Language::Python, RAISE_KIND),
            kind_id_for(Language::Python, "attribute"),
            kind_id_for(Language::Python, "call"),
            field_ids(Language::Python),
        )
    }
}

fn is_tc_if(parsed: &ParsedFile, node: Node<'_>, ids: &Ids) -> bool {
    node.kind_id() == ids.2
        && child_by_field_id(node, ids.6.condition)
            .is_some_and(|c| TYPE_CHECKING_CONDITIONS.contains(&node_text(parsed, c)))
}

pub fn is_type_checking_only(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let ids = Ids::load();
    ancestors(node).into_iter().any(|a| is_tc_if(parsed, a, &ids))
}

fn record_attr(parsed: &ParsedFile, node: Node<'_>, ids: &Ids, uses: &mut AttributeUses) {
    let Some(owner) = child_by_field_id(node, ids.6.object) else {
        return;
    };
    let attr = child_by_field_id(node, ids.6.attribute).map_or("", |a| node_text(parsed, a));
    uses.entry(node_text(parsed, owner).to_string())
        .or_default()
        .insert(attr.to_string());
}

fn record_call(parsed: &ParsedFile, call: Node<'_>, ids: &Ids, refs: &mut FxHashSet<String>) {
    let callee = compact_text(parsed, child_by_field_id(call, ids.6.function));
    refs.extend(dotted_prefixes(callee.split('(').next().unwrap_or("")));
}

fn ascend(cursor: &mut TreeCursor<'_>, stack: &mut Vec<(u16, bool)>, tc_depth: &mut usize) -> bool {
    while !cursor.goto_next_sibling() {
        if !cursor.goto_parent() {
            return false;
        }
        *tc_depth -= stack.pop().map_or(0, |(_, tc)| usize::from(tc));
    }
    true
}

fn walk<'t>(parsed: &'t ParsedFile, ids: &Ids, mut visit: impl FnMut(Node<'t>, u16, usize)) {
    let mut cursor = parsed.root().walk();
    let (mut stack, mut tc_depth) = (Vec::<(u16, bool)>::with_capacity(32), 0usize);
    loop {
        let node = cursor.node();
        visit(node, stack.last().map_or(0, |(k, _)| *k), tc_depth);
        if cursor.goto_first_child() {
            let tc = is_tc_if(parsed, node, ids);
            tc_depth += usize::from(tc);
            stack.push((node.kind_id(), tc));
        } else if !ascend(&mut cursor, &mut stack, &mut tc_depth) {
            return;
        }
    }
}

pub fn attribute_uses(parsed: &ParsedFile) -> AttributeUses {
    let (ids, mut uses) = (Ids::load(), AttributeUses::default());
    walk(parsed, &ids, |node, _, _| {
        if node.kind_id() == ids.4 {
            record_attr(parsed, node, &ids, &mut uses);
        }
    });
    uses
}

pub fn called_references(parsed: &ParsedFile) -> FxHashSet<String> {
    let (ids, mut refs) = (Ids::load(), FxHashSet::default());
    walk(parsed, &ids, |node, parent_kind, _| {
        if node.kind_id() == ids.5 && parent_kind != ids.3 {
            record_call(parsed, node, &ids, &mut refs);
        }
    });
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
        let (module, bound) = (imported_name(parsed, name), bound_name(parsed, name));
        let Some(attrs) = uses.get(&bound) else { continue };
        targets.extend(
            attrs
                .iter()
                .filter(|a| called.contains(&qualified(&bound, a)))
                .map(|a| qualified(&module, a)),
        );
    }
    targets
}

pub fn from_import_targets(parsed: &ParsedFile, statement: Node<'_>, called: &FxHashSet<String>) -> Vec<String> {
    let module =
        child_by_field_id(statement, field_ids(Language::Python).module_name).map_or("", |m| node_text(parsed, m));
    field_children(statement, "name")
        .into_iter()
        .filter(|name| called.contains(&bound_name(parsed, *name)))
        .map(|name| qualified(module, &imported_name(parsed, name)))
        .collect()
}

fn matches_import(parsed: &ParsedFile, node: Node<'_>, ids: &Ids, heads: Option<&FxHashSet<String>>) -> bool {
    if node.kind_id() != ids.0 && node.kind_id() != ids.1 {
        return false;
    }
    let Some(heads) = heads else { return true };
    if node.kind_id() == ids.1 {
        return child_by_field_id(node, ids.6.module_name)
            .map(|m| node_text(parsed, m))
            .is_some_and(|m| !m.is_empty() && heads.contains(m.split('.').next().unwrap_or("")));
    }
    field_children(node, "name").into_iter().any(|name| {
        let module = imported_name(parsed, name);
        !module.is_empty() && heads.contains(module.split('.').next().unwrap_or(""))
    })
}

fn resolve_targets(
    parsed: &ParsedFile,
    statements: Vec<Node<'_>>,
    data: (&Ids, &AttributeUses, &FxHashSet<String>),
) -> Vec<(String, usize)> {
    let (ids, uses, called) = data;
    statements
        .into_iter()
        .flat_map(|s| {
            let line = line_of(s);
            let found = if s.kind_id() == ids.0 {
                plain_import_targets(parsed, s, uses, called)
            } else {
                from_import_targets(parsed, s, called)
            };
            found.into_iter().map(move |target| (target, line))
        })
        .collect()
}

pub fn python_import_targets(parsed: &ParsedFile, packages: Option<&FxHashSet<String>>) -> Vec<(String, usize)> {
    if !parsed.text.contains("import") {
        return Vec::new();
    }
    let ids = Ids::load();
    let heads = packages.map(|p| {
        p.iter()
            .map(|s| s.split('.').next().unwrap_or("").to_string())
            .collect()
    });
    let (mut statements, mut called, mut uses) = (Vec::new(), FxHashSet::default(), AttributeUses::default());
    walk(parsed, &ids, |node, parent_kind, tc_depth| {
        if node.kind_id() == ids.4 {
            return record_attr(parsed, node, &ids, &mut uses);
        }
        if node.kind_id() == ids.5 && parent_kind != ids.3 {
            return record_call(parsed, node, &ids, &mut called);
        }
        if tc_depth == 0 && matches_import(parsed, node, &ids, heads.as_ref()) {
            statements.push(node);
        }
    });
    resolve_targets(parsed, statements, (&ids, &uses, &called))
}

#[cfg(test)]
#[path = "python_imports_tests.rs"]
mod tests;
