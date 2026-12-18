use super::parsing::{Case, Expected, assert_cases, assert_check, assert_findings, python};
use crate::checks::core::readability_basic::comments;
use crate::syntax::Language;

const COMMENT_SOURCE: &str = "#!/usr/bin/env python3\nimport os  # noqa: F401\n\ndef total(lines):\n    \"\"\"Sum the lines.\"\"\"\n    # add them up\n    return sum(lines)  # type: ignore[arg-type]\n";
const JSDOC_SOURCE: &str = "/** @type {import('next').NextConfig} */\nconst config = {};\n/**\n * @param {string} name\n * @returns {string}\n */\nconst greet = (name) => name;\n/** @param {string} name the user name */\nconst shout = (name) => name;\n";
const RUST_COMMENTS: &str = "#!/usr/bin/env rust-script\n#![forbid(unsafe_code)]\n//! Module documentation.\n/// Sums the lines.\nfn total() {\n    // add them up\n    /* block comment */\n    /** Block documentation. */\n    /*! Inner documentation. */\n    let value = 1;\n}\n";
const RUST_SAFETY: &str = "// SAFETY: the pointer is valid for reads\n// rustfmt:skip\n#![forbid(unsafe_code)]\n/// SAFETY: documentation is still documentation\nfn total() {}\n";
const FRAMEWORK_DOCSTRINGS: &str = concat!(
    "@mcp.tool(annotations=READ_ONLY)\ndef find_overdue_invoices(customer_identifier):\n",
    "    \"\"\"List a customer's unpaid invoices past their due date.\"\"\"\n",
    "    return list_overdue_invoices(customer_identifier)\n\n@router.get(\"/invoices\", description=\"Every invoice.\")\n",
    "def list_invoices():\n    \"\"\"Every invoice.\"\"\"\n    return []\n\n@cache\ndef invoice_total(invoice):\n",
    "    \"\"\"Sum the lines.\"\"\"\n    return sum(invoice.lines)\n"
);
const CASES: &[Case] = &[
    (
        "values.py",
        Language::Python,
        COMMENT_SOURCE,
        &[(5, "error"), (6, "error")],
    ),
    (
        "total.ts",
        Language::TypeScript,
        "/** Sums the lines. */\nfunction total() {}\n",
        &[(1, "error")],
    ),
    (
        "values.rs",
        Language::Rust,
        RUST_COMMENTS,
        &[
            (3, "error"),
            (4, "error"),
            (6, "error"),
            (7, "error"),
            (8, "error"),
            (9, "error"),
        ],
    ),
    ("values.rs", Language::Rust, RUST_SAFETY, &[(2, "error"), (4, "error")]),
    (
        "values.py",
        Language::Python,
        "def total(lines):\n    return sum(lines)  # the content type: always a list\n",
        &[(2, "error")],
    ),
    (
        "source.ts",
        Language::TypeScript,
        "// go:build linux\n// nolint\n// swiftlint:disable all\n// rustfmt:skip\nconst value = 1;\n",
        &[(1, "error"), (2, "error"), (3, "error"), (4, "error")],
    ),
    (
        "total.ts",
        Language::TypeScript,
        "function total(): string {\n    \"lines\";\n    return \"lines\";\n}\n",
        &[],
    ),
    (
        "values.py",
        Language::Python,
        FRAMEWORK_DOCSTRINGS,
        &[(8, "error"), (13, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "def total():\n    \"\"\"Sum the lines.\"\"\"\n    value = \"later\"\n    \"A later standalone string.\"\n",
        &[(2, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "\"\"\"Generate the OpenAPI schema.\"\"\"\nimport argparse\n\nparser = argparse.ArgumentParser(description=__doc__)\n",
        &[],
    ),
    (
        "values.py",
        Language::Python,
        "\"\"\"Generate the OpenAPI schema.\"\"\"\nimport argparse\n\nparser = argparse.ArgumentParser(description=main.__doc__)\n",
        &[(1, "error")],
    ),
    (
        "values.py",
        Language::Python,
        "\"\"\"Build the payload model.\"\"\"\nmodel = create_model(\"Payload\", __doc__=\"Payload.\")\n",
        &[(1, "error")],
    ),
    ("config.mjs", Language::JavaScript, JSDOC_SOURCE, &[(8, "error")]),
    (
        "config.ts",
        Language::TypeScript,
        JSDOC_SOURCE,
        &[(1, "error"), (3, "error"), (8, "error")],
    ),
];

fn metadata(newline: &str) -> String {
    [
        "# explain the script",
        "# /// script",
        "# requires-python = \">=3.11\"",
        "# dependencies = [\"playwright>=1.47\"]",
        "# ///",
        "import playwright",
        "# explain the import",
    ]
    .join(newline)
}

#[test]
fn comments_match_the_contract() {
    assert_cases(&comments::CHECK, CASES);
}

#[test]
fn guidance_forbids_blind_deletion_and_blocks_noqa_prose() {
    let source = "def compute(x: int) -> int:\n    \"\"\"Explain the invariant.\"\"\"\n    # subtle rounding step\n    y = x + 1  # noqa: explain why we add one\n    return y  # noqa: F401\n";
    let findings = (comments::CHECK.run)(&python(source));
    assert_findings(
        &findings,
        comments::CHECK.check_id,
        &[(2, "error"), (3, "error"), (4, "error")],
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("do NOT just delete it")),
        "guidance is present"
    );
}

#[test]
fn complete_script_metadata_is_allowed_and_surrounding_comments_are_errors() {
    for newline in ["\n", "\r\n"] {
        let source = metadata(newline);
        assert_check(&python(&source), &comments::CHECK, &[(1, "error"), (7, "error")]);
    }
}

#[test]
fn incomplete_or_non_script_metadata_stays_an_error() {
    let cases: [(&str, Expected); 3] = [
        (
            "# /// script\n# dependencies = [\"playwright>=1.47\"]\nimport playwright\n",
            &[(1, "error"), (2, "error")],
        ),
        (
            "# /// tool\n# dependencies = [\"playwright>=1.47\"]\n# ///\nimport playwright\n",
            &[(1, "error"), (2, "error"), (3, "error")],
        ),
        (
            "# /// script metadata\n# ///\nimport playwright\n",
            &[(1, "error"), (2, "error")],
        ),
    ];
    for (source, expected) in cases {
        assert_check(&python(source), &comments::CHECK, expected);
    }
}

#[test]
fn script_metadata_blocks_after_code_are_allowed() {
    let source = concat!(
        "# /// script\n# dependencies = [\"playwright>=1.47\"]\n# ///\nimport playwright\n",
        "# /// script\n# dependencies = [\"pytest>=8\"]\n# ///\nimport pytest\n",
    );
    assert_check(&python(source), &comments::CHECK, &[]);
}
