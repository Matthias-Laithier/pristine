use std::borrow::Cow;
use std::collections::BTreeMap;

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::{ParsedFile, parsing::function_name};

use super::super::structural::FunctionBody;
use super::shapes::{
    ShapeTable, content_fingerprint, long_script_functions, long_script_functions_in_tree, remember_exact_key,
    serialize_body_key, table_for,
};
use super::source::{self, ScriptSource};

pub fn extract_script_clone_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    if parsed.text.is_empty() {
        return Vec::new();
    }
    let table = table_for(parsed.language);
    let longs = sorted_longs(long_script_functions(parsed, table));
    if longs.is_empty() {
        return Vec::new();
    }
    let fingerprint = content_fingerprint(parsed.bytes());
    script_body_records(&longs, parsed.bytes(), table, &parsed.text, fingerprint)
}

pub fn script_groups(paths: &[&str], outcomes: &FxHashMap<String, Outcome>) -> (Vec<Vec<FunctionBody>>, Vec<Finding>) {
    let (values, failures) = source::collect_results(paths, outcomes, "STR-10", records_for);
    let mut by_shape: BTreeMap<&str, Vec<(&str, usize, &str)>> = BTreeMap::new();
    for (path, records) in &values {
        collect_records(records, path, &mut by_shape);
    }
    (groups_from(by_shape), failures)
}

fn records_from_source(source: &ScriptSource) -> Vec<CloneBlockRecord> {
    let table = source.table();
    let longs = sorted_longs(long_script_functions_in_tree(source.root(), table));
    if longs.is_empty() {
        return Vec::new();
    }
    let fingerprint = content_fingerprint(source.bytes());
    script_body_records(&longs, source.bytes(), table, &source.text, fingerprint)
}

fn records_for<'a>(path: &str, outcome: Option<&'a Outcome>) -> Result<Cow<'a, [CloneBlockRecord]>, String> {
    if let Some(Outcome::Checked(checked)) = outcome {
        return Ok(Cow::Borrowed(checked.clone_blocks.as_slice()));
    }
    match source::load(path, outcome)? {
        Some(found) => Ok(Cow::Owned(records_from_source(&found))),
        None => Ok(Cow::Borrowed(&[])),
    }
}

fn script_body_records(
    longs: &[(Node<'_>, Node<'_>)],
    content: &[u8],
    table: &'static ShapeTable,
    text: &str,
    fingerprint: u64,
) -> Vec<CloneBlockRecord> {
    longs
        .iter()
        .map(|(function, body)| {
            let hash = serialize_body_key(*body, content, table);
            let span = (body.start_byte() as u32, body.end_byte() as u32);
            remember_exact_key(table, fingerprint, span, hash.clone());
            (
                function.start_position().row + 1,
                format!("{hash}:{}", function_name(text, *function)),
            )
        })
        .collect()
}

fn sorted_longs<'a>(mut longs: Vec<(Node<'a>, Node<'a>)>) -> Vec<(Node<'a>, Node<'a>)> {
    if longs.len() > 1 {
        longs.sort_by_key(|(function, _)| (function.start_byte(), std::cmp::Reverse(function.end_byte())));
    }
    longs
}

fn collect_records<'a>(
    records: &'a [CloneBlockRecord],
    path: &'a str,
    by_shape: &mut BTreeMap<&'a str, Vec<(&'a str, usize, &'a str)>>,
) {
    for (line, key) in records.iter() {
        let (shape, name) = key.split_once(':').unwrap_or((key.as_str(), ""));
        by_shape.entry(shape).or_default().push((path, *line, name));
    }
}

fn groups_from(by_shape: BTreeMap<&str, Vec<(&str, usize, &str)>>) -> Vec<Vec<FunctionBody>> {
    let mut groups = Vec::new();
    for (shape, mut members) in by_shape {
        if members.len() <= 1 {
            continue;
        }
        members.sort_by(|left, right| (left.0, left.1).cmp(&(right.0, right.1)));
        groups.push(
            members
                .into_iter()
                .map(|(path, line, name)| FunctionBody {
                    path: path.to_string(),
                    line,
                    name: name.to_string(),
                    shape: shape.to_string(),
                })
                .collect(),
        );
    }
    groups
}
