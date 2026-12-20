mod bindings;
mod eval;
mod scope;
#[cfg(test)]
mod tests;
mod types;
mod walk;

use memchr::memmem;
use tree_sitter::Node;

use crate::checks::core::rust_quality::{is_exempt_rust_file, is_in_test, sort_and_dedup};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};
use bindings::{has_extractor_hint, has_file_cast_hint, is_boundary_function};
use scope::{LexicalScopes, bind_fn_params};
use walk::walk_lexical;

const CHECK_ID: &str = "SAFE-43";
const RUST_FN_KINDS: &[&str] = &["function_item"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Lossy Numeric Conversions at External Data Boundaries",
        summary: concat!(
            "Demonstrably lossy Rust `as` integer casts (truncation, sign loss, or float-to-int, accounting for 32/64-bit ",
            "`usize`/`isize`) on values extracted from JSON/TOML/parse boundary calls (`as_i64`, `as_u64`, `as_f64`, ",
            "`as_integer`, `as_float`, `parse::<T>`) or lexically resolved typed inputs in external boundary parsers/",
            "handlers (warning). Widening casts, bit-masked/clamped expressions, shadowed bindings, and test/`#[cfg(test)]` ",
            "scopes are exempt."
        ),
        languages: CheckLanguages::RustOnly,
        run: check_lossy_casts,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/casts.rs",
    "fn decode(val: &serde_json::Value) -> u32 {\n    val.as_i64().unwrap_or(0) as u32\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language == Language::Rust { RUST_FN_KINDS } else { &[] }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if is_exempt_rust_file(parsed) || !has_file_cast_hint(parsed.bytes()) {
        return None;
    }
    Some(Box::new(LossyCastVisitor { findings: Vec::new() }))
}

struct LossyCastVisitor {
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for LossyCastVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, func: Node<'a>) {
        let slice = &parsed.bytes()[func.start_byte()..func.end_byte()];
        if memmem::find(slice, b"as").is_none() || is_in_test(parsed, func) {
            return;
        }
        let boundary_fn = is_boundary_function(parsed, func);
        if !boundary_fn && !has_extractor_hint(slice) {
            return;
        }
        let mut scopes = LexicalScopes::new();
        bind_fn_params(parsed, func, &mut scopes);
        if let Some(body) = func.child_by_field_name("body") {
            walk_lexical(parsed, body, boundary_fn, &mut scopes, &mut self.findings);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        sort_and_dedup(&mut self.findings);
        out.extend(self.findings);
    }
}

fn check_lossy_casts(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
