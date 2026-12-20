use tree_sitter::{Node, TreeCursor};

pub(super) type Bindings<'a> = rustc_hash::FxHashMap<&'a str, u32>;

#[derive(Clone, Copy)]
pub(super) enum BindingMode {
    Body,
    Pattern { in_path: bool },
}

pub(super) fn is_path_parent(kind: &str) -> bool {
    matches!(kind, "scoped_identifier" | "scoped_type_identifier")
}

fn insert_binding<'a>(bindings: &mut Bindings<'a>, name: &'a str) {
    let next = bindings.len() as u32;
    bindings.entry(name).or_insert(next);
}

pub(super) fn seed_parameters<'a>(function: Node<'_>, text: &'a str, bindings: &mut Bindings<'a>) -> u32 {
    let Some(parameters) = function.child_by_field_name("parameters") else {
        return 0;
    };
    let mut params = 0u32;
    let mut cursor = parameters.walk();
    for parameter in parameters.named_children(&mut cursor) {
        match parameter.child_by_field_name("pattern") {
            Some(pattern) => {
                let mut pattern_cursor = pattern.walk();
                params += collect_bindings(
                    &mut pattern_cursor,
                    text,
                    bindings,
                    BindingMode::Pattern { in_path: false },
                );
            }
            None => {
                insert_binding(bindings, "self");
                params += 1;
            }
        }
    }
    params
}

pub(super) fn collect_bindings<'a>(
    cursor: &mut TreeCursor<'_>,
    text: &'a str,
    bindings: &mut Bindings<'a>,
    mode: BindingMode,
) -> u32 {
    let pattern = match mode {
        BindingMode::Pattern { in_path: true } => return 0,
        BindingMode::Pattern { in_path: false } => true,
        BindingMode::Body => false,
    };
    let node = cursor.node();
    let kind = node.kind();
    if pattern && matches!(kind, "identifier" | "shorthand_field_identifier" | "self") {
        insert_binding(bindings, &text[node.byte_range()]);
        return 1;
    }
    if node.named_child_count() == 0 {
        return 0;
    }
    walk_binding_children(cursor, kind, text, bindings, pattern)
}

fn next_binding_mode(pattern: bool, kind: &str, field: Option<&str>, in_path: bool) -> BindingMode {
    if pattern || is_pattern_field(kind, field) {
        BindingMode::Pattern { in_path }
    } else {
        BindingMode::Body
    }
}

fn walk_binding_children<'a>(
    cursor: &mut TreeCursor<'_>,
    kind: &str,
    text: &'a str,
    bindings: &mut Bindings<'a>,
    pattern: bool,
) -> u32 {
    if !cursor.goto_first_child() {
        return 0;
    }
    let in_path = is_path_parent(kind);
    let mut count = 0u32;
    loop {
        let child = cursor.node();
        let field = cursor.field_name();
        if child.is_named() && !(pattern && field == Some("type")) {
            count += collect_bindings(cursor, text, bindings, next_binding_mode(pattern, kind, field, in_path));
        }
        if !cursor.goto_next_sibling() {
            break;
        }
    }
    cursor.goto_parent();
    count
}

fn is_pattern_field(parent_kind: &str, field: Option<&str>) -> bool {
    if parent_kind == "match_pattern" {
        return field != Some("condition");
    }
    field == Some("pattern")
        && matches!(
            parent_kind,
            "let_declaration" | "let_condition" | "for_expression" | "parameter"
        )
}
