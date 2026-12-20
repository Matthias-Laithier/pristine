use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::{ParsedFile, parsing::function_name};

use super::super::structural::{StructuralBody, decode_records, encode_record, group_structural_clones};
use super::emit::ScriptEmitter;
use super::patterns::{collect_function_locals, extract_params, qualifies_script_complexity};
use super::shapes::{
    ShapeTable, content_fingerprint, exact_body_key, long_script_functions, long_script_functions_in_tree,
    serialize_body_key, table_for,
};
use super::source::{self, ScriptSource};

pub fn extract_script_blocks(
    parsed: &ParsedFile,
    need_clones: bool,
    need_structural: bool,
) -> (Vec<CloneBlockRecord>, Vec<CloneBlockRecord>) {
    if (!need_clones && !need_structural) || parsed.text.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let table = table_for(parsed.language);
    let mut longs = long_script_functions(parsed, table);
    if longs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if longs.len() > 1 {
        longs.sort_by_key(|(function, _)| (function.start_byte(), std::cmp::Reverse(function.end_byte())));
    }
    collect_script_blocks(parsed, table, &longs, need_clones, need_structural)
}

fn collect_script_blocks(
    parsed: &ParsedFile,
    table: &'static ShapeTable,
    longs: &[(Node<'_>, Node<'_>)],
    need_clones: bool,
    need_structural: bool,
) -> (Vec<CloneBlockRecord>, Vec<CloneBlockRecord>) {
    let content = parsed.bytes();
    let mut clone_blocks = if need_clones {
        Vec::with_capacity(longs.len())
    } else {
        Vec::new()
    };
    let mut structural_blocks = Vec::new();
    for &(function, body) in longs {
        let line = function.start_position().row + 1;
        let name = function_name(&parsed.text, function);
        let exact_hash = need_clones.then(|| {
            let hash = serialize_body_key(body, content, table);
            clone_blocks.push((line, format!("{hash}:{name}")));
            hash
        });
        if need_structural
            && let Some(record) = structural_record_with_exact(function, body, content, table, name, line, exact_hash)
        {
            structural_blocks.push(record);
        }
    }
    (clone_blocks, structural_blocks)
}

fn structural_record_with_exact(
    function: Node<'_>,
    body: Node<'_>,
    content: &[u8],
    table: &'static ShapeTable,
    name: &str,
    line: usize,
    exact_hash: Option<String>,
) -> Option<CloneBlockRecord> {
    if !qualifies_script_complexity(body, table) {
        return None;
    }
    let (param_names, header) = extract_params(content, function);
    let mut emitter = ScriptEmitter::new(content, table, &header, body.end_byte() - body.start_byte());
    let params: FxHashMap<&str, usize> = param_names
        .iter()
        .enumerate()
        .map(|(index, name)| (*name, index))
        .collect();
    let locals_pool = collect_function_locals(content, body, table)
        .into_iter()
        .filter(|name| !params.contains_key(name))
        .collect();
    let scope = emitter.push_scope(params, locals_pool, None);
    emitter.emit(body, Some(scope), true, 0);
    let structural_hash = emitter.out.hash();
    let exact = exact_hash.unwrap_or_else(|| serialize_body_key(body, content, table));
    Some(encode_record(line, &structural_hash, &exact, name, &emitter.used))
}

pub fn extract_script_structural_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    let table = table_for(parsed.language);
    let longs = long_script_functions(parsed, table);
    if longs.is_empty() {
        return Vec::new();
    }
    let fingerprint = content_fingerprint(parsed.bytes());
    let extraction = Extraction {
        table,
        content: parsed.bytes(),
        text: &parsed.text,
        fingerprint,
    };
    records_for_longs(longs, &extraction)
}

pub fn script_structural_groups(
    paths: &[&str],
    outcomes: &FxHashMap<String, Outcome>,
) -> (Vec<Vec<StructuralBody>>, Vec<Finding>) {
    let (values, failures) = source::collect_results(paths, outcomes, "STR-22", bodies_for);
    let mut bodies = Vec::new();
    for (_, found) in values {
        bodies.extend(found);
    }
    (group_structural_clones(bodies), failures)
}

struct Extraction<'a> {
    table: &'static ShapeTable,
    content: &'a [u8],
    text: &'a str,
    fingerprint: u64,
}

fn records_for_source(source: &ScriptSource) -> Vec<CloneBlockRecord> {
    let table = source.table();
    let longs = long_script_functions_in_tree(source.root(), table);
    if longs.is_empty() {
        return Vec::new();
    }
    let extraction = Extraction {
        table,
        content: source.bytes(),
        text: &source.text,
        fingerprint: content_fingerprint(source.bytes()),
    };
    records_for_longs(longs, &extraction)
}

fn bodies_for(path: &str, outcome: Option<&Outcome>) -> Result<Vec<StructuralBody>, String> {
    if let Some(Outcome::Checked(checked)) = outcome {
        return Ok(decode_records(path, &checked.structural_blocks));
    }
    match source::load(path, outcome)? {
        Some(found) => Ok(decode_records(path, &records_for_source(&found))),
        None => Ok(Vec::new()),
    }
}

fn records_for_longs(mut longs: Vec<(Node<'_>, Node<'_>)>, extraction: &Extraction<'_>) -> Vec<CloneBlockRecord> {
    if longs.len() > 1 {
        longs.sort_by_key(|(function, _)| (function.start_byte(), std::cmp::Reverse(function.end_byte())));
    }
    longs
        .into_iter()
        .filter_map(|(function, body)| record_for(function, body, extraction))
        .collect()
}

fn record_for(function: Node<'_>, body: Node<'_>, extraction: &Extraction<'_>) -> Option<CloneBlockRecord> {
    let table = extraction.table;
    if !qualifies_script_complexity(body, table) {
        return None;
    }
    let (param_names, header) = extract_params(extraction.content, function);
    let mut emitter = ScriptEmitter::new(extraction.content, table, &header, body.end_byte() - body.start_byte());
    let params: FxHashMap<&str, usize> = param_names
        .iter()
        .enumerate()
        .map(|(index, name)| (*name, index))
        .collect();
    let locals_pool = collect_function_locals(extraction.content, body, table)
        .into_iter()
        .filter(|name| !params.contains_key(name))
        .collect();
    let scope = emitter.push_scope(params, locals_pool, None);
    emitter.emit(body, Some(scope), true, 0);
    let structural_hash = emitter.out.hash();
    let exact_hash = exact_body_key(body, extraction.content, table, extraction.fingerprint);
    Some(encode_record(
        function.start_position().row + 1,
        &structural_hash,
        &exact_hash,
        function_name(extraction.text, function),
        &emitter.used,
    ))
}
