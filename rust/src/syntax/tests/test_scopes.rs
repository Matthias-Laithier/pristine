use super::*;
use crate::syntax::NESTED_SCOPE_KINDS;
use crate::syntax::parsing::module_statements;
use crate::syntax::python_scopes::{
    all_parameter_names, ancestors, assigned_values, defined_function, enclosing_functions, enclosing_scope, is_method,
    module_root, own_nodes, parameter_names, receiver_name, returned_values,
};
use crate::syntax::python_strings::{
    built_string, format_call, interpolated_string, interpolations, is_constant_string, operands, operator_string,
};
use crate::syntax::python_tests::{defines_tests, is_python_test_module, is_test_definition};

const SERVICE: &str = concat!(
    "class Service:\n",
    "    def method(self, value, *args, **kwargs):\n",
    "        result = value\n",
    "        def inner():\n",
    "            return result\n",
    "        if value:\n",
    "            return\n",
    "        return result\n",
);

#[test]
fn python_scope_helpers_respect_nested_functions_and_parameters() {
    let parsed = parse(Language::Python, SERVICE);
    let class = first(&parsed.nodes_of(&["class_definition"]), "class_definition");
    let functions = parsed.nodes_of(&["function_definition"]);
    let method = functions[0];
    assert!(is_method(method));
    assert_eq!(receiver_name(&parsed.text, method), Some("self"));
    assert_eq!(parameter_names(&parsed.text, method), vec!["self", "value"]);
    assert_eq!(all_parameter_names(&parsed), vec!["self", "value"]);
    assert_eq!(assigned_values(&parsed.text, method, "result").len(), 1);
    assert_eq!(
        defined_function(&parsed.text, method, Some("inner")),
        Some(functions[1])
    );
    assert!(ancestors(functions[1]).contains(&class));
}

#[test]
fn python_scope_helpers_respect_scopes_and_returns() {
    let parsed = parse(Language::Python, SERVICE);
    let functions = parsed.nodes_of(&["function_definition"]);
    let (method, inner) = (functions[0], functions[1]);
    assert_eq!(returned_values(method).len(), 2);
    assert_eq!(returned_values(inner).len(), 1);
    assert_eq!(module_root(inner), parsed.root());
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
    assert_eq!(interpolated_string(string).expect("f-string").method, "an f-string");
    assert_eq!(built_string(&fstring.text, string).expect("f-string").values.len(), 1);

    let constant = parse(Language::Python, "value = \"hello\"\n");
    assert!(is_constant_string(right_assignment(&constant)));
    assert!(built_string(&constant.text, right_assignment(&constant)).is_none());

    let formatted = parse(Language::Python, "value = \"hello {}\".format(name)\n");
    let built = format_call(&formatted.text, right_assignment(&formatted)).expect("format call");
    assert_eq!(built.method, "str.format");
    assert_eq!(built.values.len(), 1);

    let percent = parse(Language::Python, "value = \"%s %s\" % (a, b)\n");
    let built = operator_string(&percent.text, right_assignment(&percent)).expect("percent formatting");
    assert_eq!(built.method, "%-formatting");
    assert_eq!(built.values.len(), 2);

    let concatenated = parse(Language::Python, "value = \"a\" + name + \"b\"\n");
    let operation = right_assignment(&concatenated);
    assert_eq!(operands(&concatenated.text, operation).len(), 3);
    let built = operator_string(&concatenated.text, operation).expect("concatenation");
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
    assert!(crate::syntax::parsing::normalized_script_bytes("", Language::Tsx).is_none());

    let invalid = parse(Language::TypeScript, "export type * from \"./other\";\nconst = ;\n");
    assert!(invalid.root().has_error());
    assert_eq!(invalid.text, "export type * from \"./other\";\nconst = ;\n");
}
