use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::reports::findings::Finding;
use crate::reports::outcomes::{CloneBlockRecord, Outcome};
use crate::syntax::{ParsedFile, parsing::function_name};

use super::super::structural::{StructuralBody, decode_records, encode_record, group_structural_clones};
use super::emit::ScriptEmitter;
use super::patterns::qualifies_script_complexity;
use super::shapes::{
    ShapeTable, content_fingerprint, exact_body_key, long_script_functions, long_script_functions_in_tree,
    serialize_body_key, table_for,
};
use super::source::{self, ScriptSource};

#[derive(Clone, Copy)]
struct BlockNeeds {
    clones: bool,
    structural: bool,
}

#[derive(Default)]
struct ScriptBlocks {
    clones: Vec<CloneBlockRecord>,
    structural: Vec<CloneBlockRecord>,
}

fn sort_longs(longs: &mut [(Node<'_>, Node<'_>)]) {
    if longs.len() > 1 {
        longs.sort_by_key(|(function, _)| (function.start_byte(), std::cmp::Reverse(function.end_byte())));
    }
}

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
    sort_longs(&mut longs);
    let needs = BlockNeeds {
        clones: need_clones,
        structural: need_structural,
    };
    collect_script_blocks(parsed.bytes(), &parsed.text, table, &longs, needs)
}

pub(super) fn extract_source_blocks(source: &ScriptSource) -> (Vec<CloneBlockRecord>, Vec<CloneBlockRecord>) {
    let table = source.table();
    let mut longs = long_script_functions_in_tree(source.root(), table);
    if longs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    sort_longs(&mut longs);
    let needs = BlockNeeds {
        clones: true,
        structural: true,
    };
    collect_script_blocks(source.bytes(), &source.text, table, &longs, needs)
}

fn collect_one_block<'a>(
    emitter: &mut ScriptEmitter<'a>,
    content: &'a [u8],
    function: Node<'a>,
    body: Node<'a>,
    needs: BlockNeeds,
    blocks: &mut ScriptBlocks,
) {
    let line = function.start_position().row + 1;
    let name = function_name(emitter.text, function);
    if needs.clones && needs.structural {
        collect_fused_block(emitter, function, body, name, line, blocks);
        return;
    }
    if needs.clones {
        let hash = serialize_body_key(body, content, emitter.table);
        blocks.clones.push((line, format!("{hash}:{name}")));
        return;
    }
    if qualifies_script_complexity(body, emitter.table) {
        let exact = serialize_body_key(body, content, emitter.table);
        blocks
            .structural
            .push(emit_structural_record(emitter, function, body, &exact, name, line));
    }
}

fn collect_fused_block<'a>(
    emitter: &mut ScriptEmitter<'a>,
    function: Node<'a>,
    body: Node<'a>,
    name: &str,
    line: usize,
    blocks: &mut ScriptBlocks,
) {
    let scope = emitter.enter_body(function, body, true);
    emitter.emit(body, Some(scope), true, 0);
    let (exact_hash, qualified) = emitter.finish_exact();
    blocks.clones.push((line, format!("{exact_hash}:{name}")));
    if qualified {
        let structural_hash = emitter.out.hash();
        blocks
            .structural
            .push(encode_record(line, &structural_hash, &exact_hash, name, &emitter.used));
    }
}

fn collect_script_blocks(
    content: &[u8],
    text: &str,
    table: &'static ShapeTable,
    longs: &[(Node<'_>, Node<'_>)],
    needs: BlockNeeds,
) -> (Vec<CloneBlockRecord>, Vec<CloneBlockRecord>) {
    let mut blocks = ScriptBlocks {
        clones: Vec::with_capacity(if needs.clones { longs.len() } else { 0 }),
        structural: Vec::new(),
    };
    let mut emitter = ScriptEmitter::new(text, table);
    for &(function, body) in longs {
        collect_one_block(&mut emitter, content, function, body, needs, &mut blocks);
    }
    (blocks.clones, blocks.structural)
}

fn emit_structural_record<'a>(
    emitter: &mut ScriptEmitter<'a>,
    function: Node<'a>,
    body: Node<'a>,
    exact_hash: &str,
    name: &str,
    line: usize,
) -> CloneBlockRecord {
    let scope = emitter.enter_body(function, body, false);
    emitter.emit(body, Some(scope), true, 0);
    let structural_hash = emitter.out.hash();
    encode_record(line, &structural_hash, exact_hash, name, &emitter.used)
}

pub fn extract_script_structural_blocks(parsed: &ParsedFile) -> Vec<CloneBlockRecord> {
    let table = table_for(parsed.language);
    let mut longs = long_script_functions(parsed, table);
    if longs.is_empty() {
        return Vec::new();
    }
    sort_longs(&mut longs);
    let content = parsed.bytes();
    let fingerprint = content_fingerprint(content);
    let mut emitter = ScriptEmitter::new(&parsed.text, table);
    longs
        .into_iter()
        .filter_map(|(function, body)| {
            if !qualifies_script_complexity(body, table) {
                return None;
            }
            let line = function.start_position().row + 1;
            let name = function_name(&parsed.text, function);
            let exact = exact_body_key(body, content, table, fingerprint);
            Some(emit_structural_record(&mut emitter, function, body, &exact, name, line))
        })
        .collect()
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

fn bodies_for(path: &str, outcome: Option<&Outcome>) -> Result<Vec<StructuralBody>, String> {
    if let Some(Outcome::Checked(checked)) = outcome {
        return Ok(decode_records(path, &checked.structural_blocks));
    }
    match source::load_blocks(path, outcome)? {
        Some((_, structural)) => Ok(decode_records(path, &structural)),
        None => Ok(Vec::new()),
    }
}
