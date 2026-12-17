//! TEST-1: private state reached from tests.
//!
//! Port of `pristine/checks/testing/private_access_in_tests.py`.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::script_scopes::{ScriptResolution, has_script_test_suffix, nodes_in_spans, script_tests};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::calls::callee_of;
use crate::syntax::python_scopes::ancestors;
use crate::syntax::python_tests::is_python_test_module;

const CHECK_ID: &str = "TEST-1";
const OWN_RECEIVERS: &[&str] = &["self", "cls", "super()"];
const EFFECTIVELY_PUBLIC: &[&str] = &["_meta", "_asdict", "_replace", "_fields", "_make", "_field_defaults"];
const PUBLIC_MODULE_PRIVATES: &[&str] = &["sys._getframe", "os._exit"];
const SPIES: &[&str] = &["vi.spyOn", "jest.spyOn", "vitest.vi.spyOn", "@jest/globals.jest.spyOn"];

static PATCH_CALLEES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\A(?:\w+\.)*(?:patch(?:\.object|\.multiple|\.dict)?|setattr|delattr|spy)\z")
        .expect("valid patch callee regex")
});

/// `PRIVATE_NAME = _[A-Za-z0-9]\w*(?<!_)` without lookbehind support.
fn is_private_name(name: &str) -> bool {
    let mut chars = name.chars();
    if chars.next() != Some('_') {
        return false;
    }
    if !chars.next().is_some_and(|second| second.is_ascii_alphanumeric()) {
        return false;
    }
    let mut last = None;
    for character in chars {
        if character != '_' && !character.is_alphanumeric() {
            return false;
        }
        last = Some(character);
    }
    last != Some('_')
}

fn is_private(parsed: &ParsedFile, node: Node<'_>, kind: &str, field: &str) -> bool {
    node.kind() == kind
        && node
            .child_by_field_name(field)
            .is_some_and(|name| is_private_name(parsed.node_text(name)))
}

fn starts_with_mock_or_fake(text: &str) -> bool {
    text.get(..4)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("mock") || prefix.eq_ignore_ascii_case("fake"))
}

fn own_members(parsed: &ParsedFile) -> FxHashSet<String> {
    let mut members: FxHashSet<String> = parsed
        .nodes_of(&["function_definition"])
        .into_iter()
        .filter_map(|node| node.child_by_field_name("name"))
        .map(|name| parsed.node_text(name).to_string())
        .collect();
    members.extend(
        parsed
            .nodes_of(&["attribute"])
            .into_iter()
            .filter(|node| {
                node.child_by_field_name("object")
                    .is_some_and(|receiver| OWN_RECEIVERS.contains(&parsed.node_text(receiver)))
            })
            .filter_map(|node| node.child_by_field_name("attribute"))
            .map(|name| parsed.node_text(name).to_string()),
    );
    members
}

fn is_python_exempt(
    parsed: &ParsedFile,
    access: Node<'_>,
    receiver: Node<'_>,
    exempt_names: &FxHashSet<String>,
) -> bool {
    let receiver_node = if receiver.kind() == "attribute" {
        receiver.child_by_field_name("attribute").unwrap_or(receiver)
    } else {
        receiver
    };
    let receiver_text = parsed.node_text(receiver_node).trim_start_matches('*');
    if OWN_RECEIVERS.contains(&receiver_text) || starts_with_mock_or_fake(receiver_text) {
        return true;
    }
    if let Some(inner) = receiver.child_by_field_name("object")
        && is_private(parsed, receiver, "attribute", "attribute")
        && !is_python_exempt(parsed, receiver, inner, exempt_names)
    {
        return true;
    }
    let name = access
        .child_by_field_name("attribute")
        .map(|name| parsed.node_text(name))
        .unwrap_or("");
    if exempt_names.contains(name) {
        return true;
    }
    let full_name = format!("{}.{name}", parsed.node_text(receiver));
    if PUBLIC_MODULE_PRIVATES.contains(&full_name.as_str()) {
        return true;
    }
    ancestors(access)
        .into_iter()
        .find(|holder| holder.kind() == "call")
        .is_some_and(|holder| PATCH_CALLEES.is_match(&callee_of(&parsed.text, holder)))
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
    let mut exempt_names = FxHashSet::default();
    exempt_names.extend(EFFECTIVELY_PUBLIC.iter().map(|name| (*name).to_string()));
    exempt_names.extend(own_members(parsed));
    accesses
        .into_iter()
        .filter(|node| {
            node.child_by_field_name("object")
                .is_some_and(|receiver| !is_python_exempt(parsed, *node, receiver, &exempt_names))
        })
        .collect()
}

fn is_script_exempt(parsed: &ParsedFile, resolution: &mut ScriptResolution, node: Node<'_>) -> bool {
    let Some(receiver) = node.child_by_field_name("object") else {
        return true;
    };
    let property = node
        .child_by_field_name("property")
        .map(|property| parsed.node_text(property))
        .unwrap_or("");
    if EFFECTIVELY_PUBLIC.contains(&property) {
        return true;
    }
    let mut head = receiver;
    while head.kind() == "member_expression" {
        let Some(inner) = head.child_by_field_name("object") else {
            break;
        };
        head = inner;
    }
    let head_text = parsed.node_text(head);
    if head_text == "this" || starts_with_mock_or_fake(head_text) {
        return true;
    }
    if is_private(parsed, receiver, "member_expression", "property") && !is_script_exempt(parsed, resolution, receiver)
    {
        return true;
    }
    let Some(call) = ancestors(node)
        .into_iter()
        .find(|holder| holder.kind() == "call_expression")
    else {
        return false;
    };
    let Some(arguments) = call.child_by_field_name("arguments") else {
        return false;
    };
    if arguments.named_child_count() == 0 || !SPIES.contains(&resolution.qualified(parsed, call).as_str()) {
        return false;
    }
    arguments
        .named_child(0)
        .is_some_and(|first| first.start_byte() <= node.start_byte() && node.end_byte() <= first.end_byte())
}

fn script_accesses<'a>(parsed: &'a ParsedFile) -> Vec<Node<'a>> {
    if !has_script_test_suffix(parsed.pure_path()) {
        return Vec::new();
    }
    let private_members: Vec<Node<'_>> = parsed
        .nodes_of(&["member_expression"])
        .into_iter()
        .filter(|node| is_private(parsed, *node, "member_expression", "property"))
        .collect();
    if private_members.is_empty() {
        return Vec::new();
    }
    let tests = script_tests(parsed);
    if tests.callbacks.is_empty() {
        return Vec::new();
    }
    let within = nodes_in_spans(&private_members, &tests.callbacks);
    let mut resolution = tests.resolution;
    within
        .into_iter()
        .filter(|node| !is_script_exempt(parsed, &mut resolution, *node))
        .collect()
}

pub fn check_private_access_in_tests(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.is_test || !parsed.text.contains('_') || !parsed.text.contains('.') {
        return Vec::new();
    }
    let accesses = if parsed.language == crate::syntax::Language::Python {
        if is_python_test_module(parsed) {
            python_accesses(parsed)
        } else {
            Vec::new()
        }
    } else if parsed.language.is_script() {
        script_accesses(parsed)
    } else {
        return Vec::new();
    };
    accesses
        .into_iter()
        .map(|node| {
            Finding::code(
                parsed.path.clone(),
                crate::syntax::line_of(node),
                CHECK_ID,
                Severity::Warning,
                format!(
                    "test reaches into private attribute '{}'; assert on the public outcome instead: \
                     return values, persisted state, emitted events, or calls to fakes",
                    parsed.node_text(node).trim_start_matches('*')
                ),
            )
        })
        .collect()
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Private State in Tests",
    summary: "Python test modules (test paths that define test functions or classes, and conftest.py) reading or writing a single-underscore private attribute of an object other than self or cls. Mock and monkeypatch targets, mock* and fake* variables, and framework privates such as _meta, _asdict, _replace, _fields, sys._getframe, and os._exit are exempt. JS/TS/TSX .test/.spec callbacks also check single-underscore members, exempting this, mock/fake receivers, framework privates and Jest/Vitest spyOn targets.",
    languages: CheckLanguages::All,
    run: check_private_access_in_tests,
};

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::syntax::Language;

    const PYTHON_SOURCE: &str = "import os\nimport sys\nfrom collections import namedtuple\n\n\nclass InMemoryLedger:\n    def __init__(self):\n        self._entries = []\n\n    def _record(self, entry):\n        self._entries.append(entry)\n\n\ndef test_charge_stops_after_max_retries(gateway, mocker, monkeypatch):\n    result = retry_charge(gateway, amount_in_cents=4200)\n    assert result._attempt_count == 5\n    result.gateway._session = None\n    assert billing._parse_amount(\"42\") == 42\n    assert result._state._retries == 5\n    ledger = InMemoryLedger()\n    ledger._record(\"charge\")\n    assert ledger._entries == [\"charge\"]\n    mocker.patch.object(result._client, \"send\")\n    monkeypatch.setattr(result, \"_client\", None)\n    mock_gateway._calls.clear()\n    fake_clock._now = 0\n    assert Invoice._meta.db_table == \"invoices\"\n    assert result._asdict() == {}\n    assert result.__dict__ == {}\n    assert result.__class__ is Charge\n    frame = sys._getframe()\n    assert result._status_ == \"failed\"\n    os._exit(0)\n";

    const SCRIPT_SOURCE: &str = "import { test as check, vi as clock } from \"vitest\";\nfunction helper() { return service._hidden; }\ncheck(\"state\", () => {\n  expect(service._state).toBe(\"ready\");\n  service.client._session = null;\n  expect(service._state._retries).toBe(2);\n  fakeStore._state = 1;\n  mock.client._session = null;\n  this._state = 1;\n  expect(Invoice._meta.table).toBe(\"invoice\");\n  clock.spyOn(service._client, \"send\");\n  expect(service.__state__).toBe(1);\n});\n";

    fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
        ParsedFile::parse(
            path.to_string(),
            language,
            source.to_string(),
            crate::files::path_roles::is_test_path(Path::new(path)),
        )
        .expect("parse fixture")
    }

    fn lines(findings: &[Finding]) -> Vec<usize> {
        findings.iter().map(|finding| finding.line).collect()
    }

    #[test]
    fn reports_python_private_attribute_access_in_tests() {
        let found = check_private_access_in_tests(&parse("tests/test_billing.py", Language::Python, PYTHON_SOURCE));
        assert_eq!(lines(&found), [16, 17, 18, 19]);
        assert!(found.iter().all(|finding| finding.severity == Severity::Warning));
        assert_eq!(
            found[0].message,
            "test reaches into private attribute 'result._attempt_count'; assert on the public outcome instead: return values, persisted state, emitted events, or calls to fakes"
        );
    }

    #[test]
    fn production_code_and_files_without_tests_are_exempt() {
        assert!(check_private_access_in_tests(&parse("billing/retry.py", Language::Python, PYTHON_SOURCE)).is_empty());
        let load_script = "def send_requests(client):\n    return client._session.post('/charge')\n";
        let conftest = check_private_access_in_tests(&parse("tests/conftest.py", Language::Python, load_script));
        assert_eq!(lines(&conftest), [2]);
        assert!(
            check_private_access_in_tests(&parse("benchmark/load_test.py", Language::Python, load_script)).is_empty()
        );
    }

    #[test]
    fn reports_script_private_state_in_test_callbacks() {
        for extension in ["test.ts", "spec.tsx"] {
            let found = check_private_access_in_tests(&parse(
                &format!("tests/orders.{extension}"),
                if extension.ends_with("tsx") {
                    Language::Tsx
                } else {
                    Language::TypeScript
                },
                SCRIPT_SOURCE,
            ));
            assert_eq!(lines(&found), [4, 5, 6], "{extension}");
        }
    }

    #[test]
    fn script_access_requires_test_path_and_resolved_callback() {
        let source = "import {test as check} from \"other\";\ncheck(\"state\", () => service._state);\nfunction helper() { return service._state; }\n";
        assert!(check_private_access_in_tests(&parse("tests/orders.test.ts", Language::TypeScript, source)).is_empty());
        assert!(
            check_private_access_in_tests(&parse(
                "orders.ts",
                Language::TypeScript,
                "test(\"state\", () => service._state);"
            ))
            .is_empty()
        );
    }
}
