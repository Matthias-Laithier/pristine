use super::*;
use crate::syntax::parsing::normalized_python_splat_bytes;

const OPERANDS: &[&str] = &[
    "(await load(x))",
    "await load(x)",
    "(x or y)",
    "(x if y else z)",
    "(x, y)",
    "(x)[1:]",
    "(lambda: x)()",
    "(\n        load(x)\n    )",
    "(')', '#')",
    "[x, y]",
    "[item for item in x]",
    "{x, y}",
    "'ab'",
    "f'{x}'",
    "-x",
    "names",
    "load(x)",
];

const CONTEXTS: &[&str] = &[
    "return first, *OPERAND",
    "return *OPERAND, first",
    "return *OPERAND,",
    "value = first, *OPERAND",
    "value = *OPERAND, first",
    "value: tuple = first, *OPERAND",
    "yield first, *OPERAND",
    "value = (yield first, *OPERAND)",
    "for item in first, *OPERAND: pass",
    "for item in *OPERAND, first: pass",
    "if first: *OPERAND, first",
    "value = table[first, *OPERAND]",
    "value = table[*OPERAND]",
    "value = (first, *OPERAND)",
    "value = [*OPERAND]",
    "value = {*OPERAND}",
    "value = load(first, *OPERAND)",
];

fn blanked(source: &str) -> Option<String> {
    normalized_python_splat_bytes(source, source.as_bytes())
        .map(|bytes| String::from_utf8(bytes).expect("fixture stays utf8"))
}

#[test]
fn unpacked_operands_parse_in_every_expression_list() {
    for context in CONTEXTS {
        for operand in OPERANDS {
            let source = format!("async def run():\n    {}\n", context.replace("OPERAND", operand));
            let parsed = parse(Language::Python, &source);
            assert!(!parsed.root().has_error(), "source: {source}");
            assert_eq!(parsed.text, source);
        }
    }
}

#[test]
fn bare_unpacking_keeps_the_operand_syntax_and_offsets() {
    let source = "async def run(data):\n    return data, *(await load(data))\n";
    let parsed = parse(Language::Python, source);
    let call = first(&parsed.nodes_of(&["call"]), "call");
    assert_eq!(parsed.node_text(call), "load(data)");
    assert_eq!(call.parent().map(|parent| parent.kind()), Some("await"));
    let function = call.child_by_field_name("function").expect("call has a function");
    assert_eq!((function.kind(), parsed.node_text(function)), ("identifier", "load"));
    assert_eq!(call.start_byte(), source.find("load").expect("fixture calls load"));
}

#[test]
fn delimited_unpacking_keeps_its_splat_when_the_file_needs_a_retry() {
    let source = "value = load(*(names))\nitems = [*(names)]\nother = 1, *(names)\n";
    let parsed = parse(Language::Python, source);
    assert!(!parsed.root().has_error());
    assert_eq!(
        blanked(source).as_deref(),
        Some("value = load(*(names))\nitems = [*(names)]\nother = 1,  (names)\n")
    );
}

#[test]
fn other_stars_are_never_blanked() {
    for source in [
        "value = first * (second)\n",
        "value = first ** (second)\n",
        "value = table[0] * (second)\n",
        "value = 2 * (second), 'a' * (3)\n",
        "value = é * (second)\n",
        "from package import *\n",
        "try:\n    pass\nexcept* (TypeError, ValueError):\n    pass\n",
        "first, *rest = value\n",
        "value = lambda first, *rest, **options: first\n",
        "value = lambda first, *, second: first\n",
        "def run[*Ts](first, *, second=(1)): pass\n",
        "match value:\n    case first, *rest: pass\n",
        "value = first if second else [*(names)]\n",
        "text = 'a, *(b)'  # a, *(b)\n",
        "text = '''\nreturn a, *(b)\n'''\n",
        "value = (first, *(second)\n",
    ] {
        assert_eq!(blanked(source), None, "source: {source}");
    }
}

#[test]
fn lazy_imports_and_bare_unpacking_are_normalized_together() {
    let source = "lazy import json\nvalue = 1, *(json.loads('[]'), 2)\n";
    let parsed = parse(Language::Python, source);
    assert!(!parsed.root().has_error());
    assert_eq!(parsed.nodes_of(crate::syntax::python_calls::IMPORT_KINDS).len(), 1);
}

#[test]
fn invalid_python_still_reports_a_syntax_error() {
    for source in ["value = 1, *(2\n", "value = 1, *(2) 3\n", "return *\n"] {
        assert!(parse(Language::Python, source).root().has_error(), "source: {source}");
    }
}
