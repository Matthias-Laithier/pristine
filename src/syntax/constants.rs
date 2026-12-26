pub use super::kinds::{Language, kind_id_for, kind_name};

pub const IF_KINDS: &[&str] = &["if_statement", "if_expression"];
pub const ELSE_CONTAINERS: &[&str] = &["else_clause", "else"];
pub const CONTROL_KINDS: &[&str] = &[
    "for_statement",
    "for_in_statement",
    "for_expression",
    "while_statement",
    "while_expression",
    "loop_expression",
    "do_statement",
    "try_statement",
    "with_statement",
    "match_statement",
    "match_expression",
    "switch_statement",
];
pub const COMPREHENSION_KINDS: &[&str] = &[
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub const LEVEL_KINDS: &[&str] = &[
    "if_statement",
    "if_expression",
    "for_statement",
    "for_in_statement",
    "for_expression",
    "while_statement",
    "while_expression",
    "loop_expression",
    "do_statement",
    "try_statement",
    "with_statement",
    "match_statement",
    "match_expression",
    "switch_statement",
    "lambda",
    "arrow_function",
    "function_expression",
    "closure_expression",
    "list_comprehension",
    "set_comprehension",
    "dictionary_comprehension",
    "generator_expression",
];
pub const NAMED_FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "function_item",
];
pub const ANONYMOUS_FUNCTION_KINDS: &[&str] =
    &["lambda", "arrow_function", "function_expression", "closure_expression"];
pub const FUNCTION_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "function_item",
    "lambda",
    "arrow_function",
    "function_expression",
    "closure_expression",
];
pub const NESTED_SCOPE_KINDS: &[&str] = &[
    "function_definition",
    "function_declaration",
    "generator_function_declaration",
    "method_definition",
    "function_item",
    "lambda",
    "arrow_function",
    "function_expression",
    "closure_expression",
    "class_definition",
    "impl_item",
    "mod_item",
];
pub const ASYNC_KINDS: &[&str] = &[
    "function_definition",
    "for_statement",
    "with_statement",
    "function_declaration",
    "function_expression",
    "arrow_function",
    "method_definition",
    "function_item",
    "async_block",
];
pub const CALL_KINDS: &[&str] = &["call", "call_expression"];
pub const COMMENT_KINDS: &[&str] = &["comment", "line_comment", "block_comment"];
pub const DOCUMENTATION_PREFIXES: &[&str] = &["///", "//!", "/**", "/*!"];
pub const DOCSTRING_CONTAINERS: &[&str] = &["module", "block"];
pub const NAME_BINDING_KINDS: &[&str] = &[
    "variable_declarator",
    "assignment",
    "assignment_expression",
    "pair",
    "public_field_definition",
    "field_definition",
];
pub const DOCSTRING_LANGUAGES: &[Language] = &[Language::Python];
