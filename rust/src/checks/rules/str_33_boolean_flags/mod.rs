mod abi;
#[cfg(test)]
mod tests;

use tree_sitter::Node;

use crate::checks::core::rust_quality::{is_exempt_rust_file, is_in_test, sort_and_dedup};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Limit, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use abi::is_externally_constrained_fn;

const CHECK_ID: &str = "STR-33";
const BOOL_LIMIT: Limit = Limit::new(2, 3);
const EXEMPT_CALLEES: &[&str] = &["compare_exchange", "compare_exchange_weak"];

const FLAG_KINDS: &[&str] = &["function_item", "function_signature_item", "call_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Boolean API Parameters and Positional Flags",
        summary: concat!(
            "Rust functions taking 3+ `bool` parameters (warning at 3, error at 4+; trait impls, `extern` functions/blocks, ",
            "and `pyfunction`/`pymethods`/`wasm_bindgen`/`no_mangle`/`napi` ABI items exempt) and function/method calls ",
            "passing 2+ adjacent or 3+ total positional `true`/`false` literals (warning, error at 4+; ",
            "`AtomicBool::compare_exchange*`, tuple-struct/enum constructors, and test scopes exempt)."
        ),
        languages: CheckLanguages::RustOnly,
        run: check_boolean_flags,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/flags.rs",
    "fn sync(path: &str, dry_run: bool, force: bool, verbose: bool) {\n    let _ = (path, dry_run, force, verbose);\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_rust() { FLAG_KINDS } else { &[] }
}

struct BooleanFlagsVisitor(Vec<Finding>);

impl<'a> FileVisitor<'a> for BooleanFlagsVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if is_in_test(parsed, node) {
            return;
        }
        let hit = if node.kind() == "call_expression" {
            call_finding(parsed, node)
        } else if !is_externally_constrained_fn(parsed, node) {
            param_finding(parsed, node)
        } else {
            None
        };
        if let Some(found) = hit {
            self.0.push(found);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        sort_and_dedup(&mut self.0);
        out.extend(self.0);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    (!is_exempt_rust_file(parsed)).then(|| Box::new(BooleanFlagsVisitor(Vec::new())) as _)
}

fn check_boolean_flags(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn param_finding(parsed: &ParsedFile, func: Node<'_>) -> Option<Finding> {
    let params = func.child_by_field_name("parameters")?;
    let count = named_children(params)
        .into_iter()
        .filter(|param| {
            param.kind() == "parameter"
                && param
                    .child_by_field_name("type")
                    .is_some_and(|ty| parsed.node_text(ty).trim() == "bool")
        })
        .count();
    let severity = BOOL_LIMIT.severity_for(count)?;
    let name = func
        .child_by_field_name("name")
        .map(|node| parsed.node_text(node))
        .unwrap_or("<anonymous>");
    let message = format!(
        "function '{name}' takes {count} `bool` parameters; replace boolean flag combinations with an enum or typed options struct"
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(func),
        CHECK_ID,
        severity,
        message,
    ))
}

fn call_finding(parsed: &ParsedFile, call: Node<'_>) -> Option<Finding> {
    let callee = lowercase_callee_name(parsed, call)?;
    if EXEMPT_CALLEES.contains(&callee) {
        return None;
    }
    let arguments = call.child_by_field_name("arguments")?;
    let args = named_children(arguments);
    let (total_bools, has_adjacent_bools) = count_bool_literals(&args);
    let severity = BOOL_LIMIT
        .severity_for(total_bools)
        .or_else(|| has_adjacent_bools.then_some(Severity::Warning))?;
    let message = format!(
        "call to '{callee}' passes {total_bools} positional boolean literals; use an enum or named options struct so the call site is self-documenting"
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(call),
        CHECK_ID,
        severity,
        message,
    ))
}

fn count_bool_literals(args: &[Node<'_>]) -> (usize, bool) {
    let total = args.iter().filter(|arg| arg.kind() == "boolean_literal").count();
    let adjacent = args
        .windows(2)
        .any(|pair| pair[0].kind() == "boolean_literal" && pair[1].kind() == "boolean_literal");
    (total, adjacent)
}

fn lowercase_callee_name<'a>(parsed: &'a ParsedFile, call: Node<'a>) -> Option<&'a str> {
    let mut function = call.child_by_field_name("function")?;
    while function.kind() == "generic_function" {
        function = function.child_by_field_name("function")?;
    }
    let name = match function.kind() {
        "field_expression" => parsed.node_text(function.child_by_field_name("field")?),
        "identifier" => parsed.node_text(function),
        "scoped_identifier" => parsed.node_text(function).rsplit("::").next()?,
        _ => return None,
    };
    let first = name.chars().next()?;
    (first.is_ascii_lowercase() || first == '_').then_some(name)
}
