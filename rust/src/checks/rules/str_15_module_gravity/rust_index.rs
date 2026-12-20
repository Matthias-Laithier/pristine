use aho_corasick::{AhoCorasick, MatchKind};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::core::placement::common::{base_name, directory_of};
use crate::imports::edges::{SourceFile, read_source_text};

use super::graph::Nodes;
use super::rust_scan::{ProdToken, production_tokens};

pub(super) type StemIndex<'a> = FxHashMap<&'a str, Vec<&'a str>>;

pub(super) struct RustQualifiedIndex<'a> {
    pub(super) by_pair: FxHashMap<(&'a str, &'a str), Vec<&'a str>>,
    pub(super) by_super_stem: FxHashMap<&'a str, Vec<(&'a str, usize)>>,
}

type PairSet<'a> = FxHashSet<(&'a str, &'a str)>;
type SuperSet<'a> = FxHashSet<(&'a str, usize)>;

struct ScanTargets<'a> {
    filter: Option<AhoCorasick>,
    pairs_by_stem: FxHashMap<&'a str, Vec<&'a str>>,
    stems: FxHashSet<&'a str>,
}

struct FileRefs<'a> {
    path: &'a str,
    pairs: PairSet<'a>,
    supers: SuperSet<'a>,
}

pub(super) fn module_stem(path: &str) -> Option<&str> {
    let name = base_name(path);
    if name == "mod.rs" {
        let dir = directory_of(path);
        return (dir != ".").then(|| base_name(dir));
    }
    name.strip_suffix(".rs")
}

pub(super) fn qualified_idents<'a>(tokens: &[ProdToken<'a>]) -> FxHashSet<&'a str> {
    let mut idents = FxHashSet::default();
    for pair in tokens.windows(2) {
        if let [ProdToken::Ident(name), ProdToken::ColonColon] = pair {
            idents.insert(*name);
        }
    }
    idents
}

fn is_ident_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn has_qualified_stem(text: &str, filter: &AhoCorasick) -> bool {
    let bytes = text.as_bytes();
    filter.find_iter(text).any(|matched| {
        let boundary = matched.start() == 0 || !is_ident_byte(bytes[matched.start() - 1]);
        if !boundary {
            return false;
        }
        let rest = text[matched.end()..].trim_start();
        rest.starts_with("::") || rest.starts_with('/')
    })
}

fn collect_super_run<'a>(
    tokens: &[ProdToken<'_>],
    start: usize,
    need_stems: &FxHashSet<&'a str>,
    supers: &mut SuperSet<'a>,
) {
    let mut pos = start;
    let mut hops = 0usize;
    while pos + 1 < tokens.len() && tokens[pos] == ProdToken::Ident("super") && tokens[pos + 1] == ProdToken::ColonColon
    {
        hops += 1;
        pos += 2;
        if let (Some(ProdToken::Ident(stem)), Some(ProdToken::ColonColon)) = (tokens.get(pos), tokens.get(pos + 1))
            && let Some(&matched) = need_stems.get::<str>(stem)
        {
            supers.insert((matched, hops));
        }
    }
}

fn match_pair<'a>(left: &str, right: &str, targets: &ScanTargets<'a>) -> Option<(&'a str, &'a str)> {
    let (stem, dirs) = targets.pairs_by_stem.get_key_value::<str>(right)?;
    let dir = dirs.iter().copied().find(|&dir| dir == left)?;
    Some((dir, *stem))
}

fn extract_token_refs<'a>(tokens: &[ProdToken<'_>], targets: &ScanTargets<'a>) -> (PairSet<'a>, SuperSet<'a>) {
    let mut pairs = FxHashSet::default();
    let mut supers = FxHashSet::default();
    for idx in 0..tokens.len().saturating_sub(3) {
        if let (ProdToken::Ident(left), ProdToken::ColonColon, ProdToken::Ident(right), ProdToken::ColonColon) =
            (tokens[idx], tokens[idx + 1], tokens[idx + 2], tokens[idx + 3])
            && let Some(matched) = match_pair(left, right, targets)
        {
            pairs.insert(matched);
        }
        let rooted = idx == 0 || tokens[idx - 1] != ProdToken::ColonColon;
        if rooted && tokens[idx] == ProdToken::Ident("super") && tokens[idx + 1] == ProdToken::ColonColon {
            collect_super_run(tokens, idx, &targets.stems, &mut supers);
        }
    }
    (pairs, supers)
}

pub(super) fn build_stem_index<'a>(
    sources: &'a FxHashMap<String, SourceFile>,
    test_paths: &Nodes<'a>,
) -> StemIndex<'a> {
    let mut by_stem = StemIndex::default();
    for path in sources.keys() {
        if path.ends_with(".rs")
            && !test_paths.contains(path.as_str())
            && let Some(stem) = module_stem(path)
        {
            by_stem.entry(stem).or_default().push(path.as_str());
        }
    }
    by_stem
}

fn scan_text<'a>(path: &'a str, text: &str, targets: &ScanTargets<'a>) -> Option<FileRefs<'a>> {
    if !text.contains("::") || targets.filter.as_ref().is_some_and(|ac| !has_qualified_stem(text, ac)) {
        return None;
    }
    let tokens = production_tokens(text);
    let (pairs, supers) = extract_token_refs(&tokens, targets);
    (!pairs.is_empty() || !supers.is_empty()).then_some(FileRefs { path, pairs, supers })
}

fn scan_file<'a>(path: &'a str, source: &'a SourceFile, targets: &ScanTargets<'a>) -> Option<FileRefs<'a>> {
    if source.is_loaded() {
        return scan_text(path, source.text(), targets);
    }
    let text = read_source_text(&source.path)?;
    scan_text(path, &text, targets)
}

fn build_targets<'a>(need_stems: &[&'a str], need_pairs: &[(&'a str, &'a str)]) -> ScanTargets<'a> {
    let mut pairs_by_stem: FxHashMap<&'a str, Vec<&'a str>> = FxHashMap::default();
    for &(dir, stem) in need_pairs {
        pairs_by_stem.entry(stem).or_default().push(dir);
    }
    ScanTargets {
        filter: AhoCorasick::builder()
            .match_kind(MatchKind::LeftmostLongest)
            .build(need_stems)
            .ok(),
        pairs_by_stem,
        stems: need_stems.iter().copied().collect(),
    }
}

impl<'a> RustQualifiedIndex<'a> {
    fn merge(&mut self, scanned: Vec<FileRefs<'a>>) {
        for refs in scanned {
            for pair in refs.pairs {
                self.by_pair.entry(pair).or_default().push(refs.path);
            }
            for (stem, hops) in refs.supers {
                self.by_super_stem.entry(stem).or_default().push((refs.path, hops));
            }
        }
    }

    pub(super) fn build(
        sources: &'a FxHashMap<String, SourceFile>,
        test_paths: &Nodes<'a>,
        need_stems: &[&'a str],
        need_pairs: &[(&'a str, &'a str)],
    ) -> Self {
        let mut index = Self {
            by_pair: FxHashMap::default(),
            by_super_stem: FxHashMap::default(),
        };
        if need_stems.is_empty() {
            return index;
        }
        let targets = build_targets(need_stems, need_pairs);
        let rust_files: Vec<(&'a str, &'a SourceFile)> = sources
            .iter()
            .filter(|(path, _)| path.ends_with(".rs") && !test_paths.contains(path.as_str()))
            .map(|(path, source)| (path.as_str(), source))
            .collect();
        let scanned: Vec<FileRefs<'a>> = rust_files
            .par_iter()
            .filter_map(|&(path, source)| scan_file(path, source, &targets))
            .collect();
        index.merge(scanned);
        index
    }
}
