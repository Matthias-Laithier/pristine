use std::collections::HashMap;

use super::*;
use crate::syntax::parsing::{lazy_keyword_positions, module_statements, normalized_script_bytes, parser_bytes};

const STATEMENT_AWARE: &str = concat!(
    "def fail(lazy, err):\n",
    "    raise lazy from err\n",
    "x = 1; lazy import json\n",
    "# lazy import ignored\n",
    "text = 'lazy from ignored'\n",
    "if ready: lazy import not_rewritten\n",
);

const LAZY_IMPORTS: &str = concat!(
    "lazy import json as data\n",
    "lazy from pathlib import Path as InputPath\n",
    "literal = \"\"\"lazy import os\n",
    "lazy from os import path\"\"\"\n",
);

#[test]
fn native_lazy_imports_preserve_offsets_and_literals() {
    let parsed = parse(Language::Python, LAZY_IMPORTS);
    assert!(!parsed.root().has_error());
    assert_eq!(parsed.text, LAZY_IMPORTS);
    let statements = parsed.nodes_of(crate::syntax::python_calls::IMPORT_KINDS);
    assert_eq!(statements.len(), 2);
    assert_eq!(statements[0].kind(), "import_statement");
    assert_eq!(statements[1].kind(), "import_from_statement");
    assert_eq!(statements[0].start_position().column, 5);
    assert_eq!(statements[1].start_position().column, 5);
    let literal = first(&module_statements(parsed.root()), "assignment");
    assert_eq!(
        parsed.node_text(literal),
        "literal = \"\"\"lazy import os\nlazy from os import path\"\"\""
    );
    assert!(parsed.comments().is_empty());
}

#[test]
fn lazy_blanking_is_statement_aware() {
    let statement_offset = STATEMENT_AWARE.find("; lazy").expect("fixture keeps the statement") + 2;
    assert_eq!(lazy_keyword_positions(STATEMENT_AWARE), vec![statement_offset]);
    let content = parser_bytes(STATEMENT_AWARE, Language::Python, None);
    assert_eq!(content.len(), STATEMENT_AWARE.len());
    assert!(String::from_utf8_lossy(&content).contains("raise lazy from err"));
    assert!(String::from_utf8_lossy(&content).contains("'lazy from ignored'"));
    assert!(String::from_utf8_lossy(&content).contains("if ready: lazy import"));

    let valid = "def fail(lazy, err):\n    raise lazy from err\nx = 1; lazy import json\n";
    let parsed = parse(Language::Python, valid);
    assert!(!parsed.root().has_error());
    assert_eq!(
        crate::syntax::python_calls::import_bindings(&parsed),
        HashMap::from([("json".to_string(), "json".to_string())])
    );
}

#[test]
fn lazy_blanking_handles_unicode_and_invalid_strings_without_panicking() {
    let source = "name = 'é'\nlazy\tfrom os import path\n";
    let position = source.find("lazy").expect("fixture keeps the keyword");
    assert_eq!(lazy_keyword_positions(source), vec![position]);
    let normalized = parser_bytes(source, Language::Python, None);
    assert_eq!(normalized.len(), source.len());
    assert_eq!(&normalized[position..position + 4], b"    ");

    let invalid = "lazy import os\nvalue = 'unterminated\nlazy from os import path\n";
    assert!(lazy_keyword_positions(invalid).is_empty());
    assert_eq!(
        parser_bytes(invalid, Language::Python, None).as_ref(),
        invalid.as_bytes()
    );

    for invalid in [
        "if True:\n        lazy import os\n    lazy from os import path\n",
        "if True:\n\tlazy import os\n        lazy from os import path\n",
        "values = (\n    lazy import os\n",
    ] {
        assert!(lazy_keyword_positions(invalid).is_empty());
        assert_eq!(
            parser_bytes(invalid, Language::Python, None).as_ref(),
            invalid.as_bytes()
        );
    }
}

#[test]
fn script_normalization_is_byte_length_preserving() {
    let source = "export type * from \"./other\";\nexport type * as NS from \"./ns\";\n";
    let normalized = normalized_script_bytes(source, Language::TypeScript).expect("typescript normalizes");
    assert_eq!(normalized.len(), source.len());
    assert_eq!(
        String::from_utf8(normalized).expect("ascii stays utf8"),
        source.replace("type", "    ")
    );
    assert!(normalized_script_bytes(source, Language::JavaScript).is_none());
    assert!(normalized_script_bytes("export const x = 1;", Language::TypeScript).is_none());
}

#[test]
fn typeof_import_and_jsx_entities_parse_through_compatibility_retry() {
    let typeof_source = concat!(
        "import { vi } from \"vitest\";\n",
        "vi.mock(\"react\", async (importOriginal) => ({",
        " ...(await importOriginal<typeof import(\"react\")>()) }));\n",
    );
    let normalized = normalized_script_bytes(typeof_source, Language::Tsx).expect("tsx normalizes");
    assert_eq!(normalized.len(), typeof_source.len());
    assert!(String::from_utf8_lossy(&normalized).contains("typeof _"));
    let parsed = parse(Language::Tsx, typeof_source);
    assert!(!parsed.root().has_error());
    assert_eq!(parsed.text, typeof_source);

    let jsx_source = "export function Nav() { return <a href=\"/admin?tab=runs&workflow=sync\">Sync</a>; }\n";
    let normalized = normalized_script_bytes(jsx_source, Language::Tsx).expect("tsx normalizes");
    assert_eq!(normalized.len(), jsx_source.len());
    assert!(String::from_utf8_lossy(&normalized).contains("_workflow=sync"));
    let parsed = parse(Language::Tsx, jsx_source);
    assert!(!parsed.root().has_error());
    assert!(parsed.text.contains("&workflow=sync"));
}

#[test]
fn jsx_entity_normalization_matches_iterative_python_behavior() {
    let cases = [
        ("const x = <div title=\"Tom & Jerry\" />;", None),
        (
            "const x = <div title=\"&foo bar\" />;",
            Some("const x = <div title=\"_foo bar\" />;"),
        ),
        ("const x = <div title=\"&foo; bar\" />;", None),
        (
            "const x = <div title=\"A &one B &two C\" />;",
            Some("const x = <div title=\"A _one B _two C\" />;"),
        ),
        (
            "const x = <div title=\"A &one; B &two C\" />;",
            Some("const x = <div title=\"A &one; B _two C\" />;"),
        ),
        (
            "const x = <div title=\"A &one B &two; C\" />;",
            Some("const x = <div title=\"A _one B &two; C\" />;"),
        ),
        (
            "const x = <div title=\"A &1 B &two C\" />;",
            Some("const x = <div title=\"A &1 B _two C\" />;"),
        ),
    ];
    for (source, expected) in cases {
        assert_normalized(source, expected);
    }
}

fn assert_normalized(source: &str, expected: Option<&str>) {
    let actual = normalized_script_bytes(source, Language::Tsx).map(|bytes| String::from_utf8(bytes).expect("ascii"));
    assert_eq!(actual.as_deref(), expected, "source: {source}");
    if let Some(value) = &actual {
        assert_eq!(value.len(), source.len());
    }
}
