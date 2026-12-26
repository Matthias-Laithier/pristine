use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::fields::child_by_field_id;
use crate::syntax::{Language, ParsedFile, line_of};
use std::num::NonZeroU16;
use tree_sitter::Node;

mod python;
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

struct ScriptPrivateVisitor<'a> {
    property_field: Option<NonZeroU16>,
    members: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for ScriptPrivateVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if child_by_field_id(node, self.property_field).is_some_and(|name| is_private_name(parsed.node_text(name))) {
            self.members.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(findings(
            parsed,
            script::filter_accesses(parsed, self.members, self.property_field),
        ));
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => rust::RUST_KINDS,
        Language::Python => python::PYTHON_KINDS,
        lang if lang.is_script() => script::SCRIPT_KINDS,
        _ => &[],
    }
}

fn skip_py_trivia(text: &str, mut next: usize) -> usize {
    let bytes = text.as_bytes();
    while let Some(ch) = text[next..].chars().next() {
        if ch.is_whitespace() || matches!(ch, '\\' | '\u{FEFF}') {
            next += ch.len_utf8();
            continue;
        }
        if ch != '#' {
            break;
        }
        next += memchr::memchr(b'\n', &bytes[next..]).map_or(bytes.len() - next, |i| i + 1);
    }
    next
}

fn has_dot_underscore_loose(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut pos = 0;
    while let Some(offset) = memchr::memchr(b'.', &bytes[pos..]) {
        let next = skip_py_trivia(text, pos + offset + 1);
        if matches!(bytes.get(next), Some(b'_' | b'/')) {
            return true;
        }
        pos += offset + 1;
    }
    false
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language == Language::Rust {
        return rust::start_rust(parsed);
    }
    if !parsed.is_test || !has_dot_underscore_loose(&parsed.text) {
        return None;
    }
    if parsed.language == Language::Python {
        return Some(python::start_python(parsed));
    }
    (parsed.language.is_script() && script::has_test_suffix(parsed)).then(|| {
        Box::new(ScriptPrivateVisitor {
            property_field: crate::syntax::fields::field_ids(parsed.language).property,
            members: Vec::new(),
        }) as Box<dyn FileVisitor<'a> + 'a>
    })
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

fn starts_with_mock_or_fake(text: &str) -> bool {
    text.get(..4)
        .is_some_and(|prefix| ["mock", "fake"].iter().any(|name| prefix.eq_ignore_ascii_case(name)))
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
