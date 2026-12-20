use std::sync::LazyLock;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::core::placement::common::is_cfg_test_attribute;
use crate::syntax::parsing::compact_str;
use crate::syntax::splat::KindSet;
use crate::syntax::{Language, kind_id_for, node_text};

struct CohesionKinds {
    inner_attr: u16,
    attr: u16,
    comments: KindSet,
    mod_item: u16,
    use_decl: u16,
    impl_item: u16,
    visibility: u16,
    named: KindSet,
    values: KindSet,
}

fn cohesion_kinds() -> &'static CohesionKinds {
    static KINDS: LazyLock<CohesionKinds> = LazyLock::new(|| {
        let lang = Language::Rust.ts_language();
        CohesionKinds {
            inner_attr: kind_id_for(Language::Rust, "inner_attribute_item"),
            attr: kind_id_for(Language::Rust, "attribute_item"),
            comments: KindSet::from_kinds(&lang, &["line_comment", "block_comment"]),
            mod_item: kind_id_for(Language::Rust, "mod_item"),
            use_decl: kind_id_for(Language::Rust, "use_declaration"),
            impl_item: kind_id_for(Language::Rust, "impl_item"),
            visibility: kind_id_for(Language::Rust, "visibility_modifier"),
            named: KindSet::from_kinds(
                &lang,
                &[
                    "function_item",
                    "struct_item",
                    "enum_item",
                    "trait_item",
                    "const_item",
                    "static_item",
                    "type_item",
                ],
            ),
            values: KindSet::from_kinds(&lang, &["const_item", "static_item", "type_item"]),
        }
    });
    &KINDS
}

pub(super) struct ActiveItem<'tree> {
    pub(super) node: Node<'tree>,
    pub(super) attrs: Vec<Node<'tree>>,
}

pub(super) struct Declarations<'tree, 'text> {
    pub(super) items: Vec<(ActiveItem<'tree>, Option<&'text str>)>,
    pub(super) public: FxHashSet<&'text str>,
}

fn test_attribute(text: &str, node: Node<'_>) -> bool {
    crate::syntax::is_rust_test_attribute(node_text(text, node))
}

pub(super) fn active_items<'tree>(text: &str, root: Node<'tree>) -> Option<Vec<ActiveItem<'tree>>> {
    let k = cohesion_kinds();
    let mut cursor = root.walk();
    let mut items = Vec::new();
    let mut attrs = Vec::new();
    let mut is_test = false;
    for child in root.named_children(&mut cursor) {
        let id = child.kind_id();
        if id == k.inner_attr && is_cfg_test_attribute(node_text(text, child)) {
            return None;
        }
        if id == k.attr || id == k.inner_attr {
            is_test = is_test || test_attribute(text, child);
            attrs.push(child);
            continue;
        }
        if k.comments.contains(id) {
            continue;
        }
        push_active_item(child, &mut attrs, &mut is_test, &mut items);
    }
    Some(items)
}

fn push_active_item<'tree>(
    node: Node<'tree>,
    attrs: &mut Vec<Node<'tree>>,
    is_test: &mut bool,
    items: &mut Vec<ActiveItem<'tree>>,
) {
    if !*is_test {
        items.push(ActiveItem {
            node,
            attrs: std::mem::take(attrs),
        });
    } else {
        attrs.clear();
    }
    *is_test = false;
}

fn barrel_item(item: &ActiveItem<'_>, k: &CohesionKinds) -> bool {
    let id = item.node.kind_id();
    id == k.use_decl || (id == k.mod_item && item.node.child_by_field_name("body").is_none())
}

pub(super) fn pure_barrel(items: &[ActiveItem<'_>]) -> bool {
    let k = cohesion_kinds();
    items.iter().any(|item| item.node.kind_id() == k.use_decl) && items.iter().all(|item| barrel_item(item, k))
}

pub(super) fn exempt_content(items: &[ActiveItem<'_>]) -> bool {
    let k = cohesion_kinds();
    let values = items.iter().any(|item| k.values.contains(item.node.kind_id()));
    let only_values = values
        && items
            .iter()
            .all(|item| k.values.contains(item.node.kind_id()) || barrel_item(item, k));
    only_values || pure_barrel(items)
}

pub(super) fn supported_context(items: &[ActiveItem<'_>]) -> bool {
    let k = cohesion_kinds();
    items.iter().all(|item| {
        let id = item.node.kind_id();
        k.named.contains(id) || id == k.impl_item || barrel_item(item, k)
    })
}

fn item_name<'a>(text: &'a str, node: Node<'_>, k: &CohesionKinds) -> Option<&'a str> {
    if !k.named.contains(node.kind_id()) {
        return None;
    }
    let name = node_text(text, node.child_by_field_name("name")?).trim_start_matches("r#");
    (!name.is_empty()).then_some(name)
}

fn public_item(text: &str, node: Node<'_>, k: &CohesionKinds) -> bool {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .find(|child| child.kind_id() == k.visibility)
        .is_some_and(|visibility| {
            matches!(
                compact_str(node_text(text, visibility)).as_ref(),
                "pub" | "pub(crate)" | "pub(super)"
            )
        })
}

fn declaration_item<'tree, 'text>(
    text: &'text str,
    item: ActiveItem<'tree>,
    k: &CohesionKinds,
) -> Option<(ActiveItem<'tree>, Option<&'text str>)> {
    if item.node.kind_id() == k.impl_item {
        return Some((item, None));
    }
    item_name(text, item.node, k).map(|name| (item, Some(name)))
}

pub(super) fn declarations<'tree, 'text>(
    text: &'text str,
    items: Vec<ActiveItem<'tree>>,
) -> Declarations<'tree, 'text> {
    let k = cohesion_kinds();
    let public = items
        .iter()
        .filter(|item| public_item(text, item.node, k))
        .filter_map(|item| item_name(text, item.node, k))
        .collect();
    let items = items
        .into_iter()
        .filter_map(|item| declaration_item(text, item, k))
        .collect();
    Declarations { items, public }
}
