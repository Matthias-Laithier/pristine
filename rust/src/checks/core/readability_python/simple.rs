use std::sync::LazyLock;

use regex::Regex;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile};

use super::{
    children, finding, is_docstring_statement, is_future_import, is_python_init, migration_exempt, unwrap_expression,
};

const INIT_MESSAGE: &str = "__init__.py must be empty; move definitions and re-exports to named modules";

fn check_init_files(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_python_init(parsed) || parsed.is_test || migration_exempt(parsed) {
        return Vec::new();
    }
    children(parsed.root())
        .into_iter()
        .filter(|node| node.kind() != "comment")
        .map(|node| finding(parsed, node, "STR-20", Severity::Error, INIT_MESSAGE))
        .collect()
}

pub(crate) const INIT_FILES: FileCheck = FileCheck {
    check_id: "STR-20",
    title: "Empty __init__.py",
    summary: "Python __init__.py files containing any statement. Tests and migration directories are exempt.",
    languages: CheckLanguages::PythonOnly,
    run: check_init_files,
};

const MATCH_MESSAGE: &str =
    "Python match/case statements are banned; use if/elif/else instead (or a dict literal for 3+ constant values)";

fn check_banned_match(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || !parsed.text.contains("match") {
        return Vec::new();
    }
    parsed
        .nodes_of(&["match_statement"])
        .into_iter()
        .map(|node| finding(parsed, node, "STR-26", Severity::Error, MATCH_MESSAGE))
        .collect()
}

pub(crate) const BANNED_MATCH: FileCheck = FileCheck {
    check_id: "STR-26",
    title: "Banned Python Match Statements",
    summary: "Python match/case statements. Use if/elif/else instead (or a dict literal for 3+ constant values).",
    languages: CheckLanguages::PythonOnly,
    run: check_banned_match,
};

const DUNDER_ALL: &str = "__all__";
const DUNDER_MESSAGE: &str =
    "Python __all__ is banned; import directly from the owning module and use a leading underscore for private names";
const CONTAINER_TARGET_KINDS: &[&str] = &[
    "pattern_list",
    "tuple_pattern",
    "list_pattern",
    "list_splat_pattern",
    "parenthesized_expression",
];
const NAMESPACE_CALLS: &[&str] = &["globals", "locals", "vars"];
const ATTR_MUTATION_CALLS: &[&str] = &["setattr", "delattr"];
const MUTATING_LIST_METHODS: &[&str] = &[
    "append", "extend", "insert", "remove", "pop", "clear", "sort", "reverse",
];

fn is_dunder_all_string(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() != "string" || node.child_count() != 3 {
        return false;
    }
    let (Some(start), Some(content), Some(end)) = (node.child(0), node.child(1), node.child(2)) else {
        return false;
    };
    if (start.kind(), content.kind(), end.kind()) != ("string_start", "string_content", "string_end") {
        return false;
    }
    parsed.node_text(content) == DUNDER_ALL
}

fn is_namespace_dict(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "call" {
        return node.child_by_field_name("function").is_some_and(|function| {
            function.kind() == "identifier" && NAMESPACE_CALLS.contains(&parsed.node_text(function))
        });
    }
    node.kind() == "attribute"
        && node
            .child_by_field_name("attribute")
            .is_some_and(|attribute| parsed.node_text(attribute) == "__dict__")
}

fn writes_dunder_all(parsed: &ParsedFile, target: Option<Node<'_>>) -> bool {
    let Some(target) = target else {
        return false;
    };
    match target.kind() {
        "identifier" => parsed.node_text(target) == DUNDER_ALL,
        "attribute" => target
            .child_by_field_name("attribute")
            .is_some_and(|attribute| parsed.node_text(attribute) == DUNDER_ALL),
        "subscript" => {
            let value = target.child_by_field_name("value");
            writes_dunder_all(parsed, value)
                || (is_namespace_dict(parsed, value)
                    && is_dunder_all_string(parsed, target.child_by_field_name("subscript")))
        }
        kind if CONTAINER_TARGET_KINDS.contains(&kind) => children(target)
            .into_iter()
            .any(|child| writes_dunder_all(parsed, Some(child))),
        _ => false,
    }
}

fn positional_args<'a>(call: Node<'a>) -> Vec<Node<'a>> {
    call.child_by_field_name("arguments")
        .map_or_else(Vec::new, |arguments| {
            children(arguments)
                .into_iter()
                .filter(|argument| argument.kind() != "keyword_argument")
                .collect()
        })
}

fn is_dunder_all_mutation_call(parsed: &ParsedFile, call: Node<'_>) -> bool {
    let Some(function) = call.child_by_field_name("function") else {
        return false;
    };
    if function.kind() == "attribute" {
        let object = function.child_by_field_name("object");
        let attribute = function
            .child_by_field_name("attribute")
            .map(|node| parsed.node_text(node))
            .unwrap_or("");
        if MUTATING_LIST_METHODS.contains(&attribute) && writes_dunder_all(parsed, object) {
            return true;
        }
        if attribute == "setdefault" && is_namespace_dict(parsed, object) {
            let positional = positional_args(call);
            return positional
                .first()
                .is_some_and(|argument| is_dunder_all_string(parsed, Some(*argument)));
        }
        return false;
    }
    function.kind() == "identifier" && ATTR_MUTATION_CALLS.contains(&parsed.node_text(function)) && {
        let positional = positional_args(call);
        positional.len() >= 2 && is_dunder_all_string(parsed, positional.get(1).copied())
    }
}

fn binds_dunder_all_import(parsed: &ParsedFile, statement: Node<'_>) -> bool {
    parsed
        .child_nodes_by_field(statement, "name")
        .into_iter()
        .any(|import| {
            let bound = if import.kind() == "aliased_import" {
                import.child_by_field_name("alias").unwrap_or(import)
            } else {
                import
            };
            parsed.node_text(bound) == DUNDER_ALL
        })
}

fn check_banned_dunder_all(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python || !parsed.text.contains(DUNDER_ALL) {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for node in parsed.nodes_of(&["assignment", "augmented_assignment"]) {
        if writes_dunder_all(parsed, node.child_by_field_name("left")) {
            matches.push(node);
        }
    }
    for node in parsed.nodes_of(&["named_expression"]) {
        if node
            .child_by_field_name("name")
            .is_some_and(|name| parsed.node_text(name) == DUNDER_ALL)
        {
            matches.push(node);
        }
    }
    for node in parsed.nodes_of(&["delete_statement"]) {
        if children(node)
            .into_iter()
            .any(|child| writes_dunder_all(parsed, Some(unwrap_expression(child))))
        {
            matches.push(node);
        }
    }
    for node in parsed.nodes_of(&["import_from_statement"]) {
        if binds_dunder_all_import(parsed, node) {
            matches.push(node);
        }
    }
    for node in parsed.nodes_of(&["call"]) {
        if is_dunder_all_mutation_call(parsed, node) {
            matches.push(node);
        }
    }
    matches.sort_by_key(|node| (node.start_byte(), node.end_byte()));
    matches
        .into_iter()
        .map(|node| finding(parsed, node, "STR-27", Severity::Error, DUNDER_MESSAGE))
        .collect()
}

pub(crate) const BANNED_DUNDER_ALL: FileCheck = FileCheck {
    check_id: "STR-27",
    title: "Banned Python __all__",
    summary: concat!(
        "Python __all__ definitions, mutations, deletions, and imports. ",
        "Import directly from the owning module and use a leading underscore for private names."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_banned_dunder_all,
};

fn check_redundant_import_aliases(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python
        || parsed.is_test
        || parsed.path.ends_with(".pyi")
        || !parsed.text.contains("as")
    {
        return Vec::new();
    }
    let mut matches = Vec::new();
    for node in parsed.nodes_of(&["aliased_import"]) {
        let imported = node.child_by_field_name("name").map(|name| parsed.node_text(name));
        let alias = node.child_by_field_name("alias").map(|name| parsed.node_text(name));
        if let (Some(imported), Some(alias)) = (imported, alias)
            && imported == alias
        {
            matches.push(node);
        }
    }
    matches.sort_by_key(|node| (node.start_byte(), node.end_byte()));
    matches
        .into_iter()
        .map(|node| {
            let name = node
                .child_by_field_name("name")
                .map(|name| parsed.node_text(name))
                .unwrap_or("");
            finding(
                parsed,
                node,
                "STR-28",
                Severity::Error,
                format!(
                    "Redundant Python import alias '{name} as {name}' is banned; drop the redundant alias and import directly from the owning module"
                ),
            )
        })
        .collect()
}

pub(crate) const REDUNDANT_IMPORT_ALIASES: FileCheck = FileCheck {
    check_id: "STR-28",
    title: "Redundant Python Import Aliases",
    summary: concat!(
        "Redundant Python self-aliases (import x as x, from m import x as x) used as PEP 484 re-export markers. ",
        "Tests and .pyi stubs are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_redundant_import_aliases,
};

const BARREL_MESSAGE: &str =
    "Pure Python re-export module is banned; remove the barrel and import directly from the owning modules";

fn barrel_exempt(parsed: &ParsedFile) -> bool {
    parsed.path == "__init__.py"
        || parsed.path.ends_with("/__init__.py")
        || parsed.path.ends_with("\\__init__.py")
        || parsed.path.ends_with(".pyi")
        || parsed.is_test
        || migration_exempt(parsed)
}

fn check_reexport_barrels(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python
        || barrel_exempt(parsed)
        || !parsed.text.contains("from")
        || !parsed.text.contains("import")
    {
        return Vec::new();
    }
    let mut statements: Vec<Node<'_>> = children(parsed.root())
        .into_iter()
        .filter(|node| {
            let kind = unwrap_expression(*node).kind();
            kind != "comment" && kind != "pass_statement"
        })
        .collect();
    if statements.first().is_some_and(|node| is_docstring_statement(*node)) {
        statements.remove(0);
    }
    if statements.is_empty()
        || statements.iter().any(|node| {
            !matches!(
                unwrap_expression(*node).kind(),
                "import_statement" | "import_from_statement" | "future_import_statement"
            )
        })
    {
        return Vec::new();
    }
    let Some(first_from_import) = statements
        .into_iter()
        .map(unwrap_expression)
        .find(|node| node.kind() == "import_from_statement" && !is_future_import(parsed, *node))
    else {
        return Vec::new();
    };
    vec![finding(
        parsed,
        first_from_import,
        "STR-29",
        Severity::Error,
        BARREL_MESSAGE,
    )]
}

pub(crate) const REEXPORT_BARRELS: FileCheck = FileCheck {
    check_id: "STR-29",
    title: "Python Re-Export Barrel Modules",
    summary: concat!(
        "Named Python .py modules whose only executable statements are imports, including at least one from-import. ",
        "__init__.py (covered by STR-20), .pyi stubs, tests, and migration directories are exempt."
    ),
    languages: CheckLanguages::PythonOnly,
    run: check_reexport_barrels,
};

static FORMAT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:#|;)\s*(?:fmt\s*:\s*(?:off|skip)|yapf\s*:\s*disable)\b").expect("valid formatter bypass regex")
});
static NOQA: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)#\s*(?:(?:ruff|flake8)\s*:\s*)?noqa\b([^#;]*)").expect("valid noqa regex"));
static CODE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)[A-Z]+\d+\b").expect("valid rule code regex"));

fn bypass(comment: &str) -> Option<&'static str> {
    if FORMAT.is_match(comment) {
        return Some("remove the formatter bypass and format the code");
    }
    for captures in NOQA.captures_iter(comment) {
        let suffix = captures.get(1).map_or("", |match_| match_.as_str()).trim();
        let Some(after_colon) = suffix.strip_prefix(':') else {
            return Some("replace blanket noqa with a targeted rule code or fix the violation");
        };
        let code = after_colon.trim();
        if !CODE.find(code).is_some_and(|match_| match_.start() == 0) {
            return Some("replace blanket noqa with a targeted rule code or fix the violation");
        }
        if CODE
            .find_iter(&suffix.to_uppercase())
            .any(|match_| match_.as_str() == "E501")
        {
            return Some("split the line instead of suppressing E501");
        }
    }
    None
}

fn check_bypasses(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.language != Language::Python {
        return Vec::new();
    }
    parsed
        .nodes_of(&["comment"])
        .into_iter()
        .filter_map(|node| {
            bypass(parsed.node_text(node)).map(|message| finding(parsed, node, "STR-30", Severity::Error, message))
        })
        .collect()
}

pub(crate) const BYPASSES: FileCheck = FileCheck {
    check_id: "STR-30",
    title: "Python Formatter and Linter Bypasses",
    summary: "Python fmt: off, fmt: skip, yapf: disable, blanket noqa and E501 suppressions, including Ruff and Flake8 directives.",
    languages: CheckLanguages::PythonOnly,
    run: check_bypasses,
};
