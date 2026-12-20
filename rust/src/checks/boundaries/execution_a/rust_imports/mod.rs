mod calls;
mod patterns;
mod resolver;
mod shadowing;

use tree_sitter::Node;

use crate::syntax::ParsedFile;

pub use calls::{
    call_function_node, chain_methods, is_wildcard_let_value, method_call, nth_argument, root_call, single_argument,
    unwrap_parens,
};
pub use resolver::RustResolver;
pub use shadowing::resolves_to_let;

#[cfg(test)]
pub fn in_test_scope(parsed: &ParsedFile, node: Node<'_>) -> bool {
    RustResolver::new(parsed).in_test_scope(node)
}

pub fn is_non_production(parsed: &ParsedFile) -> bool {
    super::rust_paths::is_cargo_support(parsed) || super::rust_paths::is_build_script(parsed)
}

#[cfg(test)]
pub fn resolve_call(parsed: &ParsedFile, call: Node<'_>) -> Option<String> {
    RustResolver::new(parsed).match_call(call, |resolved| Some(resolved.to_string()))
}

pub fn is_inside_tokio_timeout(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let resolver = RustResolver::new(parsed);
    std::iter::successors(node.parent(), |current| current.parent())
        .take_while(|ancestor| !matches!(ancestor.kind(), "function_item" | "closure_expression"))
        .any(|ancestor| {
            ancestor.kind() == "call_expression"
                && resolver
                    .match_call(ancestor, |resolved| {
                        matches!(resolved, "tokio::time::timeout" | "tokio::time::timeout_at").then_some(())
                    })
                    .is_some()
        })
}

#[cfg(test)]
mod tests;
