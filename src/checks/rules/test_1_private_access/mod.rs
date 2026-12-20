use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, line_of};
use regex::Regex;
use rustc_hash::FxHashSet;
use std::sync::LazyLock;
use tree_sitter::Node;
mod rust;
mod rust_macros;
#[cfg(test)]
mod rust_tests;
mod script;
#[cfg(test)]
mod tests;
const CHECK_ID: &str = "TEST-1";
const OWN_RECEIVERS: &[&str] = &["self", "cls", "super()"];
const EFFECTIVELY_PUBLIC: &[&str] = &["_meta", "_asdict", "_replace", "_fields", "_make", "_field_defaults"];
const PUBLIC_MODULE_PRIVATES: &[&str] = &["sys._getframe", "os._exit"];
const MESSAGE: &str = "test reaches into private attribute '{}'; assert on the public outcome instead: return values, persisted state, emitted events, or calls to fakes";
type RustAccess = (usize, usize, String);
static PATCH_CALLEES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\A(?:\w+\.)*(?:patch(?:\.object|\.multiple|\.dict)?|setattr|delattr|spy)\z").ok());
pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Private State in Tests",
        summary: "Python test modules (test paths that define test functions or classes, and conftest.py) reading or writing a single-underscore private attribute of an object other than self or cls. Mock and monkeypatch targets, mock* and fake* variables, and framework \
privates such as _meta, _asdict, _replace, _fields, sys._getframe, and os._exit are exempt. JS/TS/TSX .test/.spec callbacks also check single-underscore members, exempting this, mock/fake receivers, framework privates and Jest/Vitest spyOn targets. Rust test contexts check underscore-prefixed fields and methods on values and std::mem::transmute, while allowing ordinary module-private helper calls.",
        languages: CheckLanguages::All,
        run: check_private_access_in_tests,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

struct NonRustPrivateVisitor;

impl<'a> FileVisitor<'a> for NonRustPrivateVisitor {
    fn visit(&mut self, _parsed: &'a ParsedFile, _node: Node<'a>) {}

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let accesses = if parsed.language == Language::Python && is_python_test_module(parsed) {
            python_accesses(parsed)
        } else if parsed.language.is_script() {
            script::accesses(parsed)
        } else {
            Vec::new()
        };
        out.extend(findings(parsed, accesses));
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => rust::RUST_KINDS,
        Language::Python => &["module"],
        lang if lang.is_script() => &["program"],
        _ => &[],
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return rust::start_rust(parsed);
    }
    (parsed.is_test && parsed.text.contains('_') && parsed.text.contains('.'))
        .then(|| Box::new(NonRustPrivateVisitor) as Box<dyn FileVisitor<'a> + 'a>)
}

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::test_file(
    "tests/orders_test.rs",
    "#[test]\nfn reads_private(obj: &Object) {\n    assert_eq!(obj._internal, 1);\n}\n",
));
fn is_private_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('_') else {
        return false;
    };
    let mut chars = rest.chars();
    chars.next().is_some_and(|character| character.is_ascii_alphanumeric())
        && chars.all(|character| character == '_' || character.is_alphanumeric())
        && !rest.ends_with('_')
}
fn rust_private_name(name: &str) -> bool {
    let rest = name.trim_start_matches('_');
    rest.len() < name.len()
        && rest
            .chars()
            .next()
            .is_some_and(|character| character.is_ascii_alphanumeric())
        && rest
            .chars()
            .all(|character| character == '_' || character.is_alphanumeric())
        && !rest.ends_with('_')
        && !EFFECTIVELY_PUBLIC.contains(&name)
}
fn is_private(parsed: &ParsedFile, node: Node<'_>, kind: &str, field: &str) -> bool {
    node.kind() == kind
        && node
            .child_by_field_name(field)
            .is_some_and(|name| is_private_name(parsed.node_text(name)))
}
fn starts_with_mock_or_fake(text: &str) -> bool {
    text.get(..4)
        .is_some_and(|prefix| ["mock", "fake"].iter().any(|name| prefix.eq_ignore_ascii_case(name)))
}
fn is_patched(parsed: &ParsedFile, access: Node<'_>) -> bool {
    ancestors(access)
        .into_iter()
        .find(|holder| holder.kind() == "call")
        .is_some_and(|holder| {
            PATCH_CALLEES
                .as_ref()
                .is_some_and(|pattern| pattern.is_match(&callee_of(&parsed.text, holder)))
        })
}
fn own_members(parsed: &ParsedFile) -> FxHashSet<String> {
    let functions = parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter_map(|node| parsed.text_of(node.child_by_field_name("name")));
    let attributes = parsed
        .nodes_of(&["attribute"])
        .into_iter()
        .filter(|node| {
            node.child_by_field_name("object")
                .is_some_and(|receiver| OWN_RECEIVERS.contains(&parsed.node_text(receiver)))
        })
        .filter_map(|node| parsed.text_of(node.child_by_field_name("attribute")));
    functions.chain(attributes).map(str::to_string).collect()
}
fn name_exempt(parsed: &ParsedFile, access: Node<'_>, receiver: Node<'_>, exempt: &FxHashSet<String>) -> bool {
    let name = parsed.text_of(access.child_by_field_name("attribute")).unwrap_or("");
    let receiver = parsed.node_text(receiver);
    exempt.contains(name)
        || EFFECTIVELY_PUBLIC.contains(&name)
        || PUBLIC_MODULE_PRIVATES
            .iter()
            .any(|full| full.strip_prefix(receiver).and_then(|rest| rest.strip_prefix('.')) == Some(name))
}
fn python_exempt(parsed: &ParsedFile, access: Node<'_>, receiver: Node<'_>, exempt: &FxHashSet<String>) -> bool {
    let node = receiver
        .child_by_field_name("attribute")
        .filter(|_| receiver.kind() == "attribute")
        .unwrap_or(receiver);
    let text = parsed.node_text(node).trim_start_matches('*');
    OWN_RECEIVERS.contains(&text)
        || starts_with_mock_or_fake(text)
        || receiver
            .child_by_field_name("object")
            .filter(|_| is_private(parsed, receiver, "attribute", "attribute"))
            .is_some_and(|inner| !python_exempt(parsed, receiver, inner, exempt))
        || name_exempt(parsed, access, receiver, exempt)
        || is_patched(parsed, access)
}
fn python_accesses(parsed: &ParsedFile) -> Vec<Node<'_>> {
    let accesses: Vec<Node<'_>> = parsed
        .nodes_of(&["attribute"])
        .into_iter()
        .filter(|node| is_private(parsed, *node, "attribute", "attribute"))
        .collect();
    if accesses.is_empty() {
        return Vec::new();
    }
    let exempt = own_members(parsed);
    accesses
        .into_iter()
        .filter(|node| {
            node.child_by_field_name("object")
                .is_some_and(|receiver| !python_exempt(parsed, *node, receiver, &exempt))
        })
        .collect()
}
pub fn check_private_access_in_tests(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn findings(parsed: &ParsedFile, accesses: Vec<Node<'_>>) -> Vec<Finding> {
    accesses
        .into_iter()
        .map(|node| {
            Finding::code(
                parsed.path.clone(),
                line_of(node),
                CHECK_ID,
                Severity::Warning,
                MESSAGE.replace("{}", parsed.node_text(node).trim_start_matches('*')),
            )
        })
        .collect()
}
