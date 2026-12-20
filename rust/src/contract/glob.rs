use std::sync::{Arc, LazyLock, Mutex};

use globset::GlobBuilder;
use rustc_hash::FxHashMap;

use super::cache::lock_cache;
use super::paths::{current_dir, path_text, realpath, relative_to};

const MAX_CACHE_ENTRIES: usize = 128;
static CACHE: LazyLock<Mutex<FxHashMap<String, Arc<Pattern>>>> = LazyLock::new(|| Mutex::new(FxHashMap::default()));

fn translate_class(translated: &mut String, characters: &[char], start: usize) -> usize {
    let mut end = start + 1;
    if characters.get(end) == Some(&'!') {
        end += 1;
    }
    if characters.get(end) == Some(&']') {
        end += 1;
    }
    while end < characters.len() && characters[end] != ']' {
        end += 1;
    }
    if end == characters.len() {
        translated.push_str("\\[");
        return start;
    }
    translated.push('[');
    for (offset, character) in characters[start + 1..end].iter().enumerate() {
        if *character == '\\'
            || *character == '&'
            || *character == '~'
            || *character == '|'
            || (offset == 0 && matches!(*character, '^' | '['))
        {
            translated.push('\\');
        }
        translated.push(*character);
    }
    translated.push(']');
    end
}

fn translate_glob(pattern: &str) -> String {
    let characters: Vec<char> = pattern.chars().collect();
    let mut translated = String::with_capacity(pattern.len());
    let mut index = 0;
    while index < characters.len() {
        match characters[index] {
            '\\' => translated.push_str("\\\\"),
            '{' | '}' | ']' => translated.extend(['\\', characters[index]]),
            '[' => index = translate_class(&mut translated, &characters, index),
            character => translated.push(character),
        }
        index += 1;
    }
    translated
}

fn compile_glob(pattern: &str) -> Option<globset::GlobMatcher> {
    GlobBuilder::new(&translate_glob(pattern))
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .ok()
        .map(|glob| glob.compile_matcher())
}

fn normalize_candidate(path: &str) -> String {
    let prefix = if path.starts_with("//") && !path.starts_with("///") {
        "//"
    } else if path.starts_with('/') {
        "/"
    } else {
        ""
    };
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    if parts.is_empty() {
        return prefix.to_string();
    }
    format!("{prefix}{}", parts.join("/"))
}

fn root_candidate_matches(candidate: &str, pattern: &str) -> bool {
    if (candidate.is_empty() && pattern.starts_with('/')) || (candidate == "/" && pattern.starts_with("//")) {
        return false;
    }
    pattern
        .split('/')
        .filter(|part| !part.is_empty())
        .all(|part| part == "**")
}

struct Pattern {
    normalized: String,
    exact: Option<globset::GlobMatcher>,
    descendants: Option<globset::GlobMatcher>,
}

fn cached_pattern(cleaned: &str) -> Arc<Pattern> {
    if let Some(pattern) = lock_cache(&CACHE).get(cleaned) {
        return Arc::clone(pattern);
    }
    let normalized = normalize_candidate(cleaned);
    let pattern = Arc::new(Pattern {
        exact: compile_glob(&normalized),
        descendants: compile_glob(&format!("{normalized}/**")),
        normalized,
    });
    let mut cache = lock_cache(&CACHE);
    if cache.len() >= MAX_CACHE_ENTRIES {
        cache.clear();
    }
    cache.insert(cleaned.to_string(), Arc::clone(&pattern));
    pattern
}

pub fn matches_glob(path: &str, pattern: &str) -> bool {
    let cleaned = pattern.trim_end_matches('/');
    if cleaned.is_empty() {
        return false;
    }
    let pattern = cached_pattern(cleaned);
    if pattern.normalized.is_empty() {
        return true;
    }
    let candidate = normalize_candidate(path);
    if candidate.is_empty() || candidate == "/" || candidate == "//" {
        return root_candidate_matches(&candidate, &pattern.normalized);
    }
    pattern
        .exact
        .as_ref()
        .is_some_and(|matcher| matcher.is_match(&candidate))
        || pattern
            .descendants
            .as_ref()
            .is_some_and(|matcher| matcher.is_match(&candidate))
}

fn cwd_exclude_patterns_at(patterns: &[String], root_dir: Option<&str>, cwd: &str) -> Vec<String> {
    let Some(root_dir) = root_dir else {
        return patterns.to_vec();
    };
    if patterns.is_empty() || cwd == root_dir {
        return patterns.to_vec();
    }
    let root_prefix = format!("{}/", root_dir.trim_end_matches('/'));
    if cwd.starts_with(&root_prefix) {
        let prefix = format!("{}/", &cwd[root_prefix.len()..]);
        let adjusted = patterns
            .iter()
            .filter_map(|pattern| pattern.strip_prefix(&prefix).map(str::to_string))
            .collect::<Vec<_>>();
        return patterns.iter().cloned().chain(adjusted).collect();
    }
    let rel_root = relative_to(root_dir, cwd);
    let rel_root = rel_root.trim_end_matches('/');
    patterns
        .iter()
        .filter_map(|pattern| {
            let cleaned = pattern.trim_start_matches('/');
            (!cleaned.is_empty()).then(|| format!("{rel_root}/{cleaned}"))
        })
        .collect()
}

pub fn cwd_exclude_patterns(patterns: &[String], root_dir: Option<&str>) -> Vec<String> {
    let cwd = realpath(&current_dir());
    cwd_exclude_patterns_at(patterns, root_dir, &path_text(&cwd))
}

#[cfg(test)]
#[path = "tests/glob.rs"]
mod tests;
