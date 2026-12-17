//! DEP-8: public facade and private internal boundaries.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use regex::RegexBuilder;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::python_string_value;
use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::files::paths::{is_ancestor, pure_path_string};
use crate::imports::barrels::SCRIPT_INDEX_NAMES;
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::dirname;
use crate::imports::python_statements::{PythonImport, parse_python_ast, python_imports};
use crate::imports::repository::graph::repository_import_graph;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::named_children;
use crate::syntax::node_text;

pub const CHECK_ID: &str = "DEP-8";
const PYTHON_INIT: &str = "__init__.py";
const ROOT_DIRS: &[&str] = &[".", "src", "app", "packages", "apps"];
const INTERNAL_FOLDERS: &[&str] = &["internal", "_internal"];
const PRIVATE_MESSAGE: &str =
    "imports private internal module '{}' across directory boundaries; expose a public contract instead";
const SUMMARY: &str = "Cross-directory imports that bypass a directory's public facade (index.{ts,tsx,js,jsx} with exports or a Python subpackage __init__.py re-exporting submodules in __all__) or import private modules (leading underscore files or internal/_internal directories). Tests are exempt.";

static SCRIPT_NOISE: LazyLock<regex::Regex> = LazyLock::new(|| {
    RegexBuilder::new(r#"//[^\n]*|/\*.*?\*/|'(?:\\.|[^'\\\n])*'|"(?:\\.|[^"\\\n])*"|`(?:\\.|[^`\\])*`"#)
        .dot_matches_new_line(true)
        .build()
        .expect("script noise regex")
});
static SCRIPT_EXPORT: LazyLock<regex::Regex> =
    LazyLock::new(|| regex::Regex::new(r"\bexport\b").expect("export regex"));
static SCRIPT_LINE_EXPORT: LazyLock<regex::Regex> = LazyLock::new(|| {
    RegexBuilder::new(r"^[ \t]*export\b")
        .multi_line(true)
        .build()
        .expect("line export regex")
});

type Facade = (String, FxHashSet<String>);
type FacadeDir = (String, String, String);

struct TestCache {
    dirs: FxHashMap<String, bool>,
}

impl TestCache {
    fn new() -> Self {
        Self {
            dirs: FxHashMap::default(),
        }
    }
}

fn path_name(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[index + 1..],
        None => path,
    }
}

fn dir_of(path: &str) -> String {
    let directory = dirname(path);
    if directory.is_empty() {
        String::from(".")
    } else {
        directory.to_string()
    }
}

fn facade_names() -> &'static [&'static str] {
    SCRIPT_INDEX_NAMES
}

/// `_is_test` with the per-directory cache used by the facade check.
fn is_test(path: &str, cache: &mut TestCache) -> bool {
    let slash = path.rfind('/');
    if path.contains("//") || slash.is_some_and(|index| index + 1 == path.len()) {
        return is_test_path(path);
    }
    let name = slash.map_or(path, |index| &path[index + 1..]);
    if name == PYTEST_CONFTEST || ((name.contains("test") || name.contains(".spec.")) && TEST_FILE_NAME.is_match(name))
    {
        return true;
    }
    let Some(slash) = slash else {
        return false;
    };
    if slash == 0 {
        return false;
    }
    let parent = &path[..slash];
    if let Some(cached) = cache.dirs.get(parent) {
        return *cached;
    }
    let result = parent.split('/').any(|part| part != "." && holds_test_material(part));
    cache.dirs.insert(parent.to_string(), result);
    result
}

fn field_children<'a>(node: Node<'a>, field: &str) -> Vec<Node<'a>> {
    let mut cursor = node.walk();
    node.children_by_field_name(field, &mut cursor).collect()
}

fn import_local(text: &str, node: Node<'_>) -> String {
    if node.kind() == "aliased_import" {
        if let Some(alias) = node.child_by_field_name("alias") {
            return node_text(text, alias).to_string();
        }
    }
    node_text(text, node).to_string()
}

fn python_exports(text: &str, package: &str) -> FxHashSet<String> {
    if !text.contains("__all__") {
        return FxHashSet::default();
    }
    let Some(tree) = parse_python_ast(text) else {
        return FxHashSet::default();
    };
    let mut exports: FxHashSet<String> = FxHashSet::default();
    let mut imported: Vec<String> = Vec::new();
    for statement in named_children(tree.root_node()) {
        if statement.kind() == "import_from_statement" {
            let raw_module = statement
                .child_by_field_name("module_name")
                .map(|module| node_text(text, module))
                .unwrap_or("");
            let level = raw_module.bytes().take_while(|byte| *byte == b'.').count();
            let module = raw_module.trim_start_matches('.');
            if level == 1 || (level == 0 && !module.is_empty() && module.split('.').any(|part| part == package)) {
                for name in field_children(statement, "name") {
                    imported.push(import_local(text, name));
                }
            }
            continue;
        }
        if statement.kind() != "expression_statement" {
            continue;
        }
        let children = named_children(statement);
        let Some(assignment) = children.first().copied() else {
            continue;
        };
        if assignment.kind() != "assignment" {
            continue;
        }
        let Some(right) = assignment.child_by_field_name("right") else {
            continue;
        };
        if !matches!(right.kind(), "list" | "tuple") {
            continue;
        }
        let targets_all = assignment
            .child_by_field_name("left")
            .is_some_and(|left| match left.kind() {
                "identifier" => node_text(text, left) == "__all__",
                "pattern_list" | "tuple_pattern" | "expression_list" => named_children(left)
                    .iter()
                    .any(|target| target.kind() == "identifier" && node_text(text, *target) == "__all__"),
                _ => false,
            });
        if !targets_all {
            continue;
        }
        for element in named_children(right) {
            if element.kind() != "string" {
                continue;
            }
            if let Some(value) = python_string_value(text, element) {
                exports.insert(value);
            }
        }
    }
    let ok = !exports.is_empty() && imported.iter().any(|local| exports.contains(local));
    if ok { exports } else { FxHashSet::default() }
}

fn pure_parent(path: &str) -> String {
    let normalized = pure_path_string(path);
    if matches!(normalized.as_str(), "." | "/" | "//") {
        return normalized;
    }
    let parent = dirname(&normalized);
    if parent.is_empty() {
        String::from(".")
    } else {
        parent.to_string()
    }
}

fn pure_parents(path: &str) -> Vec<String> {
    let mut parents = Vec::new();
    let mut current = pure_path_string(path);
    loop {
        let parent = pure_parent(&current);
        if parent == current {
            if parents.last() != Some(&parent) {
                parents.push(parent);
            }
            break;
        }
        parents.push(parent.clone());
        current = parent;
    }
    parents
}

fn private_owner(path: &str) -> Option<String> {
    if !path.contains("/_") && !path.contains("internal") && !path.starts_with('_') {
        return None;
    }
    let parts: Vec<&str> = path
        .split('/')
        .filter(|part| !part.is_empty() && *part != ".")
        .collect();
    let (name, parents) = parts.split_last()?;
    let dot = name.rfind('.');
    let stem = match dot {
        Some(index) if index > 0 && index < name.len() - 1 => &name[..index],
        _ => name,
    };
    let prefix = if path.starts_with('/') { "/" } else { "" };
    if stem.starts_with('_') && !(stem.starts_with("__") && stem.ends_with("__")) && stem != "__root" {
        return Some(if parents.is_empty() {
            if prefix.is_empty() {
                String::from(".")
            } else {
                prefix.to_string()
            }
        } else {
            format!("{prefix}{}", parents.join("/"))
        });
    }
    if !path.contains("internal") {
        return None;
    }
    let index = parents.iter().rposition(|part| INTERNAL_FOLDERS.contains(part))?;
    let owner = if index > 0 {
        format!("{prefix}{}", parents[..index].join("/"))
    } else if prefix.is_empty() {
        String::from(".")
    } else {
        prefix.to_string()
    };
    if ROOT_DIRS.contains(&owner.as_str()) {
        Some(format!("{prefix}{}", parents[..=index].join("/")))
    } else {
        Some(owner)
    }
}

struct FacadeContext<'a> {
    potential: FxHashMap<(String, bool), Vec<String>>,
    resolved: FxHashMap<(String, bool), Option<Facade>>,
    sources: &'a FxHashMap<String, SourceFile>,
    imports: FxHashMap<String, Vec<PythonImport>>,
}

impl<'a> FacadeContext<'a> {
    fn new(potential: FxHashMap<(String, bool), Vec<String>>, sources: &'a FxHashMap<String, SourceFile>) -> Self {
        Self {
            potential,
            resolved: FxHashMap::default(),
            sources,
            imports: FxHashMap::default(),
        }
    }

    fn resolve(&mut self, key: &(String, bool)) -> Option<Facade> {
        if let Some(cached) = self.resolved.get(key) {
            return cached.clone();
        }
        let (directory, is_python) = key;
        let mut candidates = self.potential.get(key).cloned().unwrap_or_default();
        if candidates.len() > 1 {
            candidates.sort();
        }
        let mut found: Option<Facade> = None;
        for path in candidates.iter().rev() {
            let Some(source) = self.sources.get(path) else {
                continue;
            };
            let text = source.text();
            if *is_python {
                let package = path_name(directory);
                let exports = python_exports(text, package);
                if !exports.is_empty() {
                    found = Some((path.clone(), exports));
                    break;
                }
                continue;
            }
            if !text.contains("export") {
                continue;
            }
            if !text.contains("/*") && !text.contains('`') && SCRIPT_LINE_EXPORT.is_match(text) {
                found = Some((path.clone(), FxHashSet::default()));
                break;
            }
            let cleaned = SCRIPT_NOISE.replace_all(text, " ");
            if SCRIPT_EXPORT.is_match(&cleaned) {
                found = Some((path.clone(), FxHashSet::default()));
                break;
            }
        }
        self.resolved.insert(key.clone(), found.clone());
        found
    }

    fn uses_python(&mut self, edge: &ImportEdge, facade_dir: &str, exports: &FxHashSet<String>) -> bool {
        if !edge.source.ends_with(".py") || exports.is_empty() {
            return false;
        }
        let target_dir = dir_of(&edge.target);
        let target_name = path_name(&edge.target);
        let dot = target_name.rfind('.');
        let mut child = match dot {
            Some(index) if index > 0 && index < target_name.len() - 1 => target_name[..index].to_string(),
            _ => target_name.to_string(),
        };
        if target_dir != facade_dir {
            child = if target_name == PYTHON_INIT && dir_of(&target_dir) == facade_dir {
                path_name(&target_dir).to_string()
            } else {
                String::new()
            };
        }
        if child.is_empty() || !exports.contains(&child) {
            return false;
        }
        let Some(source) = self.sources.get(&edge.source) else {
            return false;
        };
        let imports = self
            .imports
            .entry(edge.source.clone())
            .or_insert_with(|| python_imports(source.text()));
        let package = path_name(facade_dir);
        let suffix = format!(".{package}");
        imports.iter().any(|statement| {
            statement.line == edge.line
                && statement.names.iter().any(|name| name == &child)
                && (statement.module == package || statement.module.ends_with(&suffix))
        })
    }
}

fn dir_facades(
    start: &str,
    target: &str,
    potential: &FxHashMap<(String, bool), Vec<String>>,
    cache: &mut FxHashMap<(String, bool), Vec<FacadeDir>>,
    python: bool,
) -> Vec<FacadeDir> {
    if target.contains("//") || target.starts_with('/') || target.starts_with("./") {
        let mut facades = Vec::new();
        for directory in pure_parents(target).iter().rev() {
            let key = (directory.clone(), python);
            if let Some(paths) = potential.get(&key) {
                let only = if paths.len() == 1 {
                    paths[0].clone()
                } else {
                    String::new()
                };
                facades.push((directory.clone(), format!("{directory}/"), only));
            }
        }
        return facades;
    }
    let mut missing: Vec<String> = Vec::new();
    let mut directory = start.to_string();
    let mut guard = 0usize;
    while directory != "." && !cache.contains_key(&(directory.clone(), python)) {
        missing.push(directory.clone());
        directory = dir_of(&directory);
        guard += 1;
        if guard > 10_000 {
            break;
        }
    }
    let mut dirs = cache.get(&(directory, python)).cloned().unwrap_or_default();
    for directory in missing.iter().rev() {
        if let Some(paths) = potential.get(&(directory.clone(), python)) {
            let only = if paths.len() == 1 {
                paths[0].clone()
            } else {
                String::new()
            };
            dirs.push((directory.clone(), format!("{directory}/"), only));
        }
        cache.insert((directory.clone(), python), dirs.clone());
    }
    dirs
}

struct DstInfo {
    ddir: String,
    owner: Option<String>,
    cdirs: Vec<FacadeDir>,
    is_python: bool,
    double_slash: bool,
}

fn potential_facades(
    sources: &FxHashMap<String, SourceFile>,
    checked: &FxHashMap<String, String>,
    tests: &mut TestCache,
) -> FxHashMap<(String, bool), Vec<String>> {
    let mut potential: FxHashMap<(String, bool), Vec<String>> = FxHashMap::default();
    for path in sources.keys() {
        let name = path_name(path);
        if !facade_names().contains(&name) && name != PYTHON_INIT {
            continue;
        }
        let directory = dir_of(path);
        if ROOT_DIRS.contains(&directory.as_str()) || (!checked.contains_key(path) && is_test(path, tests)) {
            continue;
        }
        let parent = if name == PYTHON_INIT {
            dirname(&directory).to_string()
        } else {
            String::new()
        };
        let sibling_init = if parent.is_empty() {
            String::from(PYTHON_INIT)
        } else {
            format!("{parent}/{PYTHON_INIT}")
        };
        if name != PYTHON_INIT || sources.contains_key(&sibling_init) {
            potential
                .entry((directory, name == PYTHON_INIT))
                .or_default()
                .push(path.clone());
        }
    }
    potential
}

fn dst_info(
    dst: &str,
    checked: &FxHashMap<String, String>,
    tests: &mut TestCache,
    potential: &FxHashMap<(String, bool), Vec<String>>,
    facades: &mut FxHashMap<(String, bool), Vec<FacadeDir>>,
) -> Option<DstInfo> {
    if !checked.contains_key(dst) && is_test(dst, tests) {
        return None;
    }
    let ddir = checked.get(dst).cloned().unwrap_or_else(|| dir_of(dst));
    let is_python = dst.ends_with(".py");
    let cdirs = if potential.is_empty() {
        Vec::new()
    } else {
        dir_facades(&ddir, dst, potential, facades, is_python)
    };
    let owner = private_owner(dst);
    let double_slash = dst.contains("//") || dst.starts_with("./");
    (owner.is_some() || !cdirs.is_empty()).then_some(DstInfo {
        ddir,
        owner,
        cdirs,
        is_python,
        double_slash,
    })
}

fn violation(
    edge: &ImportEdge,
    source_dir: &str,
    info: &DstInfo,
    context: &mut FacadeContext<'_>,
    double_slash: bool,
) -> Option<Finding> {
    if let Some(owner) = &info.owner
        && source_dir != owner
        && !is_ancestor(owner, source_dir)
    {
        return Some(Finding::code(
            edge.source.clone(),
            edge.line,
            CHECK_ID,
            Severity::Error,
            PRIVATE_MESSAGE.replace("{}", &edge.target),
        ));
    }
    for (directory, directory_slash, only) in &info.cdirs {
        if source_dir == directory
            || source_dir.starts_with(directory_slash)
            || &edge.target == only
            || ((double_slash || info.double_slash) && is_ancestor(directory, source_dir))
        {
            continue;
        }
        let Some(facade) = context.resolve(&(directory.clone(), info.is_python)) else {
            continue;
        };
        if edge.target == facade.0 {
            continue;
        }
        if context.uses_python(edge, directory, &facade.1) {
            return None;
        }
        return Some(Finding::code(
            edge.source.clone(),
            edge.line,
            CHECK_ID,
            Severity::Error,
            format!(
                "bypasses facade '{}' by importing internal module '{}'; import from the directory facade instead",
                facade.0, edge.target
            ),
        ));
    }
    None
}

pub fn check_facade_boundaries(ctx: &PathCheckContext) -> Vec<Finding> {
    let paths = ctx.files;
    if paths.is_empty() {
        return Vec::new();
    }
    let graph = repository_import_graph(paths);
    let mut tests = TestCache::new();
    let mut checked: FxHashMap<String, String> = FxHashMap::default();
    for path in paths {
        if graph.sources.contains_key(path) && !is_test(path, &mut tests) {
            checked.insert(path.clone(), dir_of(path));
        }
    }
    if checked.is_empty() {
        return Vec::new();
    }
    let potential = potential_facades(&graph.sources, &checked, &mut tests);
    let mut context = FacadeContext::new(potential, &graph.sources);
    let mut facades: FxHashMap<(String, bool), Vec<FacadeDir>> = FxHashMap::default();
    let mut infos: FxHashMap<String, Option<DstInfo>> = FxHashMap::default();
    let mut tagged: BTreeMap<(String, usize, String), Finding> = BTreeMap::new();
    let mut previous_source = "";
    let mut source_dir: Option<&String> = None;
    let mut double_slash = false;
    for edge in &graph.edges {
        if edge.source != previous_source {
            previous_source = &edge.source;
            source_dir = checked.get(&edge.source);
            double_slash = source_dir.is_some_and(|dir| dir.contains("//") || dir.starts_with("./"));
        }
        let Some(source_directory) = source_dir else {
            continue;
        };
        if edge.source == edge.target {
            continue;
        }
        if !infos.contains_key(&edge.target) {
            let info = dst_info(&edge.target, &checked, &mut tests, &context.potential, &mut facades);
            infos.insert(edge.target.clone(), info);
        }
        let Some(Some(info)) = infos.get(&edge.target) else {
            continue;
        };
        if source_directory == &info.ddir {
            continue;
        }
        if let Some(finding) = violation(edge, source_directory, info, &mut context, double_slash) {
            tagged.insert((edge.source.clone(), edge.line, edge.target.clone()), finding);
        }
    }
    tagged.into_values().collect()
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Public Facade and Private Internal Boundaries",
    summary: SUMMARY,
    run: check_facade_boundaries,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::architecture_a::test_support::{TempRepo, run_path_check, write_tree};

    fn phase(findings: &[Finding]) -> Vec<(String, Severity)> {
        findings
            .iter()
            .filter(|finding| finding.check_id == CHECK_ID)
            .map(|finding| (finding.path.clone(), finding.severity))
            .collect()
    }

    #[test]
    fn flags_ts_facade_bypass_and_allows_facade_imports() {
        let repo = TempRepo::new("dep8-ts");
        write_tree(
            repo.path(),
            &[
                ("src/billing/index.ts", "export { charge } from './service';\n"),
                (
                    "src/billing/service.ts",
                    "import { tax } from './tax';\nexport const charge = () => tax;\n",
                ),
                ("src/billing/tax.ts", "export const tax = 1;\n"),
                (
                    "src/orders/good.ts",
                    "import { charge } from '../billing';\nexport const ok = charge();\n",
                ),
                (
                    "src/orders/bad.ts",
                    "import { tax } from '../billing/tax';\nexport const bad = tax;\n",
                ),
            ],
        );
        let paths: Vec<String> = [
            "src/billing/index.ts",
            "src/billing/service.ts",
            "src/billing/tax.ts",
            "src/orders/good.ts",
            "src/orders/bad.ts",
        ]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/orders/bad.ts");
        assert_eq!(findings[0].line, 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(findings[0].message.contains("bypasses facade 'src/billing/index.ts'"));
        assert!(findings[0].message.contains("'src/billing/tax.ts'"));
    }

    #[test]
    fn flags_python_subpackage_facade_bypass_and_allows_exported_submodules() {
        let repo = TempRepo::new("dep8-python");
        write_tree(
            repo.path(),
            &[
                ("pkg/__init__.py", ""),
                (
                    "pkg/billing/__init__.py",
                    "from pkg.billing import public_mod\nfrom pkg.billing.service import charge\n__all__ = ['charge', 'public_mod']\n",
                ),
                ("pkg/billing/public_mod.py", "VALUE = 1\n"),
                (
                    "pkg/billing/service.py",
                    "from pkg.billing.tax import rate\ndef charge() -> int:\n    return rate\n",
                ),
                ("pkg/billing/tax.py", "rate = 2\n"),
                (
                    "pkg/orders/good.py",
                    "from pkg.billing import charge, public_mod\ndef ok() -> int:\n    return charge() + public_mod.VALUE\n",
                ),
                (
                    "pkg/orders/bad.py",
                    "from pkg.billing.tax import rate\ndef bad() -> int:\n    return rate\n",
                ),
            ],
        );
        let paths: Vec<String> = [
            "pkg/__init__.py",
            "pkg/billing/__init__.py",
            "pkg/billing/public_mod.py",
            "pkg/billing/service.py",
            "pkg/billing/tax.py",
            "pkg/orders/good.py",
            "pkg/orders/bad.py",
        ]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "pkg/orders/bad.py");
        assert!(
            findings[0]
                .message
                .contains("bypasses facade 'pkg/billing/__init__.py'")
        );
    }

    #[test]
    fn ignores_root_index_and_top_level_python_package_init() {
        let repo = TempRepo::new("dep8-roots");
        write_tree(
            repo.path(),
            &[
                ("src/index.ts", "export { item } from './item';\n"),
                ("src/item.ts", "export const item = 1;\n"),
                (
                    "src/orders/use.ts",
                    "import { item } from '../item';\nexport const out = item;\n",
                ),
                ("pkg/__init__.py", "from pkg.a import one\n__all__ = ['one']\n"),
                ("pkg/a.py", "one = 1\n"),
                ("other/b.py", "from pkg.a import one\ntwo = one\n"),
            ],
        );
        let paths: Vec<String> = [
            "src/index.ts",
            "src/item.ts",
            "src/orders/use.ts",
            "pkg/__init__.py",
            "pkg/a.py",
            "other/b.py",
        ]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
        assert!(run_path_check(repo.path(), &paths, check_facade_boundaries).is_empty());
    }

    #[test]
    fn flags_cross_directory_private_underscore_imports_and_deduplicates() {
        let repo = TempRepo::new("dep8-private");
        write_tree(
            repo.path(),
            &[
                ("pkg/__init__.py", ""),
                ("pkg/billing/__init__.py", ""),
                ("pkg/billing/_secret.py", "A = 1\nB = 2\n"),
                ("pkg/billing/service.py", "from pkg.billing._secret import A\nX = A\n"),
                ("pkg/billing/sub/__init__.py", ""),
                (
                    "pkg/billing/sub/worker.py",
                    "from pkg.billing._secret import B\nY = B\n",
                ),
                ("pkg/orders/__init__.py", ""),
                (
                    "pkg/orders/checkout.py",
                    "from pkg.billing._secret import A, B\nZ = A + B\n",
                ),
            ],
        );
        let paths: Vec<String> = [
            "pkg/__init__.py",
            "pkg/billing/__init__.py",
            "pkg/billing/_secret.py",
            "pkg/billing/service.py",
            "pkg/billing/sub/__init__.py",
            "pkg/billing/sub/worker.py",
            "pkg/orders/__init__.py",
            "pkg/orders/checkout.py",
        ]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "pkg/orders/checkout.py");
        assert_eq!(findings[0].line, 1);
        assert!(
            findings[0]
                .message
                .contains("imports private internal module 'pkg/billing/_secret.py'")
        );
    }

    #[test]
    fn flags_internal_folder_imports_across_boundaries_but_allows_owner_and_tests() {
        let repo = TempRepo::new("dep8-internal");
        write_tree(
            repo.path(),
            &[
                ("src/billing/internal/calc.ts", "export const calc = 1;\n"),
                (
                    "src/billing/service.ts",
                    "import { calc } from './internal/calc';\nexport const run = calc;\n",
                ),
                (
                    "src/orders/bad.ts",
                    "import { calc } from '../billing/internal/calc';\nexport const bad = calc;\n",
                ),
                ("src/internal/root_secret.ts", "export const secret = 2;\n"),
                (
                    "src/app_feature/bad_root.ts",
                    "import { secret } from '../internal/root_secret';\nexport const s = secret;\n",
                ),
                (
                    "tests/billing.test.ts",
                    "import { calc } from '../src/billing/internal/calc';\nexport const t = calc;\n",
                ),
            ],
        );
        let paths: Vec<String> = [
            "src/billing/internal/calc.ts",
            "src/billing/service.ts",
            "src/orders/bad.ts",
            "src/internal/root_secret.ts",
            "src/app_feature/bad_root.ts",
            "tests/billing.test.ts",
        ]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(
            phase(&findings),
            vec![
                ("src/app_feature/bad_root.ts".to_string(), Severity::Error),
                ("src/orders/bad.ts".to_string(), Severity::Error)
            ]
        );
    }

    #[test]
    fn allows_tanstack_router_root_route_import() {
        let repo = TempRepo::new("dep8-router");
        write_tree(
            repo.path(),
            &[
                ("src/routes/__root.tsx", "export const Route = {};\n"),
                (
                    "src/router.tsx",
                    "import { Route } from './routes/__root';\nexport const root = Route;\n",
                ),
            ],
        );
        let paths = vec!["src/routes/__root.tsx".to_string(), "src/router.tsx".to_string()];
        assert!(run_path_check(repo.path(), &paths, check_facade_boundaries).is_empty());
    }

    #[test]
    fn honors_aliased_python_facade_exports() {
        let repo = TempRepo::new("dep8-python-alias");
        write_tree(
            repo.path(),
            &[
                ("pkg/__init__.py", ""),
                (
                    "pkg/billing/__init__.py",
                    "from pkg.billing.service import charge as bill\n__all__ = ['bill']\n",
                ),
                ("pkg/billing/service.py", "def charge() -> int:\n    return 1\n"),
                ("pkg/orders/good.py", "from pkg.billing import bill\nX = bill\n"),
                (
                    "pkg/orders/bad.py",
                    "from pkg.billing.service import charge\nY = charge\n",
                ),
            ],
        );
        let paths = vec![
            String::from("pkg/__init__.py"),
            String::from("pkg/billing/__init__.py"),
            String::from("pkg/billing/service.py"),
            String::from("pkg/orders/good.py"),
            String::from("pkg/orders/bad.py"),
        ];
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "pkg/orders/bad.py");
        assert!(
            findings[0]
                .message
                .contains("bypasses facade 'pkg/billing/__init__.py'")
        );
    }

    #[test]
    fn prefers_the_sorted_last_facade_candidate() {
        let repo = TempRepo::new("dep8-multiple");
        write_tree(
            repo.path(),
            &[
                ("src/billing/index.ts", "export { tax } from './tax';\n"),
                ("src/billing/index.tsx", "export { tax } from './tax';\n"),
                ("src/billing/tax.ts", "export const tax = 1;\n"),
                (
                    "src/orders/bad.ts",
                    "import { tax } from '../billing/tax';\nexport const bad = tax;\n",
                ),
            ],
        );
        let paths = vec![
            String::from("src/billing/index.ts"),
            String::from("src/billing/index.tsx"),
            String::from("src/billing/tax.ts"),
            String::from("src/orders/bad.ts"),
        ];
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(findings.len(), 1);
        assert!(findings[0].message.contains("bypasses facade 'src/billing/index.tsx'"));
    }

    #[test]
    fn keys_python_and_script_facades_independently_in_the_same_directory() {
        let repo = TempRepo::new("dep8-keys");
        write_tree(
            repo.path(),
            &[
                ("pkg/__init__.py", ""),
                (
                    "pkg/billing/__init__.py",
                    "from pkg.billing.service import charge\n__all__ = ['charge']\n",
                ),
                ("pkg/billing/service.py", "def charge() -> int:\n    return 1\n"),
                ("pkg/billing/secret_py.py", "VAL = 2\n"),
                ("pkg/billing/index.ts", "export { pay } from './pay';\n"),
                ("pkg/billing/pay.ts", "export const pay = 1;\n"),
                ("pkg/billing/secret_ts.ts", "export const s = 2;\n"),
                ("pkg/orders/bad.py", "from pkg.billing.secret_py import VAL\nX = VAL\n"),
                (
                    "pkg/orders/bad.ts",
                    "import { s } from '../billing/secret_ts';\nexport const y = s;\n",
                ),
            ],
        );
        let paths: Vec<String> = [
            "pkg/__init__.py",
            "pkg/billing/__init__.py",
            "pkg/billing/service.py",
            "pkg/billing/secret_py.py",
            "pkg/billing/index.ts",
            "pkg/billing/pay.ts",
            "pkg/billing/secret_ts.ts",
            "pkg/orders/bad.py",
            "pkg/orders/bad.ts",
        ]
        .iter()
        .map(|path| (*path).to_string())
        .collect();
        let findings = run_path_check(repo.path(), &paths, check_facade_boundaries);
        assert_eq!(
            phase(&findings),
            vec![
                ("pkg/orders/bad.py".to_string(), Severity::Error),
                ("pkg/orders/bad.ts".to_string(), Severity::Error)
            ]
        );
    }
}
