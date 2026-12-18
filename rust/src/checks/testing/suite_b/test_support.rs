use crate::files::path_roles::is_test_path;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

const EXEMPT_PYTHON: &[&str] = &[
    "src/types.py",
    "src/schemas.py",
    "src/paths.py",
    "src/__main__.py",
    "alembic/env.py",
    "migrations/001_init.py",
];
const EXEMPT_SCRIPT: &[&str] = &[
    "web/index.ts",
    "web/ambient.d.ts",
    "web/Button.stories.tsx",
    "web/vite.config.ts",
];

pub(super) fn parse(path: &str, source: &str, language: Language) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path)).expect("test source parses")
}

pub(super) fn lines(findings: &[Finding]) -> Vec<(usize, &'static str)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity.as_str()))
        .collect()
}

pub(super) fn python_body(prefix: &str) -> String {
    let mut body = String::new();
    for index in 0..10 {
        body.push_str(&format!("def {prefix}_{index}() -> int:\n    return {index}\n"));
    }
    body
}

pub(super) fn script_body(prefix: &str) -> String {
    let mut body = String::new();
    for index in 0..7 {
        body.push_str(&format!(
            "export function {prefix}{index}(): number {{\n  return {index};\n}}\n"
        ));
    }
    body
}

pub(super) fn rust_body(prefix: &str) -> String {
    let mut body = String::new();
    for index in 0..10 {
        body.push_str(&format!("pub fn {prefix}_{index}() -> i32 {{\n    {index}\n}}\n"));
    }
    body
}

pub(super) fn inline_rust_body() -> String {
    format!(
        "#[cfg(test)]\nmod tests {{\n    use super::*;\n}}\n{}",
        rust_body("inline")
    )
}

pub(super) fn graph(files: &[(&str, &str)], edges: &[(&str, &str)]) -> ImportGraph {
    let mut sources = rustc_hash::FxHashMap::default();
    let mut paths = Vec::new();
    for (path, text) in files {
        sources.insert((*path).to_string(), SourceFile::new(*path, *text));
        paths.push((*path).to_string());
    }
    let mut links = Vec::new();
    for (source, target) in edges {
        links.push(ImportEdge::new(*source, *target, 1));
    }
    ImportGraph {
        sources,
        edges: links,
        rust_mod_edges: Vec::new(),
    }
}

pub(super) fn graph_paths(files: &[(&str, &str)]) -> Vec<String> {
    let mut paths = Vec::new();
    for (path, _) in files {
        paths.push((*path).to_string());
    }
    paths
}

pub(super) fn exempt_files() -> Vec<(&'static str, String)> {
    let large = python_body("x");
    let script = script_body("s");
    let mut files: Vec<(&'static str, String)> = vec![
        ("src/covered.py", python_body("cov")),
        ("src/tiny.py", "def tiny() -> int:\n    return 1\n".to_string()),
        ("src/generated_mod.py", format!("# @generated\n{large}")),
        (
            "tests/test_covered.py",
            "from src.covered import cov_0\ndef test_ok() -> None:\n    assert cov_0() == 0\n".to_string(),
        ),
        ("web/covered.ts", script_body("w")),
        (
            "web/covered.test.ts",
            "import { w0 } from './covered';\nexport const ok = w0;\n".to_string(),
        ),
    ];
    push_shared(&mut files, EXEMPT_PYTHON, &large);
    push_shared(&mut files, EXEMPT_SCRIPT, &script);
    files
}

fn push_shared(files: &mut Vec<(&'static str, String)>, paths: &[&'static str], text: &str) {
    for path in paths {
        files.push((path, text.to_string()));
    }
}
