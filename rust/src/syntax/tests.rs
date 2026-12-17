use std::collections::{HashMap, HashSet};

use regex::Regex;
use tree_sitter::Node;

use super::calls::{UNKNOWN_ARGUMENT_KINDS, calls_in, calls_of, has_unknown_argument};
use super::match_groups::{group_text, group_text_at};
use super::parsing::{
    compact_str, is_async, is_docstring, lazy_keyword_positions, module_statements, normalized_script_bytes,
    owned_nodes, parser_bytes, returns_jsx, root_of, script_function_name, subtree_nodes, typed_subtree_nodes,
    unwrapped,
};
use super::python_calls::{
    EXTERNAL_CALLS, IMPORT_KINDS, KEYWORD_TIMEOUT, external_call, has_bound, import_bindings, import_bindings_in,
    imported_names, imported_names_in, keyword_values, local_name, positional_arguments, qualified_callee,
};
use super::python_scopes::{
    all_parameter_names, ancestors, assigned_values, defined_function, enclosing_functions, enclosing_scope, is_method,
    module_root, own_nodes, parameter_names, receiver_name, returned_values,
};
use super::python_strings::{
    built_string, format_call, interpolated_string, interpolations, is_constant_string, operands, operator_string,
};
use super::python_tests::{defines_tests, is_python_test_module, is_test_definition};
use super::{FUNCTION_KINDS, Language, NESTED_SCOPE_KINDS, ParsedFile, named_children};

fn parse(language: Language, source: &str) -> ParsedFile {
    let path = match language {
        Language::Python => "orders.py",
        Language::TypeScript => "orders.ts",
        Language::Tsx => "orders.tsx",
        Language::JavaScript => "orders.js",
    };
    ParsedFile::parse(path.to_string(), language, source.to_string(), false).unwrap()
}

fn parse_at(path: &str, source: &str, is_test: bool) -> ParsedFile {
    ParsedFile::parse(path.to_string(), Language::Python, source.to_string(), is_test).unwrap()
}

fn first<'a>(nodes: &[Node<'a>], kind: &str) -> Node<'a> {
    nodes
        .iter()
        .copied()
        .find(|node| node.kind() == kind)
        .unwrap_or_else(|| panic!("missing {kind}"))
}

fn right_assignment(parsed: &ParsedFile) -> Node<'_> {
    let assignment = first(&parsed.nodes_of(&["assignment"]), "assignment");
    assignment.child_by_field_name("right").unwrap()
}

#[test]
fn native_lazy_imports_preserve_offsets_and_literals() {
    let source = concat!(
        "lazy import json as data\n",
        "lazy from pathlib import Path as InputPath\n",
        "literal = \"\"\"lazy import os\n",
        "lazy from os import path\"\"\"\n",
    );
    let parsed = parse(Language::Python, source);
    assert!(!parsed.root().has_error());
    assert_eq!(parsed.text, source);
    let statements = parsed.nodes_of(IMPORT_KINDS);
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
    let source = concat!(
        "def fail(lazy, err):\n",
        "    raise lazy from err\n",
        "x = 1; lazy import json\n",
        "# lazy import ignored\n",
        "text = 'lazy from ignored'\n",
        "if ready: lazy import not_rewritten\n",
    );
    assert_eq!(lazy_keyword_positions(source), vec![source.find("; lazy").unwrap() + 2]);
    let content = parser_bytes(source, Language::Python, None);
    assert_eq!(content.len(), source.len());
    assert!(String::from_utf8_lossy(&content).contains("raise lazy from err"));
    assert!(String::from_utf8_lossy(&content).contains("'lazy from ignored'"));
    assert!(String::from_utf8_lossy(&content).contains("if ready: lazy import"));

    let valid = "def fail(lazy, err):\n    raise lazy from err\nx = 1; lazy import json\n";
    let parsed = parse(Language::Python, valid);
    assert!(!parsed.root().has_error());
    assert_eq!(
        import_bindings(&parsed),
        HashMap::from([("json".to_string(), "json".to_string())])
    );
}

#[test]
fn lazy_blanking_handles_unicode_and_invalid_strings_without_panicking() {
    let source = "name = 'é'\nlazy\tfrom os import path\n";
    let position = source.find("lazy").unwrap();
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
    let normalized = normalized_script_bytes(source, Language::TypeScript).unwrap();
    assert_eq!(normalized.len(), source.len());
    assert_eq!(String::from_utf8(normalized).unwrap(), source.replace("type", "    "));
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
    let normalized = normalized_script_bytes(typeof_source, Language::Tsx).unwrap();
    assert_eq!(normalized.len(), typeof_source.len());
    assert!(String::from_utf8_lossy(&normalized).contains("typeof _"));
    let parsed = parse(Language::Tsx, typeof_source);
    assert!(!parsed.root().has_error());
    assert_eq!(parsed.text, typeof_source);

    let jsx_source = "export function Nav() { return <a href=\"/admin?tab=runs&workflow=sync\">Sync</a>; }\n";
    let normalized = normalized_script_bytes(jsx_source, Language::Tsx).unwrap();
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
        let actual = normalized_script_bytes(source, Language::Tsx).map(|bytes| String::from_utf8(bytes).unwrap());
        assert_eq!(actual.as_deref(), expected, "source: {source}");
        if let Some(value) = &actual {
            assert_eq!(value.len(), source.len());
        }
    }
}

#[test]
fn traversal_helpers_match_preorder_and_subtree_behavior() {
    let parsed = parse(Language::Python, "def send_order(order):\n    return print(order)\n");
    let expected = [
        "module",
        "function_definition",
        "identifier",
        "parameters",
        "identifier",
        "block",
        "return_statement",
        "call",
        "identifier",
        "argument_list",
        "identifier",
    ];
    let kinds: Vec<_> = parsed.nodes().iter().map(|node| node.kind()).collect();
    assert_eq!(kinds, expected);
    assert_eq!(parsed.nodes_by_type()["call"].len(), 1);
    let function = parsed.nodes()[1];
    assert_eq!(root_of(&parsed), parsed.root());
    assert_eq!(root_of(&function), function);
    let subtree: Vec<_> = subtree_nodes(function).iter().map(|node| node.kind()).collect();
    assert_eq!(subtree, expected[1..]);
    assert_eq!(typed_subtree_nodes(function, &["call"]).len(), 1);

    let calls = calls_of(&parsed, "call");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "print");
    assert_eq!(calls[0].2.len(), 1);
    assert_eq!(calls[0].2[0].kind(), "identifier");
    assert_eq!(calls_in(&parsed.text, function, "call").len(), 1);
}

#[test]
fn module_unwrapping_and_owned_nodes_preserve_boundaries() {
    let parsed = parse(Language::TypeScript, "export function f() {}\nconst value = 1;\n");
    let statements = module_statements(parsed.root());
    assert_eq!(statements[0].kind(), "function_declaration");
    assert_eq!(
        unwrapped(named_children(parsed.root())[0]).kind(),
        "function_declaration"
    );

    let python = parse(
        Language::Python,
        "def outer():\n    x = 1\n    def inner():\n        y = 2\n    return x\n",
    );
    let outer = first(&named_children(python.root()), "function_definition");
    let owned = owned_nodes(outer, NESTED_SCOPE_KINDS);
    assert!(!owned.iter().any(|node| node.kind() == "function_definition"));
    assert!(owned.iter().any(|node| node.kind() == "return_statement"));
}

#[test]
fn names_async_docstrings_and_comments_match_python_helpers() {
    let parsed = parse(
        Language::Python,
        "\"\"\"module\"\"\"\n# plain\nasync def f():\n    \"\"\"doc\"\"\"\n    return 1\n",
    );
    let function = first(&named_children(parsed.root()), "function_definition");
    assert_eq!(parsed.function_name(function), "f");
    assert!(is_async(function));
    let comments = parsed.comments();
    assert_eq!(comments.len(), 3);
    assert!(comments[0].is_documentation);
    assert!(!comments[1].is_documentation);
    assert!(comments[2].is_documentation);
    let docstring = parsed
        .nodes()
        .into_iter()
        .find(|node| {
            matches!(node.kind(), "docstring" | "string")
                && parsed.node_text(*node) == "\"\"\"doc\"\"\""
                && is_docstring(*node)
        })
        .unwrap();
    assert!(is_docstring(docstring));
    assert_eq!(parsed.functions()[0].name, "f");
    assert_eq!(compact_str(" foo \n bar\t"), "foobar");
    assert_eq!(compact_str("foo"), "foo");
}

#[test]
fn script_function_names_unwrap_variables_parentheses_and_hocs() {
    let parsed = parse(
        Language::Tsx,
        concat!(
            "const A = memo(() => <div />);\n",
            "const B = React.forwardRef((props) => <div />);\n",
            "const C = (() => 1);\n",
            "const D = function named() { return 1; };\n",
        ),
    );
    let arrows: Vec<_> = parsed
        .nodes_of(FUNCTION_KINDS)
        .into_iter()
        .filter(|node| node.kind() == "arrow_function" || node.kind() == "function_expression")
        .collect();
    let names: Vec<_> = arrows
        .iter()
        .map(|node| script_function_name(&parsed.text, *node))
        .collect();
    assert_eq!(names, vec![Some("A"), Some("B"), Some("C"), Some("named")]);
}

#[test]
fn jsx_return_detection_does_not_enter_nested_functions() {
    let parsed = parse(
        Language::Tsx,
        "function Outer() { const Inner = () => <div />; return null; }\n",
    );
    let functions = parsed.nodes_of(FUNCTION_KINDS);
    let outer = first(&functions, "function_declaration");
    let inner = first(&functions, "arrow_function");
    assert!(!returns_jsx(outer));
    assert!(returns_jsx(inner));
}

#[test]
fn call_helpers_compact_callees_and_detect_unknown_arguments() {
    let parsed = parse(Language::JavaScript, "foo . bar(1, ...rest);\n");
    let calls = calls_of(&parsed, "call_expression");
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, "foo.bar");
    assert_eq!(parsed.call_name(calls[0].0), "foo.bar");
    assert!(has_unknown_argument(&calls[0].2));
    assert!(UNKNOWN_ARGUMENT_KINDS.contains(&calls[0].2[1].kind()));
}

#[test]
fn regex_group_helpers_return_only_participating_strings() {
    let regex = Regex::new(r"(?P<word>foo)(bar)?").unwrap();
    let captures = regex.captures("foo").unwrap();
    assert_eq!(group_text(&captures, "word"), Some("foo"));
    assert_eq!(group_text(&captures, "missing"), None);
    assert_eq!(group_text_at(&captures, 1), Some("foo"));
    assert_eq!(group_text_at(&captures, 2), None);
    assert_eq!(group_text_at(&captures, 20), None);
}

#[test]
fn import_bindings_limit_subtrees_and_resolve_aliases() {
    let source = concat!(
        "import os as outside\n",
        "def load():\n",
        "    import requests as net\n",
        "    from subprocess import run as launch\n",
        "    import json as collision\n",
        "    import socket as collision\n",
        "    if enabled:\n",
        "        import pathlib as nested\n",
        "    import urllib.request\n",
        "import pathlib as outside\n",
    );
    let parsed = parse(Language::Python, source);
    let function = first(&named_children(parsed.root()), "function_definition");
    let bindings = import_bindings_in(&parsed.text, function);
    let expected = HashMap::from([
        ("net".to_string(), "requests".to_string()),
        ("launch".to_string(), "subprocess.run".to_string()),
        ("collision".to_string(), "socket".to_string()),
        ("nested".to_string(), "pathlib".to_string()),
        ("urllib".to_string(), "urllib".to_string()),
    ]);
    assert_eq!(bindings, expected);
    assert_eq!(qualified_callee("net.get", &bindings).as_deref(), Some("requests.get"));
    assert_eq!(qualified_callee("launch", &bindings).as_deref(), Some("subprocess.run"));
    assert_eq!(qualified_callee("net.get()", &bindings), None);
    assert!(!imported_names_in(&parsed.text, function).contains("outside"));
}

#[test]
fn imported_names_and_qualified_callees_cover_dotted_forms() {
    let parsed = parse(
        Language::Python,
        "import urllib.request\nimport requests as net\nfrom subprocess import run\n",
    );
    let names = imported_names(&parsed);
    let expected: HashSet<_> = ["urllib", "net", "run"].into_iter().map(str::to_string).collect();
    assert_eq!(names, expected);
    let bindings = import_bindings(&parsed);
    assert_eq!(
        qualified_callee("net.Session().get", &bindings).as_deref(),
        Some("requests.Session().get")
    );
    assert_eq!(
        qualified_callee("urllib.request.urlopen", &bindings).as_deref(),
        Some("urllib.request.urlopen")
    );
    let import = parsed.nodes_of(IMPORT_KINDS)[0];
    let name = super::children_by_field(import, "name")[0];
    assert_eq!(local_name(&parsed.text, name), "urllib");
}

#[test]
fn keyword_arguments_and_bounded_calls_handle_none_positions_and_splats() {
    let parsed = parse(
        Language::Python,
        "client(1, 2, timeout=None, other=value)\nclient(*args)\n",
    );
    let calls = calls_of(&parsed, "call");
    let arguments = &calls[0].2;
    let keywords = keyword_values(&parsed.text, arguments);
    assert_eq!(keywords.len(), 2);
    assert_eq!(parsed.node_text(keywords["timeout"]), "None");
    assert_eq!(positional_arguments(arguments).len(), 2);
    assert!(!has_bound(&parsed.text, arguments, &KEYWORD_TIMEOUT));

    let positioned = super::python_calls::external_call("socket.create_connection").unwrap();
    assert!(!has_bound(&parsed.text, arguments, &positioned));
    let enough = parse(Language::Python, "connect(address, 3)\n");
    let enough_arguments = &calls_of(&enough, "call")[0].2;
    assert!(has_bound(&enough.text, enough_arguments, &positioned));
    assert!(has_bound(&parsed.text, &calls[1].2, &KEYWORD_TIMEOUT));
    assert_eq!(EXTERNAL_CALLS.len(), 24);
    assert_eq!(external_call("requests.get"), Some(KEYWORD_TIMEOUT));
    assert_eq!(external_call("unknown"), None);
}

#[test]
fn python_scope_helpers_respect_nested_functions_and_parameters() {
    let parsed = parse(
        Language::Python,
        concat!(
            "class Service:\n",
            "    def method(self, value, *args, **kwargs):\n",
            "        result = value\n",
            "        def inner():\n",
            "            return result\n",
            "        if value:\n",
            "            return\n",
            "        return result\n",
        ),
    );
    let class = first(&named_children(parsed.root()), "class_definition");
    let functions = parsed.nodes_of(&["function_definition"]);
    let method = functions[0];
    let inner = functions[1];
    assert!(is_method(method));
    assert_eq!(receiver_name(&parsed.text, method), Some("self"));
    assert_eq!(parameter_names(&parsed.text, method), vec!["self", "value"]);
    assert_eq!(all_parameter_names(&parsed), vec!["self", "value"]);
    assert_eq!(assigned_values(&parsed.text, method, "result").len(), 1);
    assert_eq!(defined_function(&parsed.text, method, Some("inner")), Some(inner));
    assert_eq!(returned_values(method).len(), 2);
    assert_eq!(returned_values(inner).len(), 1);
    assert_eq!(module_root(inner), parsed.root());
    assert!(ancestors(inner).contains(&class));
    assert_eq!(enclosing_scope(inner), method);
    assert_eq!(enclosing_functions(inner), vec![method]);
    let returns = own_nodes(method, NESTED_SCOPE_KINDS, Some(&["return_statement"]));
    assert_eq!(returns.len(), 2);
}

#[test]
fn python_string_readers_cover_interpolation_format_percent_and_concatenation() {
    let fstring = parse(Language::Python, "value = f\"hello {name}\"\n");
    let string = right_assignment(&fstring);
    assert_eq!(interpolations(string).len(), 1);
    assert!(!is_constant_string(string));
    assert_eq!(interpolated_string(string).unwrap().method, "an f-string");
    assert_eq!(built_string(&fstring.text, string).unwrap().values.len(), 1);

    let constant = parse(Language::Python, "value = \"hello\"\n");
    assert!(is_constant_string(right_assignment(&constant)));
    assert!(built_string(&constant.text, right_assignment(&constant)).is_none());

    let formatted = parse(Language::Python, "value = \"hello {}\".format(name)\n");
    let call = right_assignment(&formatted);
    let built = format_call(&formatted.text, call).unwrap();
    assert_eq!(built.method, "str.format");
    assert_eq!(built.values.len(), 1);

    let percent = parse(Language::Python, "value = \"%s %s\" % (a, b)\n");
    let operation = right_assignment(&percent);
    let built = operator_string(&percent.text, operation).unwrap();
    assert_eq!(built.method, "%-formatting");
    assert_eq!(built.values.len(), 2);

    let concatenated = parse(Language::Python, "value = \"a\" + name + \"b\"\n");
    let operation = right_assignment(&concatenated);
    assert_eq!(operands(&concatenated.text, operation).len(), 3);
    let built = operator_string(&concatenated.text, operation).unwrap();
    assert_eq!(built.method, "string concatenation");
    assert_eq!(built.values.len(), 3);
}

#[test]
fn python_test_module_detection_requires_test_path_or_conftest() {
    let source = "def test_ok():\n    pass\nclass TestGroup:\n    pass\ndef helper():\n    pass\n";
    let parsed = parse_at("tests/test_sample.py", source, true);
    assert!(defines_tests(&parsed));
    assert!(is_python_test_module(&parsed));
    let definitions = parsed.nodes_of(&["function_definition", "class_definition"]);
    assert!(is_test_definition(&parsed.text, definitions[0]));
    assert!(is_test_definition(&parsed.text, definitions[1]));
    assert!(!is_test_definition(&parsed.text, definitions[2]));

    let helper = parse_at("tests/helper.py", "def helper():\n    pass\n", true);
    assert!(!is_python_test_module(&helper));
    let conftest = parse_at("tests/conftest.py", "x = 1\n", true);
    assert!(is_python_test_module(&conftest));
    let production = parse_at("orders.py", source, false);
    assert!(!is_python_test_module(&production));
}

#[test]
fn unicode_node_text_and_line_helpers_remain_zero_copy() {
    let parsed = parse(Language::Python, "name = 'é'\n\nvalue = name\n");
    assert!(!parsed.is_ascii());
    assert_eq!(parsed.line_count(), 3);
    assert_eq!(parsed.line_str(1), Some("name = 'é'"));
    assert_eq!(parsed.line_str(2), Some(""));
    assert_eq!(parsed.line_str(4), None);
    let assignment = first(&module_statements(parsed.root()), "assignment");
    let text = parsed.node_text(assignment);
    assert_eq!(text, "name = 'é'");
    assert_eq!(text.as_ptr(), parsed.text.as_ptr());
    assert_eq!(parsed.lines(), vec!["name = 'é'", "", "value = name"]);
}

#[test]
fn empty_and_unrecoverable_sources_have_explicit_behavior() {
    let empty = parse(Language::Python, "");
    assert!(!empty.root().has_error());
    assert_eq!(empty.line_count(), 0);
    assert_eq!(empty.nodes().len(), 1);
    assert!(empty.comments().is_empty());
    assert!(normalized_script_bytes("", Language::Tsx).is_none());

    let invalid = parse(Language::TypeScript, "export type * from \"./other\";\nconst = ;\n");
    assert!(invalid.root().has_error());
    assert_eq!(invalid.text, "export type * from \"./other\";\nconst = ;\n");
}
