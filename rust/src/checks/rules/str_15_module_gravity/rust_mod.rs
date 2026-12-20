use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::imports::edges::{ImportEdge, SourceFile};

use super::graph::Nodes;
use super::rust_index::{module_stem, qualified_idents};
use super::rust_scan::production_tokens;

const PARALLEL_MOD_SOURCES: usize = 8;

fn ident_before_colon(text: &str, ident: &str) -> bool {
    text.match_indices(ident).any(|(pos, _)| {
        let rest = text[pos + ident.len()..].trim_start();
        rest.starts_with("::") || rest.starts_with('/')
    })
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn declared_mod_name(line: &str) -> Option<&str> {
    let after = line.split_once("mod ")?.1.trim_start();
    let ident = after.trim_start_matches("r#").split([';', ' ', '\t']).next()?;
    (!ident.is_empty() && ident.bytes().all(is_ident_byte)).then_some(ident)
}

fn declaration_line<'a>(text: &'a str, lines: &[&'a str], line_number: usize) -> &'a str {
    let index = line_number.saturating_sub(1);
    if lines.is_empty() {
        text.lines().nth(index).unwrap_or("")
    } else {
        lines.get(index).copied().unwrap_or("")
    }
}

fn classify_mod_edges<'a>(
    text: &'a str,
    edges: &[&'a ImportEdge],
) -> (Vec<&'a ImportEdge>, Vec<(&'a ImportEdge, &'a str)>) {
    let lines: Vec<&str> = if edges.len() > 1 {
        text.lines().collect()
    } else {
        Vec::new()
    };
    let mut kept = Vec::new();
    let mut pending = Vec::new();
    for &edge in edges {
        let decl_line = declaration_line(text, &lines, edge.line);
        if decl_line.contains("include!") {
            kept.push(edge);
            continue;
        }
        let Some(ident) = declared_mod_name(decl_line).or_else(|| module_stem(&edge.target)) else {
            continue;
        };
        pending.push((edge, ident));
    }
    (kept, pending)
}

fn source_usage_edges<'a>(text: &'a str, edges: &[&'a ImportEdge]) -> Vec<&'a ImportEdge> {
    let (mut kept, pending) = classify_mod_edges(text, edges);
    if pending.is_empty() || !text.contains("::") || !pending.iter().any(|(_, ident)| ident_before_colon(text, ident)) {
        return kept;
    }
    let idents = qualified_idents(&production_tokens(text));
    kept.extend(
        pending
            .into_iter()
            .filter(|(_, ident)| idents.contains(ident))
            .map(|(edge, _)| edge),
    );
    kept
}

fn group_usage_edges<'a>(
    source: &str,
    edges: &[&'a ImportEdge],
    sources: &'a FxHashMap<String, SourceFile>,
) -> Vec<&'a ImportEdge> {
    sources
        .get(source)
        .map(|file| source_usage_edges(file.text(), edges))
        .unwrap_or_default()
}

pub(super) fn rust_usage_edges<'a>(
    mod_edges: &'a [ImportEdge],
    sources: &'a FxHashMap<String, SourceFile>,
    test_paths: &Nodes<'a>,
) -> Vec<&'a ImportEdge> {
    if mod_edges.is_empty() {
        return Vec::new();
    }
    let mut by_source: FxHashMap<&'a str, Vec<&'a ImportEdge>> = FxHashMap::default();
    for edge in mod_edges {
        if edge.source == edge.target
            || test_paths.contains(edge.source.as_str())
            || test_paths.contains(edge.target.as_str())
        {
            continue;
        }
        by_source.entry(edge.source.as_str()).or_default().push(edge);
    }
    let groups: Vec<(&'a str, Vec<&'a ImportEdge>)> = by_source.into_iter().collect();
    if groups.len() >= PARALLEL_MOD_SOURCES {
        return groups
            .par_iter()
            .flat_map(|(source, edges)| group_usage_edges(source, edges, sources))
            .collect();
    }
    groups
        .iter()
        .flat_map(|(source, edges)| group_usage_edges(source, edges, sources))
        .collect()
}
