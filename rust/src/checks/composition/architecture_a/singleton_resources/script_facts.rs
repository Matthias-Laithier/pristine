use super::super::common::preserve_newlines;
use super::file_facts::upsert_min;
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
pub fn extract_script_singletons(text: &str) -> Vec<(String, usize)> {
    if !JS_SINGLETON_PACKAGES.iter().any(|(package, _)| text.contains(package)) {
        return Vec::new();
    }
    let Some(strip_comments) = STRIP_COMMENTS_RE.as_ref() else {
        return Vec::new();
    };
    let cleaned = strip_comments.replace_all(text, preserve_newlines);
    let mut hits: Vec<(String, usize)> = Vec::new();
    for (local, key, is_constructor) in local_bindings(&cleaned) {
        let escaped = regex::escape(&local);
        let pattern = if is_constructor {
            format!(r"\bnew\s+{escaped}\s*\(")
        } else {
            format!(r"\b{escaped}\s*\(")
        };
        let Ok(regex) = Regex::new(&pattern) else {
            continue;
        };
        if let Some(found) = regex.find(&cleaned) {
            let line = cleaned[..found.start()].matches('\n').count() + 1;
            upsert_min(&mut hits, key, line);
        }
    }
    hits
}
