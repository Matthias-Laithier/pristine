use memchr::memmem;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::{Language, ParsedFile, is_in_rust_test_scope, kind_name, line_of, named_children};

mod assertions;
mod raising;
mod script;
mod script_visitor;
#[cfg(test)]
mod tests;

use assertions::FIX;

pub const PAIR_SIZE: usize = 2;
pub const CHECK_ID: &str = "TEST-4";

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Tautological Assertions",
        summary: "Python test functions asserting == between two identical literals, or is between two identical names or singletons (True, False, None, ...). Assertions inside pytest.raises blocks, or assertRaises blocks of unittest TestCase \
classes, are exempt. JS/TS/TSX .test/.spec callbacks check Jest/Vitest expect.toBe/toEqual and node:assert equal/strictEqual with identical literals or the same identifier; repeated effectful expressions are not reported. \
Rust test scopes check assert!(true), debug_assert!(true), assert_eq!(x, x), and debug_assert_eq!(x, x).",
        languages: CheckLanguages::All,
        run: check_dependent_oracles,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "#[test]\nfn tautology() {\n    assert!(true);\n}\n",
));

fn to_finding(parsed: &ParsedFile, node: Node<'_>, problem: String) -> Finding {
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Error,
        format!("{problem}, so it cannot fail; {FIX}"),
    )
}

struct RustTautologyVisitor {
    findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for RustTautologyVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if let Some(problem) = rust_tautology(parsed, node)
            && is_in_rust_test_scope(parsed, node)
        {
            self.findings.push(to_finding(parsed, node, problem));
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.findings);
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["macro_invocation"],
        Language::Python => &["function_definition", "class_definition", "assert_statement", "call"],
        lang if lang.is_script() => &["call_expression", "property_identifier"],
        _ => &[],
    }
}

fn start_rust<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let bytes = parsed.bytes();
    let may_test =
        parsed.is_test || memmem::find(bytes, b"test").is_some() || memmem::find(bytes, b"quickcheck").is_some();
    (may_test && memmem::find(bytes, b"assert").is_some())
        .then(|| Box::new(RustTautologyVisitor { findings: Vec::new() }) as Box<dyn FileVisitor<'a> + 'a>)
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    match parsed.language {
        Language::Rust => start_rust(parsed),
        Language::Python if parsed.is_test && memmem::find(parsed.bytes(), b"assert").is_some() => {
            Some(raising::start_python(parsed))
        }
        language if language.is_script() => script_visitor::start_script(parsed),
        _ => None,
    }
}

pub fn check_dependent_oracles(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn macro_arguments<'a>(parsed: &'a ParsedFile, invocation: Node<'_>) -> Option<Vec<&'a str>> {
    let tree = named_children(invocation)
        .into_iter()
        .find(|node| kind_name(Language::Rust, node.kind_id()) == "token_tree")?;
    let mut start = tree.start_byte() + 1;
    let mut arguments = Vec::new();
    let mut cursor = tree.walk();
    for child in tree.children(&mut cursor) {
        if kind_name(Language::Rust, child.kind_id()) == "," {
            arguments.push(parsed.text.get(start..child.start_byte())?.trim());
            start = child.end_byte();
        }
    }
    arguments.push(parsed.text.get(start..tree.end_byte().checked_sub(1)?)?.trim());
    Some(arguments)
}

fn rust_tautology(parsed: &ParsedFile, invocation: Node<'_>) -> Option<String> {
    let macro_name = parsed.text_of(child_by_field_id(invocation, field_ids(Language::Rust).macro_field))?;
    let name = macro_name.rsplit("::").next().unwrap_or(macro_name);
    if !matches!(name, "assert" | "debug_assert" | "assert_eq" | "debug_assert_eq") {
        return None;
    }
    let arguments = macro_arguments(parsed, invocation)?;
    if matches!(name, "assert" | "debug_assert") {
        return (arguments.first() == Some(&"true"))
            .then(|| "assertion condition is always truthy literal 'true'".to_string());
    }
    let same = arguments.len() >= PAIR_SIZE
        && matches!((arguments.first(), arguments.get(1)), (Some(left), Some(right)) if !left.is_empty() && left == right);
    same.then(|| format!("both sides of the assertion are the same expression '{}'", arguments[0]))
}
