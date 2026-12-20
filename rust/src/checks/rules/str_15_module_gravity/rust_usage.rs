use rustc_hash::FxHashMap;

use crate::checks::core::placement::common::{base_name, directory_of};
use crate::files::paths::is_ancestor;
use crate::imports::edges::SourceFile;

use super::rust_index::{RustQualifiedIndex, StemIndex, module_stem, qualified_idents};
use super::rust_scan::{ProdToken, production_tokens};

fn crate_dir_segments(file_dir: &str) -> Vec<&str> {
    let relative = file_dir
        .strip_prefix("src/")
        .or_else(|| file_dir.split_once("/src/").map(|(_, rest)| rest))
        .unwrap_or(file_dir);
    relative
        .split('/')
        .filter(|part| !part.is_empty() && *part != "." && *part != "src")
        .collect()
}

fn has_segment_path(tokens: &[ProdToken<'_>], segments: &[&str], require_root: bool) -> bool {
    let span = segments.len() * 2;
    if span == 0 || tokens.len() < span {
        return false;
    }
    (0..=tokens.len() - span).any(|idx| {
        let rooted = !require_root || idx == 0 || tokens[idx - 1] != ProdToken::ColonColon;
        rooted
            && segments.iter().enumerate().all(|(k, &seg)| {
                tokens[idx + k * 2] == ProdToken::Ident(seg) && tokens[idx + k * 2 + 1] == ProdToken::ColonColon
            })
    })
}

fn has_local_super_path(tokens: &[ProdToken<'_>]) -> bool {
    tokens.iter().enumerate().any(|(idx, &token)| {
        let prev_colon = idx > 0 && tokens[idx - 1] == ProdToken::ColonColon;
        !prev_colon
            && token == ProdToken::Ident("super")
            && tokens.get(idx + 1) == Some(&ProdToken::ColonColon)
            && matches!(tokens.get(idx + 2), Some(ProdToken::Ident(next)) if *next != "super")
    })
}

fn super_hops_to_dir(other: &str, other_dir: &str, file_dir: &str) -> Option<usize> {
    let relative = if other_dir == file_dir {
        ""
    } else if is_ancestor(file_dir, other_dir) {
        other_dir.strip_prefix(file_dir)?.trim_start_matches('/')
    } else {
        return None;
    };
    let dir_depth = relative.split('/').filter(|part| !part.is_empty()).count();
    let file_hop = usize::from(base_name(other) != "mod.rs");
    let hops = dir_depth + file_hop;
    (hops > 0).then_some(hops)
}

fn has_crate_parent_path(tokens: &[ProdToken<'_>], file_dir: &str) -> bool {
    let mut segments = vec!["crate"];
    segments.extend(crate_dir_segments(file_dir));
    segments.len() > 1 && has_segment_path(tokens, &segments, true)
}

fn is_descendant_file(other: &str, path: &str, file_dir: &str) -> bool {
    if other == path {
        return false;
    }
    let other_dir = directory_of(other);
    other_dir != file_dir && is_ancestor(file_dir, other_dir)
}

fn stem_has_descendant(ident: &str, path: &str, file_dir: &str, by_stem: &StemIndex<'_>) -> bool {
    by_stem
        .get(ident)
        .is_some_and(|files| files.iter().any(|&other| is_descendant_file(other, path, file_dir)))
}

fn has_descendant_qualified(path: &str, file_dir: &str, tokens: &[ProdToken<'_>], by_stem: &StemIndex<'_>) -> bool {
    qualified_idents(tokens)
        .into_iter()
        .any(|ident| stem_has_descendant(ident, path, file_dir, by_stem))
}

pub(super) fn has_local_outgoing_qualified(
    path: &str,
    file_dir: &str,
    sources: &FxHashMap<String, SourceFile>,
    by_stem: &StemIndex<'_>,
) -> bool {
    let Some(text) = sources.get(path).map(SourceFile::text).filter(|t| t.contains("::")) else {
        return false;
    };
    let tokens = production_tokens(text);
    has_local_super_path(&tokens)
        || has_crate_parent_path(&tokens, file_dir)
        || has_descendant_qualified(path, file_dir, &tokens, by_stem)
}

fn has_pair_reference(
    path: &str,
    dir_name: &str,
    stem: &str,
    consumer_dir: &str,
    index: &RustQualifiedIndex<'_>,
) -> bool {
    index.by_pair.get(&(dir_name, stem)).is_some_and(|files| {
        files
            .iter()
            .any(|&other| other != path && directory_of(other) != consumer_dir)
    })
}

fn has_super_reference(
    path: &str,
    file_dir: &str,
    stem: &str,
    consumer_dir: &str,
    index: &RustQualifiedIndex<'_>,
) -> bool {
    index.by_super_stem.get(stem).is_some_and(|entries| {
        entries.iter().any(|&(other, hops)| {
            other != path
                && directory_of(other) != consumer_dir
                && super_hops_to_dir(other, directory_of(other), file_dir) == Some(hops)
        })
    })
}

pub(super) fn has_foreign_qualified_usage(
    path: &str,
    file_dir: &str,
    consumer_dir: &str,
    index: &RustQualifiedIndex<'_>,
) -> bool {
    let Some(stem) = module_stem(path) else {
        return false;
    };
    let dir_name = base_name(file_dir);
    has_pair_reference(path, dir_name, stem, consumer_dir, index)
        || has_super_reference(path, file_dir, stem, consumer_dir, index)
}
