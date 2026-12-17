//! STR-10 JS/TS clone extraction and grouping.

use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::files::classification::is_generated;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::{Language, ParsedFile, parse_file, parsing::function_name};

use super::io;
use super::script_shapes::{ShapeTable, collect_script_functions, long_script_bodies, serialize_body, table_for};
use super::structural::sha256_hex;

pub const SYNTAX_RECOVERY_REASON: &str = "clone extraction could not parse JS/TS without syntax recovery";
pub const SCRIPT_LANGUAGE_NAMES: &[&str] = &["javascript", "typescript", "tsx"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptBody {
    pub path: String,
    pub line: usize,
    pub name: String,
    pub shape: String,
}

pub fn is_parse_failure(reason: &str) -> bool {
    SCRIPT_LANGUAGE_NAMES
        .iter()
        .any(|language| reason == format!("could not parse as {language}: the parser recovered from a syntax error"))
}

pub fn script_body_records(
    longs: &[(Node<'_>, Node<'_>)],
    content: &[u8],
    table: &ShapeTable,
    text: &str,
) -> Vec<CloneBlockRecord> {
    longs
        .iter()
        .map(|(function, body)| {
            let serialized = serialize_body(*body, content, table);
            let hash = sha256_hex(&serialized);
            (
                function.start_position().row + 1,
                format!("{hash}:{}", function_name(text, *function)),
            )
        })
        .collect()
}

/// Extracted `clone_blocks` for one parsed script file, matching the isolated
/// worker (`full_count=false`).
pub fn extract_script_clone_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    records_from_tree(parsed.language, parsed.root(), &parsed.text)
}

/// Records for an already parsed tree; `language` selects the shape table.
pub fn records_from_tree(language: Language, root: Node<'_>, text: &str) -> Vec<CloneBlockRecord> {
    if text.is_empty() {
        return Vec::new();
    }
    let table = table_for(language);
    let functions = collect_script_functions(root);
    let mut longs = long_script_bodies(&functions, table, false);
    if longs.len() > 1 {
        longs.sort_by_key(|(function, _)| (function.start_byte(), std::cmp::Reverse(function.end_byte())));
    }
    script_body_records(&longs, text.as_bytes(), table, text)
}

enum PathResult {
    Records(Vec<CloneBlockRecord>),
    Failure(String),
}

fn decode_blocks(records: &[CloneBlockRecord]) -> Vec<(usize, String, String)> {
    records
        .iter()
        .map(|(line, key)| {
            let (shape, name) = key.split_once(':').unwrap_or((key.as_str(), ""));
            (*line, name.to_string(), shape.to_string())
        })
        .collect()
}

fn script_result(path: &str, outcome: Option<&Outcome>) -> PathResult {
    if let Some(Outcome::Checked(checked)) = outcome {
        return PathResult::Records(checked.clone_blocks.clone());
    }
    if let Some(Outcome::Skipped(reason)) = outcome
        && reason == "generated file"
        && io::has_generated_header(path)
    {
        return PathResult::Records(Vec::new());
    }
    if let Some(Outcome::Unchecked(reason)) = outcome
        && is_parse_failure(reason)
    {
        return PathResult::Failure(SYNTAX_RECOVERY_REASON.to_string());
    }
    let raw = match std::fs::read(path) {
        Ok(raw) => raw,
        Err(error) => return PathResult::Failure(format!("clone extraction failed: {error}")),
    };
    if raw.is_empty() {
        return PathResult::Records(Vec::new());
    }
    let text = match String::from_utf8(raw) {
        Ok(text) => text,
        Err(error) => String::from_utf8_lossy(error.as_bytes()).into_owned(),
    };
    if is_generated(&text) {
        return PathResult::Records(Vec::new());
    }
    let Some(language) = Language::from_path(std::path::Path::new(path)) else {
        return PathResult::Failure("clone extraction has no JS/TS grammar for this path".to_string());
    };
    // Parse through `parse_file` so constructs that need the compatibility retry
    // (`export type *`, `typeof import(...)`, JSX entities) do not surface as
    // false verification gaps.
    let Ok(parsed) = parse_file(path.to_string(), text, language, false) else {
        return PathResult::Failure("clone extraction failed: the parser returned no tree".to_string());
    };
    if parsed.root().has_error() {
        return PathResult::Failure(SYNTAX_RECOVERY_REASON.to_string());
    }
    PathResult::Records(records_from_tree(language, parsed.root(), &parsed.text))
}

/// Groups identical script bodies across files.
pub fn script_groups(paths: &[String], outcomes: &FxHashMap<String, Outcome>) -> (Vec<Vec<ScriptBody>>, Vec<Finding>) {
    if paths.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut results: Vec<(String, PathResult)> = paths
        .par_iter()
        .map(|path| (path.clone(), script_result(path, outcomes.get(path))))
        .collect();
    results.sort_by(|left, right| left.0.cmp(&right.0));
    let sorted = results;
    let mut by_shape: BTreeMap<String, Vec<(String, usize, String)>> = BTreeMap::new();
    let mut failures = Vec::new();
    for (path, result) in sorted {
        match result {
            PathResult::Failure(reason) => {
                failures.push(Finding::verification(path, 1, "STR-10", Severity::Error, reason))
            }
            PathResult::Records(records) => {
                if records.is_empty() {
                    continue;
                }
                for (line, name, shape) in decode_blocks(&records) {
                    by_shape.entry(shape).or_default().push((path.clone(), line, name));
                }
            }
        }
    }
    let mut groups = Vec::new();
    for (shape, mut members) in by_shape {
        if members.len() <= 1 {
            continue;
        }
        members.sort_by(|left, right| (left.0.as_str(), left.1).cmp(&(right.0.as_str(), right.1)));
        groups.push(
            members
                .into_iter()
                .map(|(path, line, name)| ScriptBody {
                    path,
                    line,
                    name,
                    shape: shape.clone(),
                })
                .collect::<Vec<_>>(),
        );
    }
    (groups, failures)
}

pub fn other_members(group: &[ScriptBody], reported: &ScriptBody) -> String {
    group
        .iter()
        .filter(|body| !std::ptr::eq(*body, reported))
        .map(|body| format!("{} at {}:{}", body.name, body.path, body.line))
        .collect::<Vec<_>>()
        .join(", ")
}

pub fn is_reported<'a>(group: &'a [ScriptBody], checked: &rustc_hash::FxHashSet<String>) -> Option<&'a ScriptBody> {
    group.iter().find(|body| checked.contains(&body.path))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BODY: &str = "const total = order.total; const tax = total * 2; order.total = total; notify(order); save(order); return tax;";

    fn parsed(text: &str, language: Language) -> ParsedFile {
        ParsedFile::parse("a.ts".to_string(), language, text.to_string(), false).expect("parse")
    }

    #[test]
    fn functions_and_arrows_with_identical_trees_produce_equal_hashes() {
        let first = extract_script_clone_blocks(&parsed(
            &format!("export function settle(order) {{ {BODY} }}\n"),
            Language::TypeScript,
        ));
        let second = extract_script_clone_blocks(&parsed(
            &format!("export const finish = (order) => {{ {BODY} }};\n"),
            Language::TypeScript,
        ));
        assert_eq!(first.len(), 1);
        assert_eq!(second.len(), 1);
        let (first_line, first_key) = &first[0];
        let (second_line, second_key) = &second[0];
        assert_eq!(*first_line, 1);
        assert_eq!(*second_line, 1);
        assert_eq!(
            first_key.split_once(':').expect("hash name").0,
            second_key.split_once(':').expect("hash name").0
        );
        assert!(first_key.ends_with(":settle"));
        assert!(second_key.ends_with(":finish"));
    }

    #[test]
    fn renamed_or_reordered_syntax_is_not_an_exact_clone() {
        let base = format!("export function settle(order) {{ {BODY} }}\n");
        let renamed = base.replace("total", "sum");
        let hashes: Vec<String> = [base, renamed]
            .iter()
            .map(|text| {
                extract_script_clone_blocks(&parsed(text, Language::TypeScript))[0]
                    .1
                    .split_once(':')
                    .expect("hash")
                    .0
                    .to_string()
            })
            .collect();
        assert_ne!(hashes[0], hashes[1]);
    }

    #[test]
    fn short_bodies_are_skipped() {
        let short = "export function settle(order) { return order.total; }\n";
        assert!(extract_script_clone_blocks(&parsed(short, Language::TypeScript)).is_empty());
    }

    #[test]
    fn grouping_reports_one_group_per_shape() {
        let directory = std::env::temp_dir().join(format!("pristine-script-clones-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&directory);
        std::fs::create_dir_all(&directory).expect("temp");
        let base = directory.to_string_lossy().into_owned();
        let first = format!("{base}/invoice.ts");
        let second = format!("{base}/orders.ts");
        std::fs::write(&first, format!("export function settle(order) {{ {BODY} }}\n")).expect("write");
        std::fs::write(&second, format!("export const finish = (order) => {{ {BODY} }};\n")).expect("write");
        let outcomes = FxHashMap::default();
        let (groups, failures) = script_groups(&[first, second], &outcomes);
        assert!(failures.is_empty());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].len(), 2);
        assert_eq!(groups[0][0].name, "settle");
        let _ = std::fs::remove_dir_all(&directory);
    }
}
