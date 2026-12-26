use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::scopes::{collect_bound_names, is_relevant};
use super::script_imported_names;
use crate::syntax::ParsedFile;
use crate::syntax::fields::{FieldIds, child_by_field_id, field_ids};
use crate::syntax::kinds::{KindTable, kind_table};
use crate::syntax::splat::{KindSet, next_sibling_or_up};

const SHADOW_KINDS: &[&str] = &[
    "import_statement",
    "variable_declarator",
    "function_declaration",
    "class_declaration",
    "required_parameter",
    "optional_parameter",
    "arrow_function",
    "assignment_expression",
    "augmented_assignment_expression",
    "for_in_statement",
    "catch_clause",
];

struct ShadowIds {
    import_stmt: u16,
    var_decl: u16,
    fn_decl: u16,
    class_decl: u16,
    req_param: u16,
    opt_param: u16,
    arrow_fn: u16,
    assign: u16,
    aug_assign: u16,
    for_in: u16,
    catch: u16,
    ident: u16,
    fields: &'static FieldIds,
}

impl ShadowIds {
    fn new(parsed: &ParsedFile, table: &KindTable) -> Self {
        Self {
            import_stmt: table.named_id("import_statement"),
            var_decl: table.named_id("variable_declarator"),
            fn_decl: table.named_id("function_declaration"),
            class_decl: table.named_id("class_declaration"),
            req_param: table.named_id("required_parameter"),
            opt_param: table.named_id("optional_parameter"),
            arrow_fn: table.named_id("arrow_function"),
            assign: table.named_id("assignment_expression"),
            aug_assign: table.named_id("augmented_assignment_expression"),
            for_in: table.named_id("for_in_statement"),
            catch: table.named_id("catch_clause"),
            ident: table.named_id("identifier"),
            fields: field_ids(parsed.language),
        }
    }
}

fn insert_if_relevant(imports: &FxHashMap<String, String>, shadowed: &mut FxHashSet<String>, name: &str) {
    if is_relevant(imports, name) && !shadowed.contains(name) {
        shadowed.insert(name.to_string());
    }
}

fn record_shadow_pattern(
    parsed: &ParsedFile,
    pattern: Option<Node<'_>>,
    imports: &FxHashMap<String, String>,
    shadowed: &mut FxHashSet<String>,
) {
    let Some(pattern) = pattern else {
        return;
    };
    collect_bound_names(parsed, pattern, &mut |name| {
        insert_if_relevant(imports, shadowed, name);
    });
}

fn record_import_shadow(
    parsed: &ParsedFile,
    node: Node<'_>,
    root: Node<'_>,
    seen_imports: &mut FxHashSet<String>,
    shadowed: &mut FxHashSet<String>,
) {
    let nested = node.parent() != Some(root);
    for (name, _) in script_imported_names(parsed, node) {
        if nested || !seen_imports.insert(name.clone()) {
            shadowed.insert(name);
        }
    }
}

fn record_assignment_shadow(
    parsed: &ParsedFile,
    node: Node<'_>,
    ids: &ShadowIds,
    imports: &FxHashMap<String, String>,
    shadowed: &mut FxHashSet<String>,
) {
    let Some(target) = child_by_field_id(node, ids.fields.left).filter(|target| target.kind_id() == ids.ident) else {
        return;
    };
    insert_if_relevant(imports, shadowed, parsed.node_text(target));
}

fn record_shadow_node(
    parsed: &ParsedFile,
    node: Node<'_>,
    root: Node<'_>,
    ids: &ShadowIds,
    imports: &FxHashMap<String, String>,
    seen_imports: &mut FxHashSet<String>,
    shadowed: &mut FxHashSet<String>,
) {
    let kind_id = node.kind_id();
    if kind_id == ids.import_stmt {
        if !imports.is_empty() {
            record_import_shadow(parsed, node, root, seen_imports, shadowed);
        }
        return;
    }
    if kind_id == ids.assign || kind_id == ids.aug_assign {
        record_assignment_shadow(parsed, node, ids, imports, shadowed);
    } else if kind_id == ids.for_in {
        record_shadow_pattern(parsed, child_by_field_id(node, ids.fields.left), imports, shadowed);
    } else if kind_id == ids.var_decl || kind_id == ids.fn_decl || kind_id == ids.class_decl {
        record_shadow_pattern(parsed, child_by_field_id(node, ids.fields.name), imports, shadowed);
    } else if kind_id == ids.req_param || kind_id == ids.opt_param {
        record_shadow_pattern(parsed, child_by_field_id(node, ids.fields.pattern), imports, shadowed);
    } else if kind_id == ids.arrow_fn || kind_id == ids.catch {
        record_shadow_pattern(parsed, child_by_field_id(node, ids.fields.parameter), imports, shadowed);
    }
}

pub(super) fn shadowed_names(parsed: &ParsedFile, imports: &FxHashMap<String, String>) -> FxHashSet<String> {
    let table = kind_table(parsed.language);
    let ids = ShadowIds::new(parsed, table);
    let (mut shadowed, mut seen_imports) = (FxHashSet::default(), FxHashSet::default());
    let root = parsed.root();
    if parsed.has_csr() {
        for node in parsed.nodes_of(SHADOW_KINDS) {
            record_shadow_node(parsed, node, root, &ids, imports, &mut seen_imports, &mut shadowed);
        }
        return shadowed;
    }
    let kind_ids: Vec<u16> = SHADOW_KINDS.iter().map(|kind| table.named_id(kind)).collect();
    let kind_set = KindSet::from_ids(&kind_ids);
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let id = node.kind_id();
        if node.is_named() && kind_set.contains(id) {
            record_shadow_node(parsed, node, root, &ids, imports, &mut seen_imports, &mut shadowed);
        }
        let descend = !table.is_leaf(id) && cursor.goto_first_child();
        if !descend && !next_sibling_or_up(&mut cursor) {
            return shadowed;
        }
    }
}
