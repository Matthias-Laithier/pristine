use tree_sitter::Node;

use crate::checks::core::rust_quality::unwrap_parens;
use crate::syntax::ParsedFile;

const PARSE_TRAIT_SUFFIXES: &[&str] = &["From", "FromStr", "TryFrom", "Deserialize", "Visitor"];
const PARSE_FN_PREFIXES: &[&str] = &["parse_", "from_str", "try_from", "deserialize"];
const PARSE_FN_NAMES: &[&str] = &["parse", "from_str", "try_from", "deserialize"];
const MAX_LABEL_LEN: usize = 32;

pub(super) fn in_parsing_boundary(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(parent) = current {
        match parent.kind() {
            "impl_item" if is_parse_trait_impl(parsed, parent) => return true,
            "function_item" if is_parse_function(parsed, parent) => return true,
            _ => current = parent.parent(),
        }
    }
    false
}

fn is_parse_trait_impl(parsed: &ParsedFile, impl_item: Node<'_>) -> bool {
    let Some(trait_node) = impl_item.child_by_field_name("trait") else {
        return false;
    };
    let text = parsed.node_text(trait_node);
    let base = text.split('<').next().unwrap_or(text);
    let tail = base.rsplit("::").next().unwrap_or(base).trim();
    PARSE_TRAIT_SUFFIXES.iter().any(|suffix| tail.ends_with(suffix))
}

fn is_parse_function(parsed: &ParsedFile, func: Node<'_>) -> bool {
    let Some(name_node) = func.child_by_field_name("name") else {
        return false;
    };
    let name = parsed.node_text(name_node);
    if PARSE_FN_NAMES.contains(&name) || PARSE_FN_PREFIXES.iter().any(|prefix| name.starts_with(prefix)) {
        return true;
    }
    func.child_by_field_name("return_type")
        .map(|rt| parsed.node_text(rt))
        .is_some_and(|rt| rt.contains("Self"))
}

pub(super) fn enum_target_name<'a>(parsed: &'a ParsedFile, expr: Node<'a>) -> Option<&'a str> {
    let unwrapped = unwrap_option_or_result_variant(parsed, unwrap_parens(expr));
    let path_node = match unwrapped.kind() {
        "scoped_identifier" => unwrapped,
        "call_expression" | "struct_expression" => unwrapped
            .child_by_field_name("function")
            .or_else(|| unwrapped.child_by_field_name("name"))?,
        _ => return None,
    };
    let text = parsed.node_text(path_node);
    let (prefix, variant) = text.rsplit_once("::")?;
    let enum_name = prefix.rsplit("::").next().unwrap_or(prefix);
    let valid = enum_name.starts_with(|c: char| c.is_ascii_uppercase())
        && variant.starts_with(|c: char| c.is_ascii_uppercase());
    valid.then_some(enum_name)
}

fn unwrap_option_or_result_variant<'a>(parsed: &'a ParsedFile, expr: Node<'a>) -> Node<'a> {
    if expr.kind() != "call_expression" {
        return expr;
    }
    let Some(func) = expr.child_by_field_name("function") else {
        return expr;
    };
    let Some(args) = expr.child_by_field_name("arguments") else {
        return expr;
    };
    let name = parsed.node_text(func).rsplit("::").next().unwrap_or("");
    if matches!(name, "Some" | "Ok") && args.named_child_count() == 1 {
        return args.named_child(0).map(unwrap_parens).unwrap_or(expr);
    }
    expr
}

pub(super) fn collect_pattern_literals<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    out: &mut rustc_hash::FxHashSet<&'a str>,
) {
    if node.kind() == "string_literal" {
        if let Some(label) = extract_domain_label(parsed.node_text(node)) {
            out.insert(label);
        }
        return;
    }
    if !matches!(node.kind(), "match_pattern" | "or_pattern" | "tuple_struct_pattern") {
        return;
    }
    for child in crate::syntax::named_children(node)
        .into_iter()
        .filter(|c| c.kind() != "match_guard")
    {
        collect_pattern_literals(parsed, child, out);
    }
}

fn extract_domain_label(raw: &str) -> Option<&str> {
    let inner = raw.strip_prefix('"')?.strip_suffix('"')?;
    if inner.len() < 2 || inner.len() > MAX_LABEL_LEN || !inner.as_bytes()[0].is_ascii_alphanumeric() {
        return None;
    }
    inner
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b' ')
        .then_some(inner)
}
