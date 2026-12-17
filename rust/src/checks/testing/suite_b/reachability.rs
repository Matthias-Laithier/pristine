use std::path::Path;
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::PathCheckContext;
use crate::files::classification::is_generated;
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::imports::barrels::{PACKAGE_INIT, SCRIPT_INDEX_NAMES, is_pure_barrel};
use crate::imports::edges::SourceFile;
use crate::imports::repository::graph::repository_import_graph;
use crate::imports::repository::session::ImportGraph;
use crate::reports::findings::{Finding, Severity};

const CHECK_ID: &str = "TEST-9";
const MIN_NON_BLANK_LINES: usize = 20;
const PYTHON_ECOSYSTEM: &str = "python";
const SCRIPT_ECOSYSTEM: &str = "script";
const PYTHON_SUFFIX: &str = ".py";
const PACKAGE_MAIN: &str = "__main__.py";
const SCRIPT_SUFFIXES: &[&str] = &[".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"];
const EXEMPT_FILE_NAMES: &[&str] = &["types.py", "schemas.py", "__main__.py", "conftest.py", "paths.py"];
const TYPE_DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const MESSAGE: &str =
    "production module is not imported directly or transitively by any test; add behavioral tests covering it";

static PYTHON_MODULE_RUN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"['"]-m['"]\s*,\s*['"]([A-Za-z_][\w.]*)['"]"#).expect("valid Python module-run regex")
});

fn is_test(path: &str, directory_cache: &mut FxHashMap<String, bool>) -> bool {
    if path.contains("//") || path.ends_with('/') {
        return is_test_path(Path::new(path));
    }
    let slash = path.rfind('/');
    let name = slash.map_or(path, |slash| &path[slash + 1..]);
    if name == PYTEST_CONFTEST || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
    {
        return true;
    }
    let Some(slash) = slash.filter(|slash| *slash > 0) else {
        return false;
    };
    let parent = &path[..slash];
    if let Some(cached) = directory_cache.get(parent) {
        return *cached;
    }
    let result = parent
        .split('/')
        .filter(|component| *component != ".")
        .any(holds_test_material);
    directory_cache.insert(parent.to_string(), result);
    result
}

fn ecosystem(path: &str) -> Option<&'static str> {
    let dot = path.rfind('.').map(|index| index as isize).unwrap_or(-1);
    let slash = path.rfind('/').map(|index| index as isize).unwrap_or(-1);
    if dot <= slash + 1 {
        return None;
    }
    let suffix = &path[dot as usize..];
    let lowercase = suffix.to_lowercase();
    if suffix == PYTHON_SUFFIX || lowercase == PYTHON_SUFFIX {
        return Some(PYTHON_ECOSYSTEM);
    }
    (SCRIPT_SUFFIXES.contains(&suffix) || SCRIPT_SUFFIXES.contains(&lowercase.as_str())).then_some(SCRIPT_ECOSYSTEM)
}

fn has_enough_lines(text: &str) -> bool {
    if text.contains('\r') && !text.contains('\n') {
        return text
            .split(|character| {
                matches!(
                    character,
                    '\r' | '\n'
                        | '\u{0b}'
                        | '\u{0c}'
                        | '\u{1c}'
                        | '\u{1d}'
                        | '\u{1e}'
                        | '\u{85}'
                        | '\u{2028}'
                        | '\u{2029}'
                )
            })
            .filter(|line| !line.trim().is_empty())
            .take(MIN_NON_BLANK_LINES)
            .count()
            >= MIN_NON_BLANK_LINES;
    }
    text.split('\n')
        .filter(|line| !line.trim().is_empty())
        .take(MIN_NON_BLANK_LINES)
        .count()
        >= MIN_NON_BLANK_LINES
}

fn file_facts(path: &str, source: &SourceFile) -> (bool, Vec<String>) {
    let text = source.text();
    let exempt = is_generated(text) || !has_enough_lines(text);
    let mut modules = Vec::new();
    if path.ends_with(PYTHON_SUFFIX) && text.contains("-m") {
        let mut seen = FxHashSet::default();
        for captures in PYTHON_MODULE_RUN.captures_iter(text) {
            let Some(module) = captures
                .get(1)
                .map(|found| found.as_str())
                .filter(|module| !module.is_empty())
            else {
                continue;
            };
            if seen.insert(module.to_string()) {
                modules.push(module.to_string());
            }
        }
    }
    (exempt, modules)
}

fn is_exempt(path: &str, source: &SourceFile, migration_cache: &mut FxHashMap<String, bool>) -> bool {
    let slash = path.rfind('/');
    let name = slash.map_or(path, |slash| &path[slash + 1..]);
    let two_dots = name.rfind('.').is_some_and(|dot| dot > 0 && name[..dot].contains('.'));
    let lowercase = if two_dots { name.to_lowercase() } else { String::new() };
    let bad_suffix = two_dots
        && (TYPE_DECLARATION_SUFFIXES
            .iter()
            .any(|suffix| lowercase.ends_with(suffix))
            || lowercase.contains(".stories.")
            || lowercase.contains(".config."));
    if EXEMPT_FILE_NAMES.contains(&name) || bad_suffix {
        return true;
    }
    if let Some(parent) = slash.filter(|slash| *slash > 0).map(|slash| &path[..slash]) {
        let migration = migration_cache.entry(parent.to_string()).or_insert_with(|| {
            parent.split('/').any(|component| {
                let component = component.to_lowercase();
                matches!(component.as_str(), "alembic" | "migrate") || component.contains("migration")
            })
        });
        if *migration {
            return true;
        }
    }
    if SCRIPT_INDEX_NAMES.contains(&name) {
        return is_pure_barrel(path, "");
    }
    if file_facts(path, source).0 {
        return true;
    }
    name == PACKAGE_INIT && is_pure_barrel(path, source.text())
}

fn parent_inits(directory: &str, inits: &FxHashSet<String>, cache: &mut FxHashMap<String, Vec<String>>) -> Vec<String> {
    if let Some(cached) = cache.get(directory) {
        return cached.clone();
    }
    let mut found = Vec::new();
    let mut current = directory.to_string();
    while !current.is_empty() {
        let init = format!("{current}/{PACKAGE_INIT}");
        if inits.contains(&init) {
            found.push(init);
        }
        current = match current.rfind('/') {
            Some(index) if index > 0 => current[..index].to_string(),
            _ => String::new(),
        };
    }
    if inits.contains(PACKAGE_INIT) {
        found.push(PACKAGE_INIT.to_string());
    }
    cache.insert(directory.to_string(), found.clone());
    found
}

fn resolve_module(
    module: &str,
    sources: &FxHashMap<String, SourceFile>,
    by_name: &mut FxHashMap<String, Vec<String>>,
    resolved: &mut FxHashMap<String, Vec<String>>,
) -> Vec<String> {
    if let Some(cached) = resolved.get(module) {
        return cached.clone();
    }
    if by_name.is_empty() {
        let mut paths: Vec<_> = sources.keys().collect();
        paths.sort();
        for path in paths {
            let name = path.rsplit('/').next().unwrap_or(path);
            by_name.entry(name.to_string()).or_default().push(path.clone());
        }
    }
    let relative = module.replace('.', "/");
    let last = module.rsplit('.').next().unwrap_or(module);
    let main = format!("{relative}/{PACKAGE_MAIN}");
    let module_file = format!("{relative}.py");
    let mut found: Vec<String> = by_name
        .get(&format!("{last}.py"))
        .into_iter()
        .flatten()
        .filter(|path| path.as_str() == module_file.as_str() || path.ends_with(&format!("/{module_file}")))
        .cloned()
        .collect();
    found.extend(
        by_name
            .get(PACKAGE_MAIN)
            .into_iter()
            .flatten()
            .filter(|path| path.as_str() == main.as_str() || path.ends_with(&format!("/{main}")))
            .cloned(),
    );
    resolved.insert(module.to_string(), found.clone());
    found
}

fn enqueue(targets: &[String], visited: &mut FxHashSet<String>, pending: &mut Vec<String>, skip: &str) {
    for target in targets {
        if target != skip && !visited.contains(target) {
            visited.insert(target.clone());
            pending.push(target.clone());
        }
    }
}

fn reachable_from(starts: &[String], graph: &ImportGraph) -> FxHashSet<String> {
    let mut outgoing: FxHashMap<String, Vec<String>> = FxHashMap::default();
    for edge in &graph.edges {
        if edge.source != edge.target {
            outgoing
                .entry(edge.source.clone())
                .or_default()
                .push(edge.target.clone());
        }
    }
    let inits: FxHashSet<String> = graph
        .sources
        .keys()
        .filter(|path| {
            path.ends_with(PACKAGE_INIT)
                && (path.as_str() == PACKAGE_INIT || path.ends_with(&format!("/{PACKAGE_INIT}")))
        })
        .cloned()
        .collect();
    let mut directory_inits = FxHashMap::default();
    let mut by_name = FxHashMap::default();
    let mut resolved = FxHashMap::default();
    let mut visited: FxHashSet<String> = starts.iter().cloned().collect();
    let mut pending = starts.to_vec();
    while let Some(current) = pending.pop() {
        if let Some(neighbors) = outgoing.get(&current) {
            enqueue(neighbors, &mut visited, &mut pending, "");
        }
        if !current.ends_with(PYTHON_SUFFIX) {
            continue;
        }
        if !inits.is_empty() {
            let directory = current
                .rfind('/')
                .filter(|slash| *slash > 0)
                .map(|slash| &current[..slash])
                .unwrap_or("");
            let parents = parent_inits(directory, &inits, &mut directory_inits);
            enqueue(&parents, &mut visited, &mut pending, "");
        }
        let Some(source) = graph.sources.get(&current) else {
            continue;
        };
        for module in file_facts(&current, source).1 {
            let targets = resolve_module(&module, &graph.sources, &mut by_name, &mut resolved);
            enqueue(&targets, &mut visited, &mut pending, &current);
        }
    }
    visited
}

fn evaluate(paths: &[String], graph: &ImportGraph) -> Vec<Finding> {
    let mut directory_tests = FxHashMap::default();
    let test_paths: FxHashSet<String> = graph
        .sources
        .keys()
        .filter(|path| is_test(path, &mut directory_tests))
        .cloned()
        .collect();
    let mut test_files: Vec<String> = test_paths
        .iter()
        .filter(|path| path.as_str() != PACKAGE_INIT && !path.ends_with(&format!("/{PACKAGE_INIT}")))
        .cloned()
        .collect();
    test_files.sort();
    let tested: FxHashSet<&str> = test_files.iter().filter_map(|path| ecosystem(path)).collect();
    if tested.is_empty() {
        return Vec::new();
    }
    let has_python = tested.contains(PYTHON_ECOSYSTEM);
    let both = tested.len() == 2;
    let reachable = reachable_from(&test_files, graph);
    let mut migration_cache = FxHashMap::default();
    let mut seen = FxHashSet::default();
    let mut untested = Vec::new();
    for path in paths {
        if !graph.sources.contains_key(path)
            || reachable.contains(path)
            || test_paths.contains(path)
            || seen.contains(path)
        {
            continue;
        }
        seen.insert(path.clone());
        if !both
            && (path.ends_with(PYTHON_SUFFIX) != has_python)
            && ecosystem(path).is_none_or(|ecosystem| !tested.contains(ecosystem))
        {
            continue;
        }
        let source = &graph.sources[path];
        if !is_exempt(path, source, &mut migration_cache) {
            untested.push(path.clone());
        }
    }
    untested.sort();
    untested
        .into_iter()
        .map(|path| Finding::code(path, 1, CHECK_ID, Severity::Warning, MESSAGE))
        .collect()
}

pub(super) fn run(context: &PathCheckContext<'_>) -> Vec<Finding> {
    let graph_paths = context.graph_files.unwrap_or(context.files);
    let graph = repository_import_graph(graph_paths);
    evaluate(context.files, &graph)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::edges::ImportEdge;

    fn python_body(prefix: &str) -> String {
        (0..10)
            .map(|index| format!("def {prefix}_{index}() -> int:\n    return {index}\n"))
            .collect()
    }

    fn script_body(prefix: &str) -> String {
        (0..7)
            .map(|index| format!("export function {prefix}{index}(): number {{\n  return {index};\n}}\n"))
            .collect()
    }

    fn make_graph(files: &[(&str, &str)], edges: &[(&str, &str)]) -> ImportGraph {
        let sources = files
            .iter()
            .map(|(path, text)| ((*path).to_string(), SourceFile::new(*path, *text)))
            .collect();
        let edges = edges
            .iter()
            .map(|(source, target)| ImportEdge::new(*source, *target, 1))
            .collect();
        ImportGraph { sources, edges }
    }

    fn paths(files: &[(&str, &str)]) -> Vec<String> {
        files.iter().map(|(path, _)| (*path).to_string()).collect()
    }

    #[test]
    fn flags_only_modules_unreachable_from_tests() {
        let tested = format!("from src.transitive import tr_0\n{}", python_body("tested"));
        let transitive = python_body("tr");
        let untested = python_body("orphan");
        let test = "from src.tested import tested_0\ndef test_ok() -> None:\n    assert tested_0() == 0\n";
        let files = [
            ("src/__init__.py", ""),
            ("src/tested.py", tested.as_str()),
            ("src/transitive.py", transitive.as_str()),
            ("src/untested.py", untested.as_str()),
            ("tests/test_app.py", test),
        ];
        let graph = make_graph(
            &files,
            &[
                ("tests/test_app.py", "src/tested.py"),
                ("src/tested.py", "src/transitive.py"),
            ],
        );
        let findings = evaluate(&paths(&files), &graph);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/untested.py");
        assert_eq!(findings[0].line, 1);
        assert_eq!(findings[0].severity, Severity::Warning);
        assert_eq!(findings[0].message, MESSAGE);
    }

    #[test]
    fn follows_script_edges_and_partitions_ecosystems() {
        let covered = format!("import {{ helper0 }} from './helper';\n{}", script_body("cov"));
        let helper = script_body("helper");
        let orphan = script_body("orphan");
        let test = "import { cov0 } from '../src/covered';\nexport const check = cov0;\n";
        let files = [
            ("src/covered.ts", covered.as_str()),
            ("src/helper.ts", helper.as_str()),
            ("src/orphan.ts", orphan.as_str()),
            ("tests/app.test.ts", test),
        ];
        let graph = make_graph(
            &files,
            &[
                ("tests/app.test.ts", "src/covered.ts"),
                ("src/covered.ts", "src/helper.ts"),
            ],
        );
        let findings = evaluate(&paths(&files), &graph);
        assert_eq!(
            findings.iter().map(|finding| finding.path.as_str()).collect::<Vec<_>>(),
            ["src/orphan.ts"]
        );

        let python = python_body("py");
        let script = script_body("ts");
        let python_test = "from src.app import py_0\ndef test_py() -> None:\n    assert py_0() == 0\n";
        let files = [
            ("src/app.py", python.as_str()),
            ("web/app.ts", script.as_str()),
            ("tests/test_app.py", python_test),
        ];
        let graph = make_graph(&files, &[("tests/test_app.py", "src/app.py")]);
        assert!(evaluate(&paths(&files), &graph).is_empty());
    }

    #[test]
    fn exempts_small_barrels_types_migrations_stories_and_generated_files() {
        let covered_python = python_body("cov");
        let covered_script = script_body("w");
        let large = python_body("x");
        let generated = format!("# @generated\n{large}");
        let script_large = script_body("s");
        let python_test = "from src.covered import cov_0\ndef test_ok() -> None:\n    assert cov_0() == 0\n";
        let script_test = "import { w0 } from './covered';\nexport const ok = w0;\n";
        let files = [
            ("src/covered.py", covered_python.as_str()),
            ("src/tiny.py", "def tiny() -> int:\n    return 1\n"),
            ("src/types.py", large.as_str()),
            ("src/schemas.py", large.as_str()),
            ("src/paths.py", large.as_str()),
            ("src/__main__.py", large.as_str()),
            ("src/generated_mod.py", generated.as_str()),
            ("migrations/001_init.py", large.as_str()),
            ("alembic/env.py", large.as_str()),
            ("tests/test_covered.py", python_test),
            ("web/covered.ts", covered_script.as_str()),
            ("web/index.ts", script_large.as_str()),
            ("web/ambient.d.ts", script_large.as_str()),
            ("web/Button.stories.tsx", script_large.as_str()),
            ("web/vite.config.ts", script_large.as_str()),
            ("web/covered.test.ts", script_test),
        ];
        let graph = make_graph(
            &files,
            &[
                ("tests/test_covered.py", "src/covered.py"),
                ("web/covered.test.ts", "web/covered.ts"),
            ],
        );
        assert!(evaluate(&paths(&files), &graph).is_empty());
    }

    #[test]
    fn follows_dash_m_parent_inits_and_package_main() {
        let init = python_body("init");
        let boot = python_body("boot");
        let module = python_body("mod");
        let main = python_body("main");
        let cli = python_body("cli");
        let test = concat!(
            "import sys\n",
            "from pkg.sub.mod import mod_0\n",
            "CMD = (sys.executable, \"-m\", \"pkg\")\n",
            "def test_ok() -> None:\n",
            "    assert mod_0() == 0\n",
        );
        let files = [
            ("pkg/__init__.py", init.as_str()),
            ("pkg/boot.py", boot.as_str()),
            ("pkg/sub/__init__.py", ""),
            ("pkg/sub/mod.py", module.as_str()),
            ("pkg/__main__.py", main.as_str()),
            ("pkg/cli.py", cli.as_str()),
            ("tests/test_pkg.py", test),
        ];
        let graph = make_graph(
            &files,
            &[
                ("tests/test_pkg.py", "pkg/sub/mod.py"),
                ("pkg/__init__.py", "pkg/boot.py"),
                ("pkg/__main__.py", "pkg/cli.py"),
            ],
        );
        assert!(evaluate(&paths(&files), &graph).is_empty());
    }

    #[test]
    fn counts_twenty_nonblank_lines_including_cr_only_files() {
        let cr_only = (0..20)
            .map(|index| format!("value_{index} = {index}"))
            .collect::<Vec<_>>()
            .join("\r");
        assert!(has_enough_lines(&cr_only));
        let nineteen = (0..19)
            .map(|index| format!("value_{index} = {index}"))
            .collect::<Vec<_>>()
            .join("\r");
        assert!(!has_enough_lines(&nineteen));
        assert!(!has_enough_lines("def tiny() -> int:\n    return 1\n"));
    }
}
