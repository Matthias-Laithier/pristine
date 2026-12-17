use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::core::placement::common::{base_name, finding, parent_parts};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::imports::paths::splitext;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::compact_str;
use crate::syntax::python_calls::{import_bindings, keyword_values, positional_arguments};
use crate::syntax::python_strings::is_constant_string;
use crate::syntax::{Language, ParsedFile, line_of, named_children};

const CHECK_ID: &str = "STR-14";
const PATHS_NAME: &str = "paths";
const MODULE_BINDING: &str = "*";
const MOVE_FIX: &str = "move filesystem path construction into a canonical paths module (paths.py/paths.ts or paths/)";
const TRIVIAL_LITERALS: &[&str] = &["", ".", ".."];
const PYTHON_PATH_CALLS: &[&str] = &["pathlib.Path", "os.path.join", "os.path.abspath", "os.path.expanduser"];
const PY_IMPORT_MODS: &[&str] = &["pathlib", "os", "os.path", "builtins"];
const SCRIPT_PATH_METHODS: &[&str] = &["join", "resolve"];
const PATH_MODULES: &[&str] = &[
    "path",
    "node:path",
    "path/posix",
    "node:path/posix",
    "path/win32",
    "node:path/win32",
];
const SCRIPT_PATH_ANCHORS: &[&str] = &["__dirname", "__filename", "import.meta.dirname", "import.meta.filename"];

static EXEMPT_PATH: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"paths|alembic|migrat|\.d\.ts|\.config\.")
        .case_insensitive(true)
        .build()
        .expect("path exemption regex")
});
static OPEN_WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\bopen\b").expect("open word regex"));

fn suffixes(target: &str) -> &'static [&'static str] {
    match target {
        "pathlib" => &[".Path"],
        "os" => &[".path.join", ".path.abspath", ".path.expanduser"],
        "os.path" => &[".join", ".abspath", ".expanduser"],
        "builtins" => &[".open"],
        MODULE_BINDING => &[
            ".join",
            ".resolve",
            ".posix.join",
            ".posix.resolve",
            ".win32.join",
            ".win32.resolve",
        ],
        "posix" | "win32" => &[".join", ".resolve"],
        _ => &[],
    }
}

fn is_statically_exempt(parsed: &ParsedFile) -> bool {
    if !EXEMPT_PATH.is_match(&parsed.path) {
        return false;
    }
    let name = base_name(&parsed.path);
    if splitext(name).0 == PATHS_NAME || name.ends_with(".d.ts") || name.to_lowercase().contains(".config.") {
        return true;
    }
    parent_parts(&parsed.path).into_iter().any(|part| {
        let part = part.to_lowercase();
        part == PATHS_NAME || matches!(part.as_str(), "alembic" | "migrate") || part.contains("migration")
    })
}

fn is_contract_path_file(path: &str) -> bool {
    let Ok(contract) = load_contract(Some(Path::new(path))) else {
        return false;
    };
    let relative = contract_relative(path, contract.root_dir.as_deref());
    contract
        .path_files
        .iter()
        .any(|pattern| matches_glob(&relative, pattern))
}

fn decode_escapes(content: &str) -> Option<String> {
    if !content.contains('\\') {
        return Some(content.to_string());
    }
    let chars: Vec<char> = content.chars().collect();
    let mut output = String::with_capacity(content.len());
    let mut index = 0;
    while index < chars.len() {
        if chars[index] != '\\' {
            output.push(chars[index]);
            index += 1;
            continue;
        }
        index += 1;
        let Some(&escaped) = chars.get(index) else {
            output.push('\\');
            break;
        };
        index += 1;
        match escaped {
            '\n' => {}
            'n' => output.push('\n'),
            't' => output.push('\t'),
            'r' => output.push('\r'),
            'a' => output.push('\x07'),
            'b' => output.push('\x08'),
            'f' => output.push('\x0c'),
            'v' => output.push('\x0b'),
            '\\' => output.push('\\'),
            '\'' => output.push('\''),
            '"' => output.push('"'),
            'x' | 'u' | 'U' => {
                let count = match escaped {
                    'x' => 2,
                    'u' => 4,
                    _ => 8,
                };
                if index + count > chars.len() {
                    return None;
                }
                let digits: String = chars[index..index + count].iter().collect();
                let value = u32::from_str_radix(&digits, 16).ok()?;
                output.push(char::from_u32(value)?);
                index += count;
            }
            '0'..='7' => {
                let mut value = escaped.to_digit(8)?;
                let mut count = 1;
                while count < 3
                    && let Some(next) = chars.get(index)
                    && let Some(digit) = next.to_digit(8)
                {
                    value = value * 8 + digit;
                    index += 1;
                    count += 1;
                }
                output.push(char::from_u32(value)?);
            }
            other => {
                output.push('\\');
                output.push(other);
            }
        }
    }
    Some(output)
}

fn py_str(parsed: &ParsedFile, node: Node<'_>) -> Option<String> {
    if !is_constant_string(node) {
        return None;
    }
    if node.kind() == "concatenated_string" {
        let mut value = String::new();
        for child in named_children(node) {
            value.push_str(&py_str(parsed, child)?);
        }
        return Some(value);
    }
    if node.kind() != "string" {
        return None;
    }
    let raw = parsed.node_text(node);
    let quote_index = raw.find(['\'', '"'])?;
    let prefix = &raw[..quote_index];
    if prefix.bytes().any(|byte| matches!(byte, b'b' | b'B' | b'f' | b'F')) {
        return None;
    }
    let quote = raw.as_bytes()[quote_index];
    let rest = &raw[quote_index..];
    let triple = rest.len() >= 3 && rest.as_bytes()[1] == quote && rest.as_bytes()[2] == quote;
    let delimiter = if triple { 3 } else { 1 };
    if rest.len() < delimiter * 2
        || !rest.as_bytes()[rest.len() - delimiter..]
            .iter()
            .all(|byte| *byte == quote)
    {
        return None;
    }
    let content = &rest[delimiter..rest.len() - delimiter];
    if prefix.bytes().any(|byte| matches!(byte, b'r' | b'R')) {
        Some(content.to_string())
    } else {
        decode_escapes(content)
    }
}

fn expand_bindings(bindings: &HashMap<String, String>, direct: &[&str], keys: &[&str]) -> FxHashSet<String> {
    let mut targets = FxHashSet::default();
    for (local, target) in bindings {
        if direct.contains(&target.as_str()) {
            targets.insert(local.clone());
        }
        if keys.contains(&target.as_str()) {
            for extension in suffixes(target) {
                targets.insert(format!("{local}{extension}"));
            }
        }
    }
    targets
}

fn matching_calls<'a>(
    parsed: &'a ParsedFile,
    calls: Vec<Node<'a>>,
    targets: &FxHashSet<String>,
) -> Vec<(Node<'a>, String, Vec<Node<'a>>)> {
    let mut matched = Vec::new();
    for node in calls {
        let Some(function) = node.child_by_field_name("function") else {
            continue;
        };
        if !matches!(function.kind(), "identifier" | "attribute" | "member_expression") {
            continue;
        }
        let text = parsed.node_text(function);
        let callee = if function.kind() == "identifier" {
            text.to_string()
        } else {
            compact_str(text).into_owned()
        };
        if targets.contains(&callee)
            && let Some(arguments) = node.child_by_field_name("arguments")
        {
            matched.push((node, callee, named_children(arguments)));
        }
    }
    matched
}

fn hardcoded_py_args(arguments: &[Node<'_>], parsed: &ParsedFile, is_path: bool) -> bool {
    let positional = positional_arguments(arguments);
    if is_path {
        return positional.into_iter().any(|argument| {
            (argument.kind() == "identifier" && parsed.node_text(argument) == "__file__")
                || py_str(parsed, argument).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str()))
        });
    }
    let target = positional
        .first()
        .copied()
        .or_else(|| keyword_values(&parsed.text, arguments).get("file").copied());
    target.is_some_and(|target| py_str(parsed, target).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str())))
}

fn has_py_path_import(parsed: &ParsedFile) -> bool {
    for statement in parsed.nodes_of(&["import_from_statement"]) {
        if statement
            .child_by_field_name("module_name")
            .is_some_and(|module| PY_IMPORT_MODS.contains(&parsed.node_text(module)))
        {
            return true;
        }
    }
    parsed
        .nodes_of(&["import_statement"])
        .into_iter()
        .flat_map(|statement| parsed.child_nodes_by_field(statement, "name"))
        .any(|name| {
            let text = parsed.node_text(name);
            let head = text.split('.').next().unwrap_or("").split(' ').next().unwrap_or("");
            PY_IMPORT_MODS.contains(&head)
        })
}

fn python_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let calls = parsed.nodes_of(&["call"]);
    if calls.is_empty() {
        return Vec::new();
    }
    let mut path_targets = FxHashSet::default();
    let mut open_targets = FxHashSet::default();
    if has_py_path_import(parsed) {
        let bindings = import_bindings(parsed);
        path_targets = expand_bindings(&bindings, PYTHON_PATH_CALLS, &["pathlib", "os", "os.path"]);
        open_targets = expand_bindings(&bindings, &["builtins.open"], &["builtins"]);
    }
    if parsed.text.contains("open") && (parsed.text.contains("open(") || OPEN_WORD.is_match(&parsed.text)) {
        open_targets.extend(["open".to_string(), "builtins.open".to_string()]);
    }
    let targets: FxHashSet<String> = path_targets.union(&open_targets).cloned().collect();
    if targets.is_empty() {
        return Vec::new();
    }
    matching_calls(parsed, calls, &targets)
        .into_iter()
        .filter(|(_, callee, arguments)| hardcoded_py_args(arguments, parsed, path_targets.contains(callee)))
        .map(|(node, callee, _)| {
            finding(
                &parsed.path,
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!("hardcoded filesystem path in '{callee}(...)'; {MOVE_FIX}"),
            )
        })
        .collect()
}

fn script_str(parsed: &ParsedFile, node: Option<Node<'_>>) -> Option<String> {
    let node = node?;
    if !matches!(node.kind(), "string" | "template_string") {
        return None;
    }
    if node.kind() == "template_string"
        && named_children(node)
            .into_iter()
            .any(|child| child.kind() == "template_substitution")
    {
        return None;
    }
    let text = parsed.node_text(node);
    (text.len() >= 2).then(|| text[1..text.len() - 1].to_string())
}

fn clause_bindings(clause: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    let mut bindings = Vec::new();
    for child in named_children(clause) {
        if matches!(child.kind(), "identifier" | "namespace_import") {
            let local = named_children(child).first().copied().unwrap_or(child);
            bindings.push((parsed.node_text(local).to_string(), MODULE_BINDING.to_string()));
        }
        if child.kind() == "named_imports" {
            for specifier in named_children(child) {
                let name = specifier
                    .child_by_field_name("name")
                    .map(|node| parsed.node_text(node))
                    .unwrap_or("");
                let local = specifier
                    .child_by_field_name("alias")
                    .map(|node| parsed.node_text(node))
                    .unwrap_or(name);
                bindings.push((local.to_string(), name.to_string()));
            }
        }
    }
    bindings
}

fn script_bindings(node: Node<'_>, parsed: &ParsedFile) -> Vec<(String, String)> {
    if node.kind() == "import_statement" {
        let clause = named_children(node)
            .into_iter()
            .find(|child| child.kind() == "import_clause");
        if let Some(clause) = clause
            && script_str(parsed, node.child_by_field_name("source"))
                .is_some_and(|source| PATH_MODULES.contains(&source.as_str()))
        {
            return clause_bindings(clause, parsed);
        }
        return Vec::new();
    }
    let Some(value) = node.child_by_field_name("value") else {
        return Vec::new();
    };
    if value.kind() != "call_expression"
        || value
            .child_by_field_name("function")
            .map(|function| parsed.node_text(function))
            != Some("require")
    {
        return Vec::new();
    }
    let Some(arguments) = value.child_by_field_name("arguments") else {
        return Vec::new();
    };
    let args = named_children(arguments);
    if args.is_empty()
        || !script_str(parsed, args.first().copied()).is_some_and(|source| PATH_MODULES.contains(&source.as_str()))
    {
        return Vec::new();
    }
    let target = node.child_by_field_name("name").unwrap_or(node);
    let mut bindings = Vec::new();
    if target.kind() == "identifier" {
        bindings.push((parsed.node_text(target).to_string(), MODULE_BINDING.to_string()));
    }
    if target.kind() == "object_pattern" {
        for item in named_children(target) {
            let key = item
                .child_by_field_name("key")
                .map(|node| parsed.node_text(node))
                .unwrap_or_else(|| parsed.node_text(item));
            let value = item
                .child_by_field_name("value")
                .map(|node| parsed.node_text(node))
                .unwrap_or_else(|| parsed.node_text(item));
            bindings.push((value.to_string(), key.to_string()));
        }
    }
    bindings
}

fn script_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let calls = parsed.nodes_of(&["call_expression"]);
    if calls.is_empty() {
        return Vec::new();
    }
    let kinds: &[&str] = if parsed.text.contains("require") {
        &["import_statement", "variable_declarator"]
    } else {
        &["import_statement"]
    };
    let mut bindings = HashMap::new();
    for node in parsed.nodes_of(kinds) {
        for (local, target) in script_bindings(node, parsed) {
            bindings.insert(local, target);
        }
    }
    let targets = expand_bindings(&bindings, SCRIPT_PATH_METHODS, &[MODULE_BINDING, "posix", "win32"]);
    if targets.is_empty() {
        return Vec::new();
    }
    matching_calls(parsed, calls, &targets)
        .into_iter()
        .filter(|(_, _, arguments)| {
            arguments.iter().any(|argument| {
                script_str(parsed, Some(*argument)).is_some_and(|value| !TRIVIAL_LITERALS.contains(&value.as_str()))
                    || SCRIPT_PATH_ANCHORS.contains(&compact_str(parsed.node_text(*argument)).as_ref())
            })
        })
        .map(|(node, callee, _)| {
            finding(
                &parsed.path,
                line_of(node),
                CHECK_ID,
                Severity::Error,
                format!("hardcoded filesystem path in '{callee}(...)'; {MOVE_FIX}"),
            )
        })
        .collect()
}

pub(crate) fn check_path_ownership(parsed: &ParsedFile) -> Vec<Finding> {
    let script_candidate = parsed.language.is_script()
        && parsed.text.contains("path")
        && (parsed.text.contains("join") || parsed.text.contains("resolve"));
    if (parsed.language != Language::Python && !script_candidate) || parsed.is_test || is_statically_exempt(parsed) {
        return Vec::new();
    }
    let findings = if parsed.language == Language::Python {
        python_findings(parsed)
    } else {
        script_findings(parsed)
    };
    if !findings.is_empty() && is_contract_path_file(&parsed.path) {
        Vec::new()
    } else {
        findings
    }
}

pub(crate) const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Canonical Filesystem Paths",
    summary: "Hardcoded filesystem path literals or __file__/__dirname anchors passed to pathlib, os.path, open, or JS/TS path.join/path.resolve outside a canonical paths module (paths.*, paths/, or contract path_files). Variable-only path calls, tests, migrations, and .d.ts files are exempt.",
    languages: CheckLanguages::All,
    run: check_path_ownership,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::core::placement::common::test_support::{TempRepo, parse};

    #[test]
    fn flags_python_paths_anchors_and_open_but_not_variables() {
        let source = concat!(
            "import os\n",
            "from pathlib import Path, PurePosixPath\n",
            "a = Path(\".env\")\n",
            "b = PurePosixPath(\"/etc/app.conf\")\n",
            "c = Path(__file__)\n",
            "d = os.path.join(base, \"data/users.json\")\n",
            "e = os.path.abspath(__file__)\n",
            "f = os.path.expanduser(\"~/.config/app\")\n",
            "g = open(\"data/report.csv\", \"r\")\n",
            "h = open(file=\"secret.key\")\n",
            "i = Path(user_path)\n",
            "j = os.path.join(base, name)\n",
            "k = open(target, \"rb\")\n",
        );
        let findings = check_path_ownership(&parse("src/app.py", source, Language::Python));
        let lines: Vec<usize> = findings.iter().map(|finding| finding.line).collect();
        assert_eq!(lines, [3, 5, 6, 7, 8, 9, 10]);
        assert!(findings.iter().all(|finding| finding.severity == Severity::Error));
    }

    #[test]
    fn flags_script_paths_require_and_namespaces() {
        let source = concat!(
            "import path from \"node:path\";\n",
            "import { join as joinPath } from \"path\";\n",
            "const a = path.join(__dirname, \"data.json\");\n",
            "const b = path.resolve(\"/etc/app.conf\");\n",
            "const c = joinPath(import.meta.dirname, name);\n",
            "const d = path.join(base, name);\n",
            "const e = path.posix.join(\"etc\", \"app.conf\");\n",
        );
        let findings = check_path_ownership(&parse("src/app.ts", source, Language::TypeScript));
        assert_eq!(
            findings.iter().map(|finding| finding.line).collect::<Vec<_>>(),
            [3, 4, 5, 7]
        );

        let required = parse(
            "src/build.js",
            "const { resolve } = require(\"node:path\");\nconst out = resolve(\"dist/bundle.js\");\n",
            Language::JavaScript,
        );
        assert_eq!(check_path_ownership(&required)[0].line, 2);
    }

    #[test]
    fn exempts_canonical_paths_tests_migrations_and_declarations() {
        for path in [
            "src/paths.py",
            "src/paths/files.py",
            "tests/test_app.py",
            "conftest.py",
            "migrations/0001_initial.py",
            "alembic/env.py",
        ] {
            let parsed = parse(path, "from pathlib import Path\nP = Path(\".env\")\n", Language::Python);
            assert!(check_path_ownership(&parsed).is_empty(), "{path}");
        }
        for path in [
            "src/paths.ts",
            "src/paths/index.ts",
            "src/types.d.ts",
            "src/app.test.ts",
        ] {
            let parsed = parse(
                path,
                "import path from \"node:path\";\nexport const p = path.join(__dirname, \".env\");\n",
                Language::TypeScript,
            );
            assert!(check_path_ownership(&parsed).is_empty(), "{path}");
        }
    }

    #[test]
    fn ignores_array_join_without_a_path_import() {
        let parsed = parse(
            "src/format.ts",
            "const path = [\"a\", \"b\"];\nconst joined = path.join(\"/\");\n",
            Language::TypeScript,
        );
        assert!(check_path_ownership(&parsed).is_empty());
    }

    #[test]
    fn allows_variable_only_and_trivial_literals() {
        let source = concat!(
            "import os\n",
            "from pathlib import Path\n",
            "a = Path(user_path)\n",
            "b = Path(\"\")\n",
            "c = Path(\".\")\n",
            "d = Path(\"..\")\n",
            "e = os.path.join(base, name)\n",
            "f = os.path.join(base, \".\")\n",
            "g = open(target, \"rb\")\n",
            "h = a.open(\"rb\")\n",
            "i = open(\".\")\n",
        );
        assert!(check_path_ownership(&parse("src/app.py", source, Language::Python)).is_empty());
    }

    #[test]
    fn exempts_contract_path_files() {
        let repo = TempRepo::new("path-contract");
        repo.write("pristine.toml", "path_files = [\"src/config/locations.py\"]\n");
        let code = "from pathlib import Path\nENV_PATH = Path(\".env\")\n";
        repo.write("src/config/locations.py", code);
        repo.write("src/config/other.py", code);
        let allowed = format!("{}/src/config/locations.py", repo.root());
        let blocked = format!("{}/src/config/other.py", repo.root());
        assert!(check_path_ownership(&parse(&allowed, code, Language::Python)).is_empty());
        let findings = check_path_ownership(&parse(&blocked, code, Language::Python));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 2);
    }
}
