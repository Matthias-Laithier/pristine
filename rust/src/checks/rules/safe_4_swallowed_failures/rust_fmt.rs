use tree_sitter::Node;

use crate::syntax::{ParsedFile, named_children};

const FALLIBLE_ARGUMENT_MARKERS: &[&str] = &["stderr", "stdout", "io::", "file", "stream"];

fn grouped_import(source: &str, module: &str, member: &str) -> bool {
    let marker = format!("{module}::{{");
    source.match_indices(&marker).any(|(start, _)| {
        let rest = &source[start + marker.len()..];
        rest.split('}').next().is_some_and(|group| group.contains(member))
    })
}

fn has_fmt_import(source: &str) -> bool {
    source.contains("fmt::Write") || grouped_import(source, "fmt", "Write")
}

fn has_io_import(source: &str) -> bool {
    source.contains("io::Write")
        || source.contains("io::prelude")
        || grouped_import(source, "io", "Write")
        || grouped_import(source, "io", "prelude")
}

fn macro_name(parsed: &ParsedFile, invocation: Node<'_>) -> String {
    parsed
        .compact_text(invocation.child_by_field_name("macro"))
        .trim_start_matches("::")
        .to_string()
}

fn is_fmt_macro(parsed: &ParsedFile, invocation: Node<'_>) -> bool {
    matches!(macro_name(parsed, invocation).as_str(), "write" | "writeln")
}

fn is_fmt_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let name = parsed.compact_text(call.child_by_field_name("function"));
    matches!(name.trim_start_matches("::"), "std::fmt::write" | "core::fmt::write")
}

fn macro_first_argument<'a>(parsed: &'a ParsedFile, invocation: Node<'_>) -> Option<&'a str> {
    let tree = named_children(invocation)
        .into_iter()
        .find(|node| node.kind() == "token_tree")?;
    let mut cursor = tree.walk();
    let comma = tree.children(&mut cursor).find(|child| child.kind() == ",");
    let end = comma.map_or_else(|| tree.end_byte().saturating_sub(1), |node| node.start_byte());
    let argument = parsed.text.get(tree.start_byte() + 1..end)?.trim();
    (!argument.is_empty()).then_some(argument)
}

fn call_first_argument<'a>(parsed: &'a ParsedFile, call: Node<'_>) -> Option<&'a str> {
    let arguments = call.child_by_field_name("arguments")?;
    let first = named_children(arguments).first().copied()?;
    Some(parsed.node_text(first).trim())
}

fn fmt_write_argument<'a>(parsed: &'a ParsedFile, receiver: Node<'_>) -> Option<&'a str> {
    match receiver.kind() {
        "macro_invocation" if is_fmt_macro(parsed, receiver) => macro_first_argument(parsed, receiver),
        "call_expression" if is_fmt_call(parsed, receiver) => call_first_argument(parsed, receiver),
        _ => None,
    }
}

fn fallible_argument(argument: &str) -> bool {
    let compact = argument.split_whitespace().collect::<String>().to_lowercase();
    FALLIBLE_ARGUMENT_MARKERS.iter().any(|marker| compact.contains(marker))
}

pub(super) fn is_infallible(
    parsed: &ParsedFile,
    receiver: Option<Node<'_>>,
    fmt_imports_cache: &mut Option<bool>,
) -> bool {
    let Some(receiver) = receiver else {
        return false;
    };
    let Some(argument) = fmt_write_argument(parsed, receiver) else {
        return false;
    };
    let has_infallible_imports = *fmt_imports_cache.get_or_insert_with(|| {
        let source = parsed.text.split_whitespace().collect::<String>();
        has_fmt_import(&source) && !has_io_import(&source)
    });
    has_infallible_imports && !fallible_argument(argument)
}
