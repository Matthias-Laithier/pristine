//! JavaScript/TypeScript singleton construction sites.

use std::sync::LazyLock;

use regex::{Captures, Regex, RegexBuilder};
use rustc_hash::FxHashMap;

use crate::files::path_roles::{TEST_FILE_NAME, holds_test_material};
use crate::imports::edges::SourceFile;
use crate::imports::repository::roots::nearest_manifest_root;

pub const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mts", ".cts", ".mjs", ".cjs"];
const EXEMPT_DIRS: &[&str] = &["tests", "migrations", "scripts", "stories", "storybook"];
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];

type PackageMap = &'static [(&'static str, &'static str, bool)];

const JS_SINGLETON_PACKAGES: &[(&str, PackageMap)] = &[
    ("@prisma/client", &[("PrismaClient", "PrismaClient", true)]),
    (
        "ioredis",
        &[("default", "ioredis.Redis", true), ("Redis", "ioredis.Redis", true)],
    ),
    ("redis", &[("createClient", "redis.createClient", false)]),
    (
        "@supabase/supabase-js",
        &[("createClient", "supabase.createClient", false)],
    ),
    ("@tanstack/react-query", &[("QueryClient", "QueryClient", true)]),
    (
        "openai",
        &[("default", "openai.OpenAI", true), ("OpenAI", "openai.OpenAI", true)],
    ),
    (
        "@anthropic-ai/sdk",
        &[("default", "Anthropic", true), ("Anthropic", "Anthropic", true)],
    ),
    ("@mistralai/mistralai", &[("Mistral", "Mistral", true)]),
    ("@aws-sdk/client-s3", &[("S3Client", "S3Client", true)]),
    (
        "@aws-sdk/client-dynamodb",
        &[("DynamoDBClient", "DynamoDBClient", true)],
    ),
    ("mongodb", &[("MongoClient", "MongoClient", true)]),
    ("pg", &[("Pool", "pg.Pool", true)]),
    ("mysql2", &[("createPool", "mysql2.createPool", false)]),
    ("mysql2/promise", &[("createPool", "mysql2.createPool", false)]),
];

static IMPORT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"import\s+(?:(?P<def>[A-Za-z_$][\w$]*)\s*(?:,\s*)?)?(?:\{\s*(?P<named>[^}]*)\})?\s*from\s*['"](?P<pkg>[^'"]+)['"]"#,
    )
    .expect("script import regex")
});
static STRIP_COMMENTS_RE: LazyLock<Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"//[^\n]*|/\*.*?\*/")
        .dot_matches_new_line(true)
        .build()
        .expect("script comment regex")
});

fn package_map(package: &str) -> Option<PackageMap> {
    JS_SINGLETON_PACKAGES
        .iter()
        .find(|(name, _)| *name == package)
        .map(|(_, entries)| *entries)
}

fn exempt(directory: &str) -> bool {
    directory.split('/').any(|part| {
        let lowered = part.to_lowercase();
        EXEMPT_DIRS.contains(&lowered.as_str()) || holds_test_material(part)
    })
}

pub fn is_script_eligible(path: &str) -> bool {
    let (directory, name) = match path.rfind('/') {
        Some(index) => (&path[..index], &path[index + 1..]),
        None => ("", path),
    };
    let lowered = name.to_lowercase();
    if !SCRIPT_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix))
        || DECLARATION_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix))
    {
        return false;
    }
    if lowered.contains(".config.") || lowered.contains(".stories.") || TEST_FILE_NAME.is_match(name) {
        return false;
    }
    !exempt(directory)
}

fn named_bindings(named: &str, map: PackageMap) -> Vec<(String, String, bool)> {
    let mut found = Vec::new();
    for item in named.split(',') {
        let part = item.trim();
        if part.is_empty() || part.starts_with("type ") {
            continue;
        }
        let (original, alias) = match part.split_once(" as ") {
            Some((original, alias)) => (original, alias),
            None => (part, ""),
        };
        let original = original.trim();
        if let Some((_, key, is_constructor)) = map.iter().find(|(name, _, _)| *name == original) {
            let local = if alias.trim().is_empty() {
                original
            } else {
                alias.trim()
            };
            found.push((local.to_string(), (*key).to_string(), *is_constructor));
        }
    }
    found
}

fn local_bindings(text: &str) -> Vec<(String, String, bool)> {
    let mut found = Vec::new();
    for captures in IMPORT_RE.captures_iter(text) {
        let Some(whole) = captures.get(0) else {
            continue;
        };
        if is_type_import(whole.as_str()) {
            continue;
        }
        let Some(package) = captures.name("pkg") else {
            continue;
        };
        let Some(map) = package_map(package.as_str()) else {
            continue;
        };
        if let Some(default) = captures.name("def")
            && let Some((_, key, is_constructor)) = map.iter().find(|(name, _, _)| *name == "default")
        {
            found.push((default.as_str().to_string(), (*key).to_string(), *is_constructor));
        }
        if let Some(named) = captures.name("named") {
            found.extend(named_bindings(named.as_str(), map));
        }
    }
    found
}

fn is_type_import(whole: &str) -> bool {
    let Some(rest) = whole.strip_prefix("import") else {
        return false;
    };
    let rest = rest.trim_start();
    let Some(tail) = rest.strip_prefix("type") else {
        return false;
    };
    !tail
        .chars()
        .next()
        .is_some_and(|next| next.is_alphanumeric() || matches!(next, '_' | '$'))
}

fn preserve_newlines(captures: &Captures<'_>) -> String {
    "\n".repeat(captures[0].matches('\n').count())
}

fn upsert_min(rows: &mut Vec<(String, usize)>, key: String, line: usize) {
    match rows.iter_mut().find(|(existing, _)| *existing == key) {
        Some((_, existing_line)) => *existing_line = (*existing_line).min(line),
        None => rows.push((key, line)),
    }
}

pub fn extract_script_singletons(text: &str) -> Vec<(String, usize)> {
    if !JS_SINGLETON_PACKAGES.iter().any(|(package, _)| text.contains(package)) {
        return Vec::new();
    }
    let cleaned = STRIP_COMMENTS_RE.replace_all(text, preserve_newlines);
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

pub type ScriptSites = FxHashMap<(String, (String, bool)), FxHashMap<String, usize>>;

pub fn script_singleton_sites(sources: &FxHashMap<String, SourceFile>) -> ScriptSites {
    let mut sites: ScriptSites = FxHashMap::default();
    let mut roots: FxHashMap<String, String> = FxHashMap::default();
    for (path, source) in sources {
        if !is_script_eligible(path) {
            continue;
        }
        let calls = extract_script_singletons(source.text());
        if calls.is_empty() {
            continue;
        }
        let root = roots
            .entry(path.clone())
            .or_insert_with(|| nearest_manifest_root(path, &["pyproject.toml"]))
            .clone();
        for (key, line) in calls {
            let modules = sites.entry((root.clone(), (key, false))).or_default();
            match modules.get(path) {
                Some(existing) if *existing <= line => {}
                _ => {
                    modules.insert(path.clone(), line);
                }
            }
        }
    }
    sites
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_constructor_and_factory_singletons() {
        let source = "import { PrismaClient } from '@prisma/client';\nimport Redis from 'ioredis';\nexport const prisma = new PrismaClient();\nexport const cache = new Redis();\n";
        let found = extract_script_singletons(source);
        assert!(found.contains(&(String::from("PrismaClient"), 3)));
        assert!(found.contains(&(String::from("ioredis.Redis"), 4)));
    }

    #[test]
    fn ignores_type_imports_comments_and_declarations() {
        let source = "import type { PrismaClient } from '@prisma/client';\n// new PrismaClient()\nexport const make = () => new PrismaClient();\n";
        assert!(extract_script_singletons(source).is_empty());
        let source = "import { PrismaClient } from '@prisma/client';\nconst make = () => new PrismaClient();\n";
        assert_eq!(
            extract_script_singletons(source),
            vec![(String::from("PrismaClient"), 2)]
        );
    }

    #[test]
    fn eligibility_exempts_tests_stories_configs_and_declarations() {
        assert!(is_script_eligible("app/db.ts"));
        for path in [
            "tests/db.ts",
            "app/db.test.ts",
            "app/client.config.ts",
            "app/Button.stories.tsx",
            "app/types.d.ts",
            "stories/db.ts",
        ] {
            assert!(!is_script_eligible(path), "{path}");
        }
    }
}
