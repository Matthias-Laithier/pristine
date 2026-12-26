use super::super::common::preserve_newlines;
use super::file_facts::upsert_min;
use aho_corasick::AhoCorasick;
use regex::{Captures, Regex, RegexBuilder};
use std::sync::LazyLock;
type PackageMap = &'static [(&'static str, &'static str, bool)];
type Binding = (String, String, bool);
macro_rules! singleton_packages {
    ($($package:literal: [$($original:literal => $key:literal : $constructor:expr),* $(,)?]),* $(,)?) => {
        &[$(($package, &[$(($original, $key, $constructor)),*])),*]
    };
}
const JS_SINGLETON_PACKAGES: &[(&str, PackageMap)] = singleton_packages![
    "@prisma/client": ["PrismaClient" => "PrismaClient": true],
    "ioredis": ["default" => "ioredis.Redis": true, "Redis" => "ioredis.Redis": true],
    "redis": ["createClient" => "redis.createClient": false],
    "@supabase/supabase-js": ["createClient" => "supabase.createClient": false],
    "@tanstack/react-query": ["QueryClient" => "QueryClient": true],
    "openai": ["default" => "openai.OpenAI": true, "OpenAI" => "openai.OpenAI": true],
    "@anthropic-ai/sdk": ["default" => "Anthropic": true, "Anthropic" => "Anthropic": true],
    "@mistralai/mistralai": ["Mistral" => "Mistral": true],
    "@aws-sdk/client-s3": ["S3Client" => "S3Client": true],
    "@aws-sdk/client-dynamodb": ["DynamoDBClient" => "DynamoDBClient": true],
    "mongodb": ["MongoClient" => "MongoClient": true],
    "pg": ["Pool" => "pg.Pool": true],
    "mysql2": ["createPool" => "mysql2.createPool": false],
    "mysql2/promise": ["createPool" => "mysql2.createPool": false],
];
static JS_PACKAGES_AC: LazyLock<Option<AhoCorasick>> = LazyLock::new(|| {
    let patterns: Vec<&str> = JS_SINGLETON_PACKAGES.iter().map(|(package, _)| *package).collect();
    AhoCorasick::new(&patterns).ok()
});
static IMPORT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"import\s+(?:(?P<def>[A-Za-z_$][\w$]*)\s*(?:,\s*)?)?(?:\{\s*(?P<named>[^}]*)\})?\s*from\s*['"](?P<pkg>[^'"]+)['"]"#,
    )
    .ok()
});
static STRIP_COMMENTS_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    RegexBuilder::new(r"//[^\n]*|/\*.*?\*/")
        .dot_matches_new_line(true)
        .build()
        .ok()
});
fn package_map(package: &str) -> Option<PackageMap> {
    JS_SINGLETON_PACKAGES
        .iter()
        .find(|(name, _)| *name == package)
        .map(|(_, entries)| *entries)
}
fn named_binding(part: &str, map: PackageMap) -> Option<Binding> {
    let part = part.trim();
    if part.is_empty() || part.starts_with("type ") {
        return None;
    }
    let (original, alias) = part.split_once(" as ").unwrap_or((part, ""));
    let original = original.trim();
    let (_, key, is_constructor) = map.iter().find(|(name, _, _)| *name == original)?;
    let local = if alias.trim().is_empty() {
        original
    } else {
        alias.trim()
    };
    Some((local.to_string(), (*key).to_string(), *is_constructor))
}
fn named_bindings(named: &str, map: PackageMap) -> Vec<Binding> {
    named.split(',').filter_map(|part| named_binding(part, map)).collect()
}
fn is_type_import(whole: &str) -> bool {
    let rest = whole.strip_prefix("import").unwrap_or("").trim_start();
    let Some(tail) = rest.strip_prefix("type") else {
        return false;
    };
    !tail
        .chars()
        .next()
        .is_some_and(|next| next.is_alphanumeric() || matches!(next, '_' | '$'))
}
fn import_bindings(captures: &Captures<'_>) -> Vec<Binding> {
    let Some(whole) = captures.get(0) else {
        return Vec::new();
    };
    if is_type_import(whole.as_str()) {
        return Vec::new();
    }
    let Some(package) = captures.name("pkg") else {
        return Vec::new();
    };
    let Some(map) = package_map(package.as_str()) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    if let Some(default) = captures.name("def")
        && let Some((_, key, is_constructor)) = map.iter().find(|(name, _, _)| *name == "default")
    {
        found.push((default.as_str().to_string(), (*key).to_string(), *is_constructor));
    }
    if let Some(named) = captures.name("named") {
        found.extend(named_bindings(named.as_str(), map));
    }
    found
}
fn local_bindings(text: &str) -> Vec<Binding> {
    let Some(import_re) = IMPORT_RE.as_ref() else {
        return Vec::new();
    };
    import_re
        .captures_iter(text)
        .flat_map(|captures| import_bindings(&captures))
        .collect()
}
fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn constructor_start(text: &str, pos: usize) -> Option<usize> {
    let before = &text[..pos];
    let trimmed = before.trim_end();
    if trimmed.len() == before.len() {
        return None;
    }
    let before_new = trimmed.strip_suffix("new")?;
    (!before_new.chars().next_back().is_some_and(is_word_char)).then_some(before_new.len())
}

fn call_start(text: &str, pos: usize, local: &str) -> Option<usize> {
    let first_word = local.chars().next().is_some_and(is_word_char);
    let prev_word = text[..pos].chars().next_back().is_some_and(is_word_char);
    (first_word != prev_word).then_some(pos)
}

fn find_site_line(cleaned: &str, local: &str, is_constructor: bool) -> Option<usize> {
    if local.is_empty() {
        return None;
    }
    for pos in memchr::memmem::find_iter(cleaned.as_bytes(), local.as_bytes()) {
        if !cleaned[pos + local.len()..].trim_start().starts_with('(') {
            continue;
        }
        let start = if is_constructor {
            constructor_start(cleaned, pos)
        } else {
            call_start(cleaned, pos, local)
        };
        if let Some(start) = start {
            return Some(memchr::memchr_iter(b'\n', &cleaned.as_bytes()[..start]).count() + 1);
        }
    }
    None
}

pub fn extract_script_singletons(text: &str) -> Vec<(String, usize)> {
    if !text.contains("import") || !text.contains("from") {
        return Vec::new();
    }
    let may_match = JS_PACKAGES_AC.as_ref().map_or_else(
        || JS_SINGLETON_PACKAGES.iter().any(|(package, _)| text.contains(package)),
        |ac| ac.is_match(text),
    );
    if !may_match {
        return Vec::new();
    }
    let Some(strip_comments) = STRIP_COMMENTS_RE.as_ref() else {
        return Vec::new();
    };
    let cleaned = strip_comments.replace_all(text, preserve_newlines);
    let mut hits: Vec<(String, usize)> = Vec::new();
    for (local, key, is_constructor) in local_bindings(&cleaned) {
        if let Some(line) = find_site_line(&cleaned, &local, is_constructor) {
            upsert_min(&mut hits, key, line);
        }
    }
    hits
}
