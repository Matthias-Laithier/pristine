use tree_sitter::Node;

use super::warning;
use crate::reports::findings::Finding;
use crate::syntax::calls::{compact_str, has_unknown_argument};
use crate::syntax::fields::{child_by_field_id, field_ids};
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments, qualified_callee};
use crate::syntax::python_tests::is_python_test_module;
use crate::syntax::{Language, ParsedFile, named_children};

const MOCK_FIX: &str = "pass spec=RealClass, spec_set=RealClass, or wraps= (never spec=object/dict) so attribute mismatches fail fast, or use a small fake";
const PATCH_FIX: &str = "pass autospec=True, spec=RealClass, wraps=, or a concrete replacement";
const MOCK_CONSTRUCTORS: &[&str] = &[
    "unittest.mock.Mock",
    "unittest.mock.MagicMock",
    "unittest.mock.AsyncMock",
    "mock.Mock",
    "mock.MagicMock",
    "mock.AsyncMock",
];
const INVALID_SPEC_NAMES: &[&str] = &["object", "dict", "Any", "type", "list", "set", "tuple"];
const PATCH_POSITIONS: &[(&str, usize)] = &[
    ("unittest.mock.patch", 2),
    ("mock.patch", 2),
    ("mocker.patch", 2),
    ("unittest.mock.patch.object", 3),
    ("mock.patch.object", 3),
    ("mocker.patch.object", 3),
];
const FALLBACK_PATCH_POSITIONS: &[(&str, usize)] = &[("mocker.patch", 2), ("mocker.patch.object", 3)];
const SPEC_NAMES: &[&str] = &["spec", "spec_set"];

fn is_valid_spec(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if matches!(parsed.kind_of(node), "none" | "false" | "dictionary" | "list") {
        return false;
    }
    let last = parsed.node_text(node).rsplit('.').next().unwrap_or("");
    !INVALID_SPEC_NAMES.contains(&last)
}

fn spec_or_wraps(parsed: &ParsedFile, name: &str, value: Node<'_>) -> bool {
    match SPEC_NAMES.contains(&name) {
        true => is_valid_spec(parsed, value),
        false => name == "wraps" && parsed.kind_of(value) != "none",
    }
}

fn patch_spec(parsed: &ParsedFile, name: &str, value: Node<'_>) -> bool {
    if SPEC_NAMES.contains(&name) || name == "autospec" {
        return is_valid_spec(parsed, value);
    }
    matches!(name, "wraps" | "new" | "new_callable") && parsed.kind_of(value) != "none"
}

fn has_mock_spec(parsed: &ParsedFile, arguments: &[Node<'_>]) -> bool {
    has_unknown_argument(arguments)
        || keyword_values(&parsed.text, arguments)
            .iter()
            .any(|(name, value)| spec_or_wraps(parsed, name, *value))
}

fn has_patch_spec(parsed: &ParsedFile, arguments: &[Node<'_>], replacement_position: usize) -> bool {
    let replaced = positional_arguments(arguments).len() >= replacement_position;
    has_unknown_argument(arguments)
        || replaced
        || keyword_values(&parsed.text, arguments)
            .iter()
            .any(|(name, value)| patch_spec(parsed, name, *value))
}

fn lookup_position(name: &str, table: &[(&str, usize)]) -> Option<usize> {
    table
        .iter()
        .find(|(call, _)| *call == name)
        .map(|(_, position)| *position)
}

fn patch_position(qualified: Option<&str>, callee: &str) -> Option<usize> {
    qualified
        .and_then(|name| lookup_position(name, PATCH_POSITIONS))
        .or_else(|| lookup_position(callee, FALLBACK_PATCH_POSITIONS))
}

pub(super) fn python_discipline(parsed: &ParsedFile, calls: &[Node<'_>]) -> Vec<Finding> {
    if !is_python_test_module(parsed) {
        return Vec::new();
    }
    let bindings = import_bindings(parsed);
    let fields = field_ids(Language::Python);
    let mut findings = Vec::new();
    for &call in calls {
        let Some(function) = child_by_field_id(call, fields.function) else {
            continue;
        };
        let callee = compact_str(parsed.node_text(function));
        let qualified = qualified_callee(&callee, &bindings);
        let arguments = child_by_field_id(call, fields.arguments).map_or_else(Vec::new, named_children);
        let constructor = qualified
            .as_deref()
            .is_some_and(|name| MOCK_CONSTRUCTORS.contains(&name));
        if constructor && !has_mock_spec(parsed, &arguments) {
            findings.push(warning(parsed, call, format!("unspecced '{callee}()'; {MOCK_FIX}")));
            continue;
        }
        let Some(position) = patch_position(qualified.as_deref(), &callee) else {
            continue;
        };
        if !has_patch_spec(parsed, &arguments, position) {
            findings.push(warning(parsed, call, format!("unspecced '{callee}()'; {PATCH_FIX}")));
        }
    }
    findings
}
