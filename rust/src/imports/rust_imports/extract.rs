use tree_sitter::{Node, Tree};

use super::declarations::{attribute_mentions_test, record_include, record_pending_attribute};
use super::macros::record_macro_mods;
use super::signals::{FileSignals, ImportKinds, import_kinds};
use super::use_tree::record_use;
use crate::files::RUST_TEST_SUPPORT_FILES;
use crate::imports::paths::basename;
use crate::reports::outcomes::RustImport;
use crate::syntax::node_text;

const INTERNAL_CRATES: &[&str] = &["crate", "self", "super", "std", "core", "alloc", "proc_macro", "test"];

#[derive(Clone, Copy)]
struct WalkScope {
    in_test: bool,
    in_module: bool,
}

#[derive(Clone, Copy)]
struct ExtractCtx<'a> {
    text: &'a str,
    bytes: &'a [u8],
    signals: FileSignals,
    kinds: &'static ImportKinds,
}

pub fn external_crates_in_imports(imports: &[RustImport]) -> Vec<(usize, String)> {
    let mut crates: Vec<(usize, String)> = imports
        .iter()
        .filter(|import| !import.is_mod_decl)
        .filter_map(|import| {
            let segment = import.path.split("::").next()?;
            (!INTERNAL_CRATES.contains(&segment)).then(|| (import.line, segment.to_string()))
        })
        .collect();
    crates.dedup();
    crates
}

pub fn is_rust_test_support(path: &str) -> bool {
    let name = basename(path);
    RUST_TEST_SUPPORT_FILES.contains(&name) || name.ends_with("_tests.rs")
}

pub fn extract_rust_imports(text: &str, tree: &Tree) -> Vec<RustImport> {
    let bytes = text.as_bytes();
    let signals = FileSignals::from_bytes(bytes);
    if !signals.has_use && !signals.has_mod && !signals.has_include {
        return Vec::new();
    }
    let ctx = ExtractCtx {
        text,
        bytes,
        signals,
        kinds: import_kinds(),
    };
    let mut imports = Vec::new();
    let root_scope = WalkScope {
        in_test: false,
        in_module: true,
    };
    collect_items(tree.root_node(), ctx, root_scope, &mut imports);
    imports
}

fn collect_items(node: Node<'_>, ctx: ExtractCtx<'_>, scope: WalkScope, out: &mut Vec<RustImport>) {
    let k = ctx.kinds;
    let mut cursor = node.walk();
    let (mut scope_test, mut pending_test, mut pending_path) = (scope.in_test, false, None);
    for child in node.named_children(&mut cursor) {
        let id = child.kind_id();
        if id == k.inner_attr {
            scope_test = scope_test || attribute_mentions_test(node_text(ctx.text, child));
            continue;
        }
        if id == k.attr {
            let (text, has_mod) = (ctx.text, ctx.signals.has_mod);
            record_pending_attribute(child, text, scope_test, has_mod, &mut pending_test, &mut pending_path);
            continue;
        }
        if k.comments.contains(id) {
            continue;
        }
        let item_scope = WalkScope {
            in_test: scope_test || pending_test,
            in_module: scope.in_module,
        };
        pending_test = false;
        dispatch_item(child, id, ctx, item_scope, pending_path.take(), out);
    }
}

fn dispatch_macro(child: Node<'_>, ctx: ExtractCtx<'_>, scope: WalkScope, out: &mut Vec<RustImport>) {
    if ctx.signals.has_include {
        record_include(child, ctx.text, scope.in_test, out);
    }
    if scope.in_module && ctx.signals.has_macro_mod {
        record_macro_mods(child, ctx.text, scope.in_test, out);
    }
}

fn dispatch_item(
    child: Node<'_>,
    id: u16,
    ctx: ExtractCtx<'_>,
    scope: WalkScope,
    item_path: Option<String>,
    out: &mut Vec<RustImport>,
) {
    let k = ctx.kinds;
    if id == k.mod_item {
        record_mod(child, ctx, scope, item_path, out);
    } else if id == k.use_decl {
        record_use(child, ctx.text, scope.in_test, out);
    } else if id == k.macro_inv {
        dispatch_macro(child, ctx, scope, out);
    } else if k.containers.contains(id)
        && ctx
            .signals
            .slice_may_match(&ctx.bytes[child.start_byte()..child.end_byte()])
    {
        let next = WalkScope {
            in_test: scope.in_test,
            in_module: scope.in_module && k.module_containers.contains(id),
        };
        collect_items(child, ctx, next, out);
    }
}

fn record_mod(
    node: Node<'_>,
    ctx: ExtractCtx<'_>,
    scope: WalkScope,
    attr_path: Option<String>,
    out: &mut Vec<RustImport>,
) {
    let Some(name) = node.child_by_field_name("name") else {
        return;
    };
    let Some(body) = node.child_by_field_name("body") else {
        let path = attr_path.unwrap_or_else(|| node_text(ctx.text, name).trim_start_matches("r#").to_string());
        out.push(RustImport {
            line: node.start_position().row + 1,
            path,
            is_mod_decl: true,
            in_test: scope.in_test,
        });
        return;
    };
    if ctx
        .signals
        .slice_may_match(&ctx.bytes[body.start_byte()..body.end_byte()])
    {
        collect_items(body, ctx, scope, out);
    }
}
