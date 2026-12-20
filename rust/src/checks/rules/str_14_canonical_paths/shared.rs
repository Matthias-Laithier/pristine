use std::collections::HashMap;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};
use rustc_hash::FxHashSet;
use tree_sitter::{Node, TreeCursor};

use crate::checks::core::placement::common::{base_name, finding, parent_parts};
use crate::contract::{contract_relative, load_contract, matches_glob};
use crate::imports::paths::splitext;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::ParsedFile;
use crate::syntax::named_children;
use crate::syntax::parsing::compact_str;

pub(super) const CHECK_ID: &str = "STR-14";
pub(super) const MODULE_BINDING: &str = "*";
pub(super) const MOVE_FIX: &str =
    "move filesystem path construction into a canonical paths module (paths.py/paths.ts or paths/)";
pub(super) const TRIVIAL_LITERALS: &[&str] = &["", ".", ".."];
const PATHS_NAME: &str = "paths";

static EXEMPT_PATH: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r"paths|alembic|migrat|\.d\.ts|\.config\.")
        .case_insensitive(true)
        .build()
        .ok()
});
static OPEN_WORD: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\bopen\b").ok());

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

pub(super) fn has_open_word(text: &str) -> bool {
    OPEN_WORD.as_ref().is_some_and(|pattern| pattern.is_match(text))
}

pub(super) fn is_statically_exempt(parsed: &ParsedFile) -> bool {
    if !EXEMPT_PATH
        .as_ref()
        .is_some_and(|pattern| pattern.is_match(&parsed.path))
    {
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

pub(super) fn is_contract_path_file(path: &str) -> bool {
    let Ok(contract) = load_contract(Some(Path::new(path))) else {
        return false;
    };
    let relative = contract_relative(path, contract.root_dir.as_deref());
    contract
        .path_files
        .iter()
        .any(|pattern| matches_glob(&relative, pattern))
}

fn expand_binding(local: &str, target: &str, direct: &[&str], keys: &[&str], targets: &mut FxHashSet<String>) {
    if direct.contains(&target) {
        targets.insert(local.to_string());
    }
    if keys.contains(&target) {
        for extension in suffixes(target) {
            targets.insert(format!("{local}{extension}"));
        }
    }
}

pub(super) fn expand_bindings(bindings: &HashMap<String, String>, direct: &[&str], keys: &[&str]) -> FxHashSet<String> {
    let mut targets = FxHashSet::default();
    for (local, target) in bindings {
        expand_binding(local, target, direct, keys, &mut targets);
    }
    targets
}

fn matching_call<'a>(
    parsed: &'a ParsedFile,
    node: Node<'a>,
    targets: &FxHashSet<String>,
) -> Option<(Node<'a>, String, Vec<Node<'a>>)> {
    let function = node.child_by_field_name("function")?;
    if !matches!(function.kind(), "identifier" | "attribute" | "member_expression") {
        return None;
    }
    let callee = compact_str(parsed.node_text(function));
    let arguments = node
        .child_by_field_name("arguments")
        .filter(|_| targets.contains(callee.as_ref()))?;
    Some((node, callee.into_owned(), named_children(arguments)))
}

pub(super) fn matching_calls<'a>(
    parsed: &'a ParsedFile,
    calls: Vec<Node<'a>>,
    targets: &FxHashSet<String>,
) -> Vec<(Node<'a>, String, Vec<Node<'a>>)> {
    calls
        .into_iter()
        .filter_map(|node| matching_call(parsed, node, targets))
        .collect()
}

pub(super) fn advance_cursor(cursor: &mut TreeCursor<'_>) -> bool {
    loop {
        if cursor.goto_next_sibling() {
            return true;
        }
        if !cursor.goto_parent() {
            return false;
        }
    }
}

pub(super) fn collect_nodes_of<'a>(parsed: &'a ParsedFile, kinds: &[&str]) -> Vec<Node<'a>> {
    let mut out = Vec::new();
    let mut cursor = parsed.tree.root_node().walk();
    loop {
        let node = cursor.node();
        if kinds.contains(&node.kind()) {
            out.push(node);
        }
        if node.child_count() > 0 && cursor.goto_first_child() {
            continue;
        }
        if !advance_cursor(&mut cursor) {
            break;
        }
    }
    out
}

pub(super) fn path_finding(parsed: &ParsedFile, node: Node<'_>, callee: &str) -> Finding {
    finding(
        &parsed.path,
        crate::syntax::line_of(node),
        CHECK_ID,
        Severity::Error,
        format!("hardcoded filesystem path in '{callee}(...)'; {MOVE_FIX}"),
    )
}
