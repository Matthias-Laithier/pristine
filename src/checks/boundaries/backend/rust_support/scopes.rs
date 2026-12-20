use tree_sitter::Node;

use super::bindings::RustBindings;
use super::in_test_scope;
use crate::syntax::ParsedFile;

pub struct RustScopes {
    root: RustBindings,
    nested: Vec<(usize, usize, RustBindings)>,
}

impl RustScopes {
    pub fn from(parsed: &ParsedFile) -> Self {
        let root = RustBindings::from_container(parsed, parsed.tree.root_node());
        let nested = collect_nested_scopes(parsed);
        Self { root, nested }
    }

    pub fn for_node(&self, node: Node<'_>) -> &RustBindings {
        if self.nested.is_empty() {
            return &self.root;
        }
        let start = node.start_byte();
        let end = node.end_byte();
        let limit = self.nested.partition_point(|(mod_start, _, _)| *mod_start <= start);
        self.nested[..limit]
            .iter()
            .rev()
            .find(|(_, mod_end, _)| end <= *mod_end)
            .map_or(&self.root, |(_, _, bindings)| bindings)
    }

    pub fn any_has_root(&self, roots: &[&str]) -> bool {
        self.root.has_root(roots) || self.nested.iter().any(|(_, _, bindings)| bindings.has_root(roots))
    }

    pub fn any_imports(&self, targets: &[&str]) -> bool {
        self.root.imports_any(targets) || self.nested.iter().any(|(_, _, bindings)| bindings.imports_any(targets))
    }
}

fn collect_nested_scopes(parsed: &ParsedFile) -> Vec<(usize, usize, RustBindings)> {
    if !parsed.rust_semantics().has_mod_item {
        return Vec::new();
    }
    let mut nested = Vec::new();
    for module in parsed.nodes_of(&["mod_item"]) {
        if !in_test_scope(parsed, module)
            && let Some(body) = module.child_by_field_name("body")
        {
            nested.push((
                body.start_byte(),
                body.end_byte(),
                RustBindings::from_container(parsed, body),
            ));
        }
    }
    nested.sort_unstable_by(|left, right| left.0.cmp(&right.0).then_with(|| right.1.cmp(&left.1)));
    nested
}
