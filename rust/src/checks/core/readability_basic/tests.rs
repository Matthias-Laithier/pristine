use crate::checks::definitions::CheckLanguages;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

use super::{
    comments, dispatch_chains, empty_bodies, file_size, function_size, greppable_names, nested_components, nesting,
};

fn parse(path: &str, language: Language, source: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), false).expect("source parses")
}

fn python(source: &str) -> ParsedFile {
    parse("values.py", Language::Python, source)
}

fn assert_findings(findings: &[Finding], check_id: &str, expected: &[(usize, &str)]) {
    let actual: Vec<(usize, &str)> = findings
        .iter()
        .map(|finding| (finding.line, finding.severity.as_str()))
        .collect();
    assert_eq!(actual, expected, "check {check_id} findings");
    assert!(
        findings.iter().all(|finding| finding.check_id == check_id),
        "all findings carry {check_id}"
    );
}

fn python_function(statement_count: usize) -> String {
    let body: String = (0..statement_count - 1)
        .map(|index| format!("    total_{index} = {index}\n\n"))
        .collect();
    format!("def compute():\n{body}")
}

fn python_match_function() -> String {
    let cases: String = (0..24)
        .map(|index| format!("        case {index}:\n            return {index}\n"))
        .collect();
    format!("def label(value):\n    match value:\n{cases}        case _:\n            return 0\n")
}

// STR-1

#[test]
fn file_size_limits() {
    for (line_count, expected) in [
        (150usize, vec![]),
        (151, vec![]),
        (200, vec![]),
        (201, vec![(1usize, "error")]),
    ] {
        let source: String = (0..line_count)
            .map(|index| format!("value_{index} = {index}\n"))
            .collect();
        let parsed = python(&source);
        let findings = (file_size::CHECK.run)(&parsed);
        assert_findings(&findings, file_size::CHECK_ID, &expected);
        if line_count == 201 {
            let message = &findings[0].message;
            assert!(message.starts_with("file has 201 lines (hard limit 200);"), "{message}");
            assert!(message.contains("do NOT compress formatting"), "{message}");
        }
    }
}

#[test]
fn file_size_counts_blank_lines_and_the_unterminated_last_line() {
    for ending in ["", "\n"] {
        for (line_count, expected) in [(200usize, vec![]), (201, vec![(1usize, "error")])] {
            let source = format!("{}value = 1{ending}", "\n".repeat(line_count - 1));
            let parsed = python(&source);
            assert_findings(&(file_size::CHECK.run)(&parsed), file_size::CHECK_ID, &expected);
        }
    }
}

// STR-2

#[test]
fn function_size_limits_ignore_blank_lines() {
    for (line_count, expected) in [
        (30usize, vec![]),
        (31, vec![(1usize, "warning")]),
        (50, vec![(1usize, "warning")]),
        (51, vec![(1usize, "error")]),
    ] {
        let parsed = python(&python_function(line_count));
        assert_findings(&(function_size::CHECK.run)(&parsed), function_size::CHECK_ID, &expected);
    }
}

#[test]
fn typescript_methods_are_measured() {
    let body: String = (0..50)
        .map(|index| format!("    const total{index} = {index};\n"))
        .collect();
    let source = format!("class Invoice {{\n  total() {{\n{body}  }}\n}}\n");
    let parsed = parse("invoice.ts", Language::TypeScript, &source);
    assert_findings(
        &(function_size::CHECK.run)(&parsed),
        function_size::CHECK_ID,
        &[(2, "error")],
    );
}

#[test]
fn exhaustive_single_clause_match_is_not_exempt() {
    let parsed = python(&python_match_function());
    assert_findings(
        &(function_size::CHECK.run)(&parsed),
        function_size::CHECK_ID,
        &[(1, "error")],
    );
}

// STR-3

const TWO_LEVELS: &str =
    "def ship(orders):\n    for order in orders:\n        if order.paid:\n            send(order)\n";
const THREE_LEVELS: &str = "def ship(orders):\n    for order in orders:\n        if order.paid:\n            with lock(order):\n                send(order)\n";
const FOUR_LEVELS: &str = "def ship(orders):\n    for order in orders:\n        if order.paid:\n            with lock(order):\n                while order.pending:\n                    send(order)\n";
const ELSE_IF_CHAIN: &str = "function route(order) {\n  for (const line of order.lines) {\n    if (line.a) { send(line); }\n    else if (line.b) { hold(line); }\n    else if (line.c) { drop(line); }\n  }\n}\n";
const COMPREHENSION_LEVEL: &str = "def ship(batches):\n    for batch in batches:\n        if batch.ready:\n            send([order for order in batch.orders if order.paid])\n";

#[test]
fn nesting_limits() {
    for (source, expected) in [
        (TWO_LEVELS, vec![]),
        (THREE_LEVELS, vec![(4usize, "warning")]),
        (FOUR_LEVELS, vec![(5usize, "error")]),
    ] {
        let parsed = python(source);
        assert_findings(&(nesting::CHECK.run)(&parsed), nesting::CHECK_ID, &expected);
    }
}

#[test]
fn else_if_adds_no_level() {
    let parsed = parse("route.js", Language::JavaScript, ELSE_IF_CHAIN);
    assert_findings(&(nesting::CHECK.run)(&parsed), nesting::CHECK_ID, &[]);
}

#[test]
fn comprehension_adds_one_level() {
    let parsed = python(COMPREHENSION_LEVEL);
    assert_findings(&(nesting::CHECK.run)(&parsed), nesting::CHECK_ID, &[(4, "warning")]);
}

#[test]
fn function_bound_to_a_name_opens_its_own_scope() {
    let source = "export const useOrders = (orders) => {\n  useEffect(() => {\n    for (const order of orders) {\n      if (order.paid) { send(order); }\n    }\n  });\n};\n";
    let parsed = parse("use-orders.ts", Language::TypeScript, source);
    assert_findings(&(nesting::CHECK.run)(&parsed), nesting::CHECK_ID, &[(4, "warning")]);
}

#[test]
fn test_framework_callbacks_add_no_level() {
    let source = "describe(\"invoice\", () => {\n  it.each(cases)(\"sums %s\", (lines) => {\n    for (const line of lines) {\n      if (line.paid) {\n        expect(line).toBeTruthy();\n      }\n    }\n  });\n});\nregister(\"invoice\", () => {\n  for (const line of lines) {\n    if (line.paid) {\n      while (line.pending) { settle(line); }\n    }\n  }\n});\n";
    let parsed = parse("invoice.test.ts", Language::TypeScript, source);
    assert_findings(&(nesting::CHECK.run)(&parsed), nesting::CHECK_ID, &[(13, "error")]);
}

// STR-4

const COMMENT_SOURCE: &str = "#!/usr/bin/env python3\nimport os  # noqa: F401\n\ndef total(lines):\n    \"\"\"Sum the lines.\"\"\"\n    # add them up\n    return sum(lines)  # type: ignore[arg-type]\n";

#[test]
fn comments_and_docstrings_are_errors_and_directives_are_allowed() {
    let parsed = python(COMMENT_SOURCE);
    assert_findings(
        &(comments::CHECK.run)(&parsed),
        comments::CHECK_ID,
        &[(5, "error"), (6, "error")],
    );
}

#[test]
fn doc_comments_are_errors() {
    let parsed = parse(
        "total.ts",
        Language::TypeScript,
        "/** Sums the lines. */\nfunction total() {}\n",
    );
    assert_findings(&(comments::CHECK.run)(&parsed), comments::CHECK_ID, &[(1, "error")]);
}

#[test]
fn directives_count_only_at_the_start_of_a_comment() {
    let parsed = python("def total(lines):\n    return sum(lines)  # the content type: always a list\n");
    assert_findings(&(comments::CHECK.run)(&parsed), comments::CHECK_ID, &[(2, "error")]);
}

#[test]
fn removed_language_directives_are_comments_in_supported_sources() {
    let parsed = parse(
        "source.ts",
        Language::TypeScript,
        "// go:build linux\n// nolint\n// swiftlint:disable all\n// rustfmt:skip\nconst value = 1;\n",
    );
    assert_findings(
        &(comments::CHECK.run)(&parsed),
        comments::CHECK_ID,
        &[(1, "error"), (2, "error"), (3, "error"), (4, "error")],
    );
}

#[test]
fn python_string_shape_is_no_docstring_elsewhere() {
    let parsed = parse(
        "total.ts",
        Language::TypeScript,
        "function total(): string {\n    \"lines\";\n    return \"lines\";\n}\n",
    );
    assert_findings(&(comments::CHECK.run)(&parsed), comments::CHECK_ID, &[]);
}

#[test]
fn docstrings_a_framework_decorator_publishes_are_allowed() {
    let source = "@mcp.tool(annotations=READ_ONLY)\ndef find_overdue_invoices(customer_identifier):\n    \"\"\"List a customer's unpaid invoices past their due date.\"\"\"\n    return list_overdue_invoices(customer_identifier)\n\n@router.get(\"/invoices\", description=\"Every invoice.\")\ndef list_invoices():\n    \"\"\"Every invoice.\"\"\"\n    return []\n\n@cache\ndef invoice_total(invoice):\n    \"\"\"Sum the lines.\"\"\"\n    return sum(invoice.lines)\n";
    let parsed = python(source);
    assert_findings(
        &(comments::CHECK.run)(&parsed),
        comments::CHECK_ID,
        &[(8, "error"), (13, "error")],
    );
}

#[test]
fn only_the_first_string_in_a_scope_is_a_docstring() {
    let parsed = python(
        "def total():\n    \"\"\"Sum the lines.\"\"\"\n    value = \"later\"\n    \"A later standalone string.\"\n",
    );
    assert_findings(&(comments::CHECK.run)(&parsed), comments::CHECK_ID, &[(2, "error")]);
}

#[test]
fn module_docstring_the_module_reads_is_allowed() {
    let read = "\"\"\"Generate the OpenAPI schema.\"\"\"\nimport argparse\n\nparser = argparse.ArgumentParser(description=__doc__)\n";
    let unread = "\"\"\"Generate the OpenAPI schema.\"\"\"\nimport argparse\n\nparser = argparse.ArgumentParser(description=main.__doc__)\n";
    let named = "\"\"\"Build the payload model.\"\"\"\nmodel = create_model(\"Payload\", __doc__=\"Payload.\")\n";
    assert_findings(&(comments::CHECK.run)(&python(read)), comments::CHECK_ID, &[]);
    assert_findings(
        &(comments::CHECK.run)(&python(unread)),
        comments::CHECK_ID,
        &[(1, "error")],
    );
    assert_findings(
        &(comments::CHECK.run)(&python(named)),
        comments::CHECK_ID,
        &[(1, "error")],
    );
}

const JSDOC_SOURCE: &str = "/** @type {import('next').NextConfig} */\nconst config = {};\n/**\n * @param {string} name\n * @returns {string}\n */\nconst greet = (name) => name;\n/** @param {string} name the user name */\nconst shout = (name) => name;\n";

#[test]
fn jsdoc_of_only_type_tags_is_allowed_in_javascript() {
    let javascript = parse("config.mjs", Language::JavaScript, JSDOC_SOURCE);
    assert_findings(&(comments::CHECK.run)(&javascript), comments::CHECK_ID, &[(8, "error")]);
    let typescript = parse("config.ts", Language::TypeScript, JSDOC_SOURCE);
    assert_findings(
        &(comments::CHECK.run)(&typescript),
        comments::CHECK_ID,
        &[(1, "error"), (3, "error"), (8, "error")],
    );
}

#[test]
fn comments_guidance_forbids_blind_deletion_and_blocks_noqa_prose() {
    let source = "def compute(x: int) -> int:\n    \"\"\"Explain the invariant.\"\"\"\n    # subtle rounding step\n    y = x + 1  # noqa: explain why we add one\n    return y  # noqa: F401\n";
    let parsed = python(source);
    let findings = (comments::CHECK.run)(&parsed);
    assert_findings(
        &findings,
        comments::CHECK_ID,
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
        let source = [
            "# explain the script",
            "# /// script",
            "# requires-python = \">=3.11\"",
            "# dependencies = [\"playwright>=1.47\"]",
            "# ///",
            "import playwright",
            "# explain the import",
        ]
        .join(newline);
        let parsed = python(&source);
        assert_findings(
            &(comments::CHECK.run)(&parsed),
            comments::CHECK_ID,
            &[(1, "error"), (7, "error")],
        );
    }
}

#[test]
fn incomplete_or_non_script_metadata_stays_an_error() {
    for (source, expected) in [
        (
            "# /// script\n# dependencies = [\"playwright>=1.47\"]\nimport playwright\n",
            vec![(1usize, "error"), (2, "error")],
        ),
        (
            "# /// tool\n# dependencies = [\"playwright>=1.47\"]\n# ///\nimport playwright\n",
            vec![(1, "error"), (2, "error"), (3, "error")],
        ),
        (
            "# /// script metadata\n# ///\nimport playwright\n",
            vec![(1, "error"), (2, "error")],
        ),
    ] {
        let parsed = python(source);
        assert_findings(&(comments::CHECK.run)(&parsed), comments::CHECK_ID, &expected);
    }
}

#[test]
fn script_metadata_blocks_after_code_are_allowed() {
    let source = "# /// script\n# dependencies = [\"playwright>=1.47\"]\n# ///\nimport playwright\n# /// script\n# dependencies = [\"pytest>=8\"]\n# ///\nimport pytest\n";
    let parsed = python(source);
    assert_findings(&(comments::CHECK.run)(&parsed), comments::CHECK_ID, &[]);
}

// STR-8

type DispatchCase = (&'static str, Language, &'static str, Vec<(usize, &'static str)>);

const PYTHON_CHAIN: &str = "def route(event):\n    if event.type == 'paid':\n        settle(event)\n    elif event.type is Kind.FAILED:\n        retry(event)\n    elif event.type == 3 or event.type == -4:\n        reopen(event)\n";
const PYTHON_TWO_BRANCHES: &str = "def route(event):\n    if event.type == 'paid':\n        settle(event)\n    elif event.type == 'failed':\n        retry(event)\n";
const PYTHON_GUARDS: &str = "def route(event):\n    if event.type == 'paid':\n        return settle(event)\n    if event.type == 'failed':\n        return retry(event)\n    if event.type == 'refunded':\n        return reopen(event)\n";
const PYTHON_MATCH: &str = "def route(event):\n    match event.type:\n        case 'paid':\n            settle(event)\n        case Kind.FAILED | Kind.LOST:\n            retry(event)\n        case 3:\n            reopen(event)\n";

#[test]
fn if_else_if_chains() {
    let cases: [DispatchCase; 6] = [
        ("route.py", Language::Python, PYTHON_CHAIN, vec![(2, "error")]),
        ("route.py", Language::Python, PYTHON_TWO_BRANCHES, vec![]),
        ("route.py", Language::Python, PYTHON_GUARDS, vec![]),
        (
            "route.js",
            Language::JavaScript,
            "if (k === 'a') f(); else if (k == Kind.B) g(); else if ((k === 1 || k === 2)) h();",
            vec![(1, "error")],
        ),
        (
            "route.js",
            Language::JavaScript,
            "if (k === 'a') f(); else if (j === 'b') g(); else if (k === `c${x}`) h();",
            vec![],
        ),
        (
            "route.ts",
            Language::TypeScript,
            "if (typeof k === 'string') f(); else if (typeof k === 'number') g(); else if (typeof k === 'object') h();",
            vec![],
        ),
    ];
    for (path, language, source, expected) in cases {
        let parsed = parse(path, language, source);
        assert_findings(
            &(dispatch_chains::CHECK.run)(&parsed),
            dispatch_chains::CHECK_ID,
            &expected,
        );
    }
}

#[test]
fn switch_and_match() {
    let cases: [DispatchCase; 3] = [
        ("route.py", Language::Python, PYTHON_MATCH, vec![]),
        (
            "route.js",
            Language::JavaScript,
            "switch (k) { case 'a': a(); break; case Kind.B: case 3: b(); break; case 4: c(); }",
            vec![(1, "warning")],
        ),
        (
            "route.js",
            Language::JavaScript,
            "switch (k) { case 'a': case 'b': case 'c': return true; default: return false; }",
            vec![],
        ),
    ];
    for (path, language, source, expected) in cases {
        let parsed = parse(path, language, source);
        assert_findings(
            &(dispatch_chains::CHECK.run)(&parsed),
            dispatch_chains::CHECK_ID,
            &expected,
        );
    }
}

// STR-11

#[test]
fn unsearchable_names_are_flagged() {
    let flagged: [(&str, Language, &str, (usize, &str)); 5] = [
        (
            "jobs.py",
            Language::Python,
            "handler = getattr(handlers, f\"on_{kind}\")\n",
            (1, "warning"),
        ),
        (
            "jobs.py",
            Language::Python,
            "import importlib\nmodule = importlib.import_module(\"jobs.\" + kind)\n",
            (2, "warning"),
        ),
        (
            "jobs.py",
            Language::Python,
            "from billing.handlers import *\n",
            (1, "error"),
        ),
        (
            "jobs.ts",
            Language::TypeScript,
            "const steps = await import(`./steps/${kind}`);\n",
            (1, "warning"),
        ),
        (
            "jobs.ts",
            Language::TypeScript,
            "export { loadInvoice } from \"./invoices\";\n",
            (1, "warning"),
        ),
    ];
    for (path, language, source, expected) in flagged {
        let parsed = parse(path, language, source);
        assert_findings(
            &(greppable_names::CHECK.run)(&parsed),
            greppable_names::CHECK_ID,
            &[expected],
        );
    }
}

#[test]
fn searchable_names_pass() {
    let kept: [(&str, Language, &str); 4] = [
        (
            "jobs.py",
            Language::Python,
            "handler = getattr(handlers, \"on_invoice\")\n",
        ),
        ("jobs.py", Language::Python, "value = getattr(record, field_name)\n"),
        (
            "jobs.ts",
            Language::TypeScript,
            "const messages = await import(`./messages/${locale}.json`);\n",
        ),
        (
            "index.ts",
            Language::TypeScript,
            "export { loadInvoice } from \"./invoices\";\n",
        ),
    ];
    for (path, language, source) in kept {
        let parsed = parse(path, language, source);
        assert_findings(&(greppable_names::CHECK.run)(&parsed), greppable_names::CHECK_ID, &[]);
    }
}

// STR-13

#[test]
fn flags_nested_react_components_in_tsx() {
    let source = "export function Parent() {\n  function Child() {\n    return <span>inner</span>;\n  }\n  const InlineCard = () => <div>card</div>;\n  const formatLabel = () => 'plain';\n  return <div><Child /><InlineCard />{formatLabel()}</div>;\n}\nfunction Sibling() {\n  return <span>ok</span>;\n}\nexport const Other = Sibling;\n";
    let parsed = parse("Parent.tsx", Language::Tsx, source);
    assert_findings(
        &(nested_components::CHECK.run)(&parsed),
        nested_components::CHECK_ID,
        &[(2, "error"), (5, "error")],
    );
}

#[test]
fn flags_nested_components_inside_memo_and_forward_ref() {
    let source = "import { memo, forwardRef } from 'react';\nexport const Outer = memo(forwardRef((_props, _ref) => {\n  const Inner = memo(() => <span>nested</span>);\n  return <div><Inner /></div>;\n}));\n";
    let parsed = parse("Outer.tsx", Language::Tsx, source);
    assert_findings(
        &(nested_components::CHECK.run)(&parsed),
        nested_components::CHECK_ID,
        &[(3, "error")],
    );
}

#[test]
fn flags_nested_component_inside_default_exported_memo() {
    let source = "import { memo } from 'react';\nexport default memo(() => {\n  const Inner = () => <span>nested</span>;\n  return <div><Inner /></div>;\n});\n";
    let parsed = parse("DefaultOuter.tsx", Language::Tsx, source);
    assert_findings(
        &(nested_components::CHECK.run)(&parsed),
        nested_components::CHECK_ID,
        &[(3, "error")],
    );
}

// STR-21

#[test]
fn flags_docstring_only_classes_and_functions() {
    let source = "class Empty:\n    \"\"\"Doc.\"\"\"\n\ndef empty() -> None:\n    \"\"\"Doc.\"\"\"\n\nclass WithMethod:\n    def run(self) -> None:\n        \"\"\"Doc.\"\"\"\n";
    assert_findings(
        &(empty_bodies::CHECK.run)(&python(source)),
        empty_bodies::CHECK_ID,
        &[(1, "error"), (4, "error"), (8, "error")],
    );
}

#[test]
fn allows_pass_ellipsis_and_real_code() {
    let source = "class Marker:\n    pass\n\ndef marker() -> None:\n    ...\n\nclass Documented:\n    \"\"\"Doc.\"\"\"\n    pass\n\ndef documented() -> None:\n    \"\"\"Doc.\"\"\"\n    ...\n\ndef real() -> int:\n    return 1\n";
    assert_findings(&(empty_bodies::CHECK.run)(&python(source)), empty_bodies::CHECK_ID, &[]);
}

#[test]
fn flags_nested_and_framework_decorated_definitions() {
    let source = "@mcp.tool()\ndef published() -> None:\n    \"\"\"Doc.\"\"\"\n\ndef outer() -> None:\n    class Inner:\n        \"\"\"Doc.\"\"\"\n    def inner() -> None:\n        \"\"\"Doc.\"\"\"\n";
    assert_findings(
        &(empty_bodies::CHECK.run)(&python(source)),
        empty_bodies::CHECK_ID,
        &[(2, "error"), (6, "error"), (8, "error")],
    );
}

#[test]
fn comments_do_not_make_a_docstring_only_body_non_empty() {
    let parsed = python("def empty() -> None:\n    \"\"\"Doc.\"\"\"\n    # a note\n");
    assert_findings(
        &(empty_bodies::CHECK.run)(&parsed),
        empty_bodies::CHECK_ID,
        &[(1, "error")],
    );
}

#[test]
fn one_line_bodies_with_pass_or_ellipsis_are_allowed() {
    let parsed = python("class Marker: pass\ndef marker() -> None: ...\n");
    assert_findings(&(empty_bodies::CHECK.run)(&parsed), empty_bodies::CHECK_ID, &[]);
}

#[test]
fn ignores_empty_script_definitions() {
    let parsed = parse(
        "empty.ts",
        Language::TypeScript,
        "class Empty {}\nfunction empty() {}\n",
    );
    assert_findings(&(empty_bodies::CHECK.run)(&parsed), empty_bodies::CHECK_ID, &[]);
}

// Metadata

#[test]
fn findings_carry_the_python_messages_verbatim() {
    let big = python(
        &(0..201)
            .map(|index| format!("value_{index} = {index}\n"))
            .collect::<String>(),
    );
    assert_eq!(
        (file_size::CHECK.run)(&big)[0].message,
        "file has 201 lines (hard limit 200); split along cohesive responsibilities with small interfaces — do NOT \
         compress formatting, strip blank lines, or slice into vague '_helpers'/'_part2' files"
    );

    let long = python(&format!(
        "def compute():\n{}",
        (0..60)
            .map(|index| format!("    total_{index} = {index}\n"))
            .collect::<String>()
    ));
    assert_eq!(
        (function_size::CHECK.run)(&long)[0].message,
        "function 'compute' has 61 non-blank lines (target 30, hard limit 50); extract cohesive named helpers — do \
         NOT compress lines, chain statements with ';', or pass 6+ params to mechanical wrappers"
    );

    let nested = python(THREE_LEVELS);
    assert_eq!(
        (nesting::CHECK.run)(&nested)[0].message,
        "function 'ship' nests 3 levels deep (target 2, hard limit 3); invert checks into guard clauses or extract \
         the deepest block into a named helper — do NOT flatten into nested ternaries or inline IIFEs"
    );

    let chain = python(PYTHON_CHAIN);
    assert_eq!(
        (dispatch_chains::CHECK.run)(&chain)[0].message,
        "if/else-if chain compares 'event.type' to 3 constants; replace it with a dict literal mapping each value to \
         its handler, owned by this module, raising on unknown values"
    );

    let lookup = python("handler = getattr(handlers, f\"on_{kind}\")\n");
    assert_eq!(
        (greppable_names::CHECK.run)(&lookup)[0].message,
        "'getattr' looks up a name built at runtime, which no search can find; name the target literally, or map \
         each value to its target in a dict literal (STR-8)"
    );

    let component = parse(
        "Parent.tsx",
        Language::Tsx,
        "export function Parent() {\n  const Child = () => <div />;\n  return <div><Child /></div>;\n}\n",
    );
    assert_eq!(
        (nested_components::CHECK.run)(&component)[0].message,
        "component 'Child' is defined inside 'Parent'; move the inner component to module scope so React does not \
         remount it and lose state on every render"
    );

    let empty = python("class Empty:\n    \"\"\"Doc.\"\"\"\n");
    assert_eq!(
        (empty_bodies::CHECK.run)(&empty)[0].message,
        "class 'Empty' has an empty body; implement the body or remove the unused definition"
    );

    let docstring = python("def total(lines):\n    \"\"\"Sum the lines.\"\"\"\n    return sum(lines)\n");
    assert_eq!(
        (comments::CHECK.run)(&docstring)[0].message,
        "documentation text '\"\"\"Sum the lines.\"\"\"' is allowed only on units a framework or published reference \
         generator reads (STR-4 exceptions); do NOT just delete it — preserve all intent, contracts, and edge-case \
         details in clear names, types, and structure so the code is self-explanatory on its own, then remove the \
         documentation text"
    );

    let comment = python("y = x + 1  # noqa: explain why we add one\n");
    assert_eq!(
        (comments::CHECK.run)(&comment)[0].message,
        "comment '# noqa: explain why we add one'; do NOT just delete it — first make the code itself carry every \
         piece of intent, invariant, or edge-case detail (rename identifiers/types, extract named helpers or \
         constants, tighten types, or simplify control flow so the code is fully self-explanatory), then remove the \
         comment"
    );
}

#[test]
fn check_metadata_matches_the_ported_checks() {
    let expected: [(&str, &str, &str, CheckLanguages); 8] = [
        (
            "STR-1",
            "File Size",
            "Code file length in lines, all lines counted (hard limit 200).",
            CheckLanguages::All,
        ),
        (
            "STR-2",
            "Function Size",
            "Function and method length, blank lines excluded (target 30, hard limit 50).",
            CheckLanguages::All,
        ),
        (
            "STR-3",
            "Nesting Depth",
            "Control-flow nesting depth per function (target 2, hard limit 3); else-if adds no level, a comprehension or lambda adds one.",
            CheckLanguages::All,
        ),
        (
            "STR-4",
            "No Comments Except Machine-Read Text",
            "Every comment, doc comment, and docstring. Shebangs and comments that start with a toolchain directive, such as noqa, type: ignore, or eslint-disable, are allowed, and so are Python docstrings of functions under a framework decorator that publishes them, such as an MCP tool or a FastAPI route, module docstrings the module reads through __doc__, PEP 723 script metadata blocks, and JSDoc blocks of only type tags in JavaScript.",
            CheckLanguages::All,
        ),
        (
            "STR-8",
            "Value Dispatch",
            "Dispatch on 3+ constants: if/else-if chain (error), JS/TS switch (warning).",
            CheckLanguages::All,
        ),
        (
            "STR-11",
            "Dynamic Names and Wildcard Imports",
            "Python and TypeScript: attribute and module lookups by a name built from a string template or concatenation, wildcard imports, and TypeScript re-exports outside a package entry point.",
            CheckLanguages::All,
        ),
        (
            "STR-13",
            "Nested React Components",
            "PascalCase React components defined inside another React component in TSX/JSX, which remount and drop state on every parent render.",
            CheckLanguages::ScriptOnly,
        ),
        (
            "STR-21",
            "No Empty Class or Function Bodies",
            "Python classes and functions whose body contains only docstrings; add pass, ..., or real code. A pass or ... marks an intentional empty body.",
            CheckLanguages::PythonOnly,
        ),
    ];
    assert_eq!(super::FILE_CHECKS.len(), expected.len());
    for (check, (check_id, title, summary, languages)) in super::FILE_CHECKS.iter().zip(expected) {
        assert_eq!(check.check_id, check_id);
        assert_eq!(check.title, title);
        assert_eq!(check.summary, summary, "summary for {check_id}");
        assert_eq!(check.languages, languages, "languages for {check_id}");
    }
}
