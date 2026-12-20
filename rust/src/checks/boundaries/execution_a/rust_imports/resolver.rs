use tree_sitter::Node;

use super::calls::{call_function_node, call_path_cow, function_path_cow, single_argument};
use super::shadowing::is_shadowed;
use crate::syntax::ParsedFile;
use crate::syntax::rust_semantics::RustFileSemantics;

pub struct RustResolver<'a> {
    parsed: &'a ParsedFile,
    data: &'a RustFileSemantics,
}

impl<'a> RustResolver<'a> {
    pub fn new(parsed: &'a ParsedFile) -> Self {
        Self {
            parsed,
            data: parsed.rust_semantics(),
        }
    }

    #[inline]
    pub fn parsed(&self) -> &'a ParsedFile {
        self.parsed
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn semantics(&self) -> &'a RustFileSemantics {
        self.data
    }

    #[inline]
    pub fn in_test_scope(&self, node: Node<'_>) -> bool {
        self.data.in_test_scope(self.parsed, node)
    }

    #[inline]
    pub fn has_any_use(&self, head: &str) -> bool {
        if self.data.root_uses.as_ref().is_some_and(|uses| uses.contains_key(head)) {
            return true;
        }
        if self.data.other_uses.is_empty() {
            return false;
        }
        self.data.other_uses.len() > 8 || self.data.other_uses.values().any(|uses| uses.contains_key(head))
    }

    fn match_resolved<T>(
        &self,
        node: Node<'_>,
        head: &str,
        tail: &str,
        normalized: &str,
        matcher: impl FnOnce(&str) -> Option<T>,
    ) -> Option<T> {
        let use_target = self
            .has_any_use(head)
            .then(|| self.data.lookup_use(node, head))
            .flatten();
        match use_target {
            None => matcher(normalized),
            Some(target) if tail.is_empty() => matcher(target),
            Some(target) => matcher(&format!("{target}::{tail}")),
        }
    }

    pub fn match_path<T>(
        &self,
        node: Node<'_>,
        raw_path: &str,
        is_absolute: bool,
        type_or_module: bool,
        matcher: impl FnOnce(&str) -> Option<T>,
    ) -> Option<T> {
        let normalized = raw_path.trim_start_matches("::");
        if normalized.is_empty() {
            return None;
        }
        if is_absolute {
            return matcher(normalized);
        }
        let (head, tail) = normalized.split_once("::").unwrap_or((normalized, ""));
        let matched = self.match_resolved(node, head, tail, normalized, matcher)?;
        if is_shadowed(self.parsed, node, head, type_or_module || !tail.is_empty()) {
            return None;
        }
        Some(matched)
    }

    pub fn match_call<T>(&self, call: Node<'_>, matcher: impl FnOnce(&str) -> Option<T>) -> Option<T> {
        let (raw, is_absolute) = call_path_cow(self.parsed, call)?;
        self.match_path(call, &raw, is_absolute, false, matcher)
    }

    pub fn match_call_function<T>(
        &self,
        call: Node<'_>,
        function: Node<'_>,
        matcher: impl FnOnce(&str) -> Option<T>,
    ) -> Option<T> {
        let (raw, is_absolute) = function_path_cow(self.parsed, function)?;
        self.match_path(call, &raw, is_absolute, false, matcher)
    }

    pub fn is_drop_call(&self, call: Node<'_>) -> bool {
        if !self.data.has_drop {
            return false;
        }
        let Some(function) = call_function_node(call) else {
            return false;
        };
        let Some((raw, is_absolute)) = function_path_cow(self.parsed, function) else {
            return false;
        };
        let head = raw.split_once("::").map_or(raw.as_ref(), |(head, _)| head);
        if !raw.ends_with("drop") && (!self.data.has_use_as_clause || !self.has_any_use(head)) {
            return false;
        }
        if single_argument(call).is_none() {
            return false;
        }
        self.match_path(call, &raw, is_absolute, false, |resolved| {
            matches!(resolved, "drop" | "std::mem::drop" | "core::mem::drop").then_some(())
        })
        .is_some()
    }
}

#[cfg(test)]
#[path = "resolver_tests.rs"]
mod tests;
