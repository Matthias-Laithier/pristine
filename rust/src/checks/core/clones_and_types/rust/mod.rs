mod bindings;
mod digest;
mod extract;

use std::collections::BTreeMap;

use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::files::classification::is_generated;
use crate::reports::outcomes::Outcome;
use crate::syntax::{Language, ParsedFile};

use super::io::source as io;
use super::structural::{FunctionBody, SEPARATOR, StructuralBody};

pub use extract::{extract_rust_blocks, extract_rust_clone_blocks, extract_rust_structural_blocks};

pub type CloneRecord = (String, usize, String);
pub type StructuralRecord = (String, usize, String, String, u32);

pub fn clone_groups(paths: &[&str], outcomes: &FxHashMap<String, Outcome>) -> Vec<Vec<FunctionBody>> {
    if paths.is_empty() {
        return Vec::new();
    }
    let mut ordered: Vec<&str> = paths.to_vec();
    ordered.sort_unstable();
    let harvested: Vec<Vec<(String, usize, String)>> = ordered.par_iter().map(|path| harvest(path, outcomes)).collect();
    grouped(&ordered, harvested)
}

fn harvest(path: &str, outcomes: &FxHashMap<String, Outcome>) -> Vec<(String, usize, String)> {
    match outcomes.get(path) {
        Some(Outcome::Checked(checked)) => checked
            .clone_blocks
            .iter()
            .filter_map(|(line, payload)| block_entry(payload, *line))
            .collect(),
        _ => uninspected(path),
    }
}

fn block_entry(payload: &str, line: usize) -> Option<(String, usize, String)> {
    let (digest, name) = payload.split_once(SEPARATOR)?;
    (!digest.is_empty() && !name.is_empty()).then(|| (name.to_string(), line, digest.to_string()))
}

fn grouped(ordered: &[&str], harvested: Vec<Vec<(String, usize, String)>>) -> Vec<Vec<FunctionBody>> {
    let mut by_digest: BTreeMap<String, Vec<FunctionBody>> = BTreeMap::new();
    for (path, bodies) in ordered.iter().zip(harvested) {
        for (name, line, digest) in bodies {
            let body = FunctionBody {
                path: (*path).to_string(),
                line,
                name,
                shape: digest.clone(),
            };
            by_digest.entry(digest).or_default().push(body);
        }
    }
    by_digest
        .into_values()
        .filter(|members| members.len() > 1)
        .map(|mut members| {
            members.sort_by(|left, right| (left.path.as_str(), left.line).cmp(&(right.path.as_str(), right.line)));
            members
        })
        .collect()
}

pub fn structural_bodies(path: &str, text: &str) -> Vec<StructuralBody> {
    if !text.contains("fn ") {
        return Vec::new();
    }
    let Ok(parsed) = ParsedFile::parse(path.to_string(), Language::Rust, text.to_string(), false) else {
        return Vec::new();
    };
    extract_rust_structural_blocks(&parsed)
        .into_iter()
        .map(|(name, line, structural_hash, exact_hash, _)| StructuralBody {
            path: path.to_string(),
            line,
            name,
            structural_hash,
            exact_hash,
            bindings: Vec::new(),
        })
        .collect()
}

fn uninspected(path: &str) -> Vec<(String, usize, String)> {
    let Some(text) = io::read_text(path) else {
        return Vec::new();
    };
    if is_generated(&text) || !text.contains("fn ") {
        return Vec::new();
    }
    let Ok(parsed) = ParsedFile::parse(path.to_string(), Language::Rust, text, false) else {
        return Vec::new();
    };
    extract_rust_clone_blocks(&parsed)
}
