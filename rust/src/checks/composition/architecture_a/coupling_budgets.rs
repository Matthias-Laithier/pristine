//! DEP-9: module fan-out and unstable hub budgets.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::files::path_roles::{JEST_TEST_FOLDER, PYTEST_CONFTEST, TEST_FILE_NAME, holds_test_material, is_test_path};
use crate::files::paths::is_ancestor;
use crate::imports::barrels::{SCRIPT_INDEX_NAMES, is_pure_barrel_source};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::paths::dirname;
use crate::imports::repository::graph::repository_import_graph;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "DEP-9";
const PYTHON_INIT: &str = "__init__.py";
const FAN_OUT_WARN: usize = 12;
const FAN_OUT_ERROR: usize = 20;
const HUB_MIN_CA: usize = 8;
const HUB_MIN_CE: usize = 5;
const HUB_MAX_INSTABILITY: f64 = 0.35;
const SKIP_BASENAMES: &[&str] = &[
    "index.ts",
    "index.tsx",
    "index.js",
    "index.jsx",
    "index.mts",
    "index.cts",
    "index.mjs",
    "index.cjs",
    "main.py",
    "app.py",
    "cli.py",
    "registry.py",
    "App.tsx",
    "index.tsx",
    "__main__.py",
    "routes.py",
    "router.ts",
    "router.tsx",
];

struct TestCache {
    tests: FxHashMap<String, bool>,
    directories: FxHashMap<String, bool>,
}

impl TestCache {
    fn new() -> Self {
        Self {
            tests: FxHashMap::default(),
            directories: FxHashMap::default(),
        }
    }
}

fn path_name(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[index + 1..],
        None => path,
    }
}

fn is_test_str(path: &str, cache: &mut TestCache) -> bool {
    if path.contains("//") || path.ends_with('/') {
        return is_test_path(path);
    }
    let slash = path.rfind('/');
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
    if let Some(cached) = cache.directories.get(parent) {
        return *cached;
    }
    let result = parent
        .split('/')
        .any(|part| !part.is_empty() && part != "." && (holds_test_material(part) || part == JEST_TEST_FOLDER));
    cache.directories.insert(parent.to_string(), result);
    result
}

fn cached_is_test(path: &str, cache: &mut TestCache) -> bool {
    if let Some(cached) = cache.tests.get(path) {
        return *cached;
    }
    let result = is_test_str(path, cache);
    cache.tests.insert(path.to_string(), result);
    result
}

fn dir_of(path: &str, cache: &mut FxHashMap<String, String>) -> String {
    if let Some(cached) = cache.get(path) {
        return cached.clone();
    }
    let directory = if path.contains("//") {
        let directory = dirname(path);
        if directory.is_empty() {
            String::from(".")
        } else {
            directory.to_string()
        }
    } else {
        match path.rfind('/') {
            None => String::from("."),
            Some(0) => String::from("/"),
            Some(index) => path[..index].to_string(),
        }
    };
    cache.insert(path.to_string(), directory.clone());
    directory
}

fn is_local_package_import(source_dir: &str, target_dir: &str) -> bool {
    if source_dir == "/" || !source_dir.contains('/') {
        return false;
    }
    if target_dir == source_dir {
        return true;
    }
    if source_dir.contains("//")
        || target_dir.contains("//")
        || source_dir.starts_with("./")
        || target_dir.starts_with("./")
    {
        return is_ancestor(source_dir, target_dir);
    }
    target_dir.len() > source_dir.len()
        && target_dir.as_bytes()[source_dir.len()] == b'/'
        && target_dir.starts_with(source_dir)
}

type Coupling = (
    FxHashMap<String, FxHashSet<String>>,
    FxHashMap<String, FxHashSet<String>>,
    FxHashMap<String, FxHashSet<String>>,
);

fn coupling_sets(edges: &[ImportEdge], candidates: &FxHashSet<String>, tests: &mut TestCache) -> Coupling {
    let mut efferent: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
    let mut afferent: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
    let mut init_afferent: FxHashMap<String, FxHashSet<String>> = FxHashMap::default();
    let mut directories: FxHashMap<String, String> = FxHashMap::default();
    for edge in edges {
        let source_in = candidates.contains(&edge.source);
        let target_in = candidates.contains(&edge.target);
        if edge.source == edge.target || (!source_in && !target_in) {
            continue;
        }
        if (!source_in && cached_is_test(&edge.source, tests)) || (!target_in && cached_is_test(&edge.target, tests)) {
            continue;
        }
        if source_in {
            let source_directory = dir_of(&edge.source, &mut directories);
            let target_directory = dir_of(&edge.target, &mut directories);
            if !is_local_package_import(&source_directory, &target_directory) {
                efferent
                    .entry(edge.source.clone())
                    .or_default()
                    .insert(edge.target.clone());
            }
        }
        if !target_in {
            continue;
        }
        let name = path_name(&edge.source);
        if name == PYTHON_INIT {
            init_afferent
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
        } else if !SCRIPT_INDEX_NAMES.contains(&name) {
            afferent
                .entry(edge.target.clone())
                .or_default()
                .insert(edge.source.clone());
        }
    }
    (efferent, afferent, init_afferent)
}

fn is_py_barrel(path: &str, sources: &FxHashMap<String, SourceFile>, cache: &mut FxHashMap<String, bool>) -> bool {
    if let Some(cached) = cache.get(path) {
        return *cached;
    }
    let result = sources.get(path).is_some_and(is_pure_barrel_source);
    cache.insert(path.to_string(), result);
    result
}

fn hub_finding(
    path: &str,
    ce: usize,
    base_ca: usize,
    init_imports: Option<&FxHashSet<String>>,
    sources: &FxHashMap<String, SourceFile>,
    barrels: &mut FxHashMap<String, bool>,
) -> Option<Finding> {
    let ca = base_ca
        + init_imports.map_or(0, |imports| {
            imports
                .iter()
                .filter(|import| !is_py_barrel(import, sources, barrels))
                .count()
        });
    if ca < HUB_MIN_CA || ce as f64 / (ca + ce) as f64 <= HUB_MAX_INSTABILITY {
        return None;
    }
    Some(Finding::code(
        path,
        1,
        CHECK_ID,
        Severity::Warning,
        format!(
            "unstable hub ({ca} importers, {ce} internal imports); extract stable contracts into a leaf module with minimal dependencies"
        ),
    ))
}

fn module_findings(
    path: &str,
    efferent: &FxHashMap<String, FxHashSet<String>>,
    afferent: &FxHashMap<String, FxHashSet<String>>,
    init_afferent: &FxHashMap<String, FxHashSet<String>>,
    sources: &FxHashMap<String, SourceFile>,
    barrels: &mut FxHashMap<String, bool>,
) -> Vec<Finding> {
    let empty = FxHashSet::default();
    let ce = efferent.get(path).unwrap_or(&empty).len();
    let base_ca = afferent.get(path).unwrap_or(&empty).len();
    let init_imports = init_afferent.get(path);
    let may_fan_out = ce > FAN_OUT_WARN;
    let may_hub = ce >= HUB_MIN_CE && base_ca + init_imports.map_or(0, |imports| imports.len()) >= HUB_MIN_CA;
    if !may_fan_out && !may_hub {
        return Vec::new();
    }
    if path_name(path) == PYTHON_INIT && is_py_barrel(path, sources, barrels) {
        return Vec::new();
    }
    let mut findings = Vec::new();
    if may_fan_out {
        let severity = if ce > FAN_OUT_ERROR {
            Severity::Error
        } else {
            Severity::Warning
        };
        findings.push(Finding::code(
            path,
            1,
            CHECK_ID,
            severity,
            format!(
                "imports {ce} internal modules (target {FAN_OUT_WARN}, hard limit {FAN_OUT_ERROR}); split orchestration or introduce a facade"
            ),
        ));
    }
    if may_hub && let Some(finding) = hub_finding(path, ce, base_ca, init_imports, sources, barrels) {
        findings.push(finding);
    }
    findings
}

pub fn check_coupling_budgets(ctx: &PathCheckContext) -> Vec<Finding> {
    let mut tests = TestCache::new();
    let mut seen: FxHashSet<&String> = FxHashSet::default();
    let mut candidates: Vec<String> = Vec::new();
    for path in ctx.files {
        if !seen.insert(path) {
            continue;
        }
        if SKIP_BASENAMES.contains(&path_name(path)) {
            continue;
        }
        let is_test = is_test_str(path, &mut tests);
        tests.tests.insert(path.clone(), is_test);
        if !is_test {
            candidates.push(path.clone());
        }
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    candidates.sort();
    let graph = repository_import_graph(ctx.files);
    let active: Vec<String> = candidates
        .into_iter()
        .filter(|path| graph.sources.contains_key(path))
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let active_set: FxHashSet<String> = active.iter().cloned().collect();
    let (efferent, afferent, init_afferent) = coupling_sets(&graph.edges, &active_set, &mut tests);
    let mut barrels: FxHashMap<String, bool> = FxHashMap::default();
    let mut findings = Vec::new();
    for path in &active {
        findings.extend(module_findings(
            path,
            &efferent,
            &afferent,
            &init_afferent,
            &graph.sources,
            &mut barrels,
        ));
    }
    findings
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Module Fan-Out and Unstable Hubs",
    summary: "Measures per-module internal efferent coupling (Ce, excluding intra-package helpers in nested feature directories) and afferent coupling (Ca). Warns when Ce > 12, errors when Ce > 20, and warns on unstable hubs (Ca >= 8, Ce >= 5, Ce / (Ca + Ce) > 0.35). Skips tests, pure barrels, and composition roots.",
    run: check_coupling_budgets,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::architecture_a::test_support::{TempRepo, run_path_check, write_tree};

    fn fan_out_tree(count: usize, filename: &str) -> Vec<(String, String)> {
        let mut files: Vec<(String, String)> = (0..count)
            .map(|index| {
                (
                    format!("src/m{index}.ts"),
                    format!("export const v{index} = {index};\n"),
                )
            })
            .collect();
        let imports = (0..count)
            .map(|index| format!("import {{ v{index} }} from './m{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        let total = (0..count)
            .map(|index| format!("v{index}"))
            .collect::<Vec<_>>()
            .join(" + ");
        files.push((
            filename.to_string(),
            format!("{imports}\nexport const total = {total};\n"),
        ));
        files
    }

    fn check(repo: &TempRepo, files: &[(String, String)]) -> Vec<Finding> {
        write_tree(repo.path(), files);
        let paths: Vec<String> = files.iter().map(|(path, _)| path.clone()).collect();
        run_path_check(repo.path(), &paths, check_coupling_budgets)
    }

    #[test]
    fn fan_out_thresholds_allow_12_warn_13_and_error_21() {
        let ok = TempRepo::new("dep9-ok");
        assert!(check(&ok, &fan_out_tree(12, "src/orchestrator.ts")).is_empty());

        let warn = TempRepo::new("dep9-warn");
        let findings = check(&warn, &fan_out_tree(13, "src/orchestrator.ts"));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Warning);
        assert_eq!(findings[0].path, "src/orchestrator.ts");
        assert_eq!(findings[0].line, 1);
        assert!(
            findings[0]
                .message
                .contains("imports 13 internal modules (target 12, hard limit 20)")
        );

        let error = TempRepo::new("dep9-error");
        let findings = check(&error, &fan_out_tree(21, "src/orchestrator.ts"));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert!(findings[0].message.contains("imports 21 internal modules"));
    }

    #[test]
    fn flags_python_fan_out_over_target() {
        let repo = TempRepo::new("dep9-python");
        let mut files: Vec<(String, String)> = vec![("pkg/__init__.py".to_string(), String::new())];
        for index in 0..13 {
            files.push((format!("pkg/mod_{index}.py"), format!("V{index} = {index}\n")));
        }
        let imports = (0..13)
            .map(|index| format!("from pkg.mod_{index} import V{index}"))
            .collect::<Vec<_>>()
            .join("\n");
        let total = (0..13).map(|index| format!("V{index}")).collect::<Vec<_>>().join(" + ");
        files.push((
            String::from("pkg/orchestrator.py"),
            format!("{imports}\nTOTAL = {total}\n"),
        ));
        let findings = check(&repo, &files);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "pkg/orchestrator.py");
        assert_eq!(findings[0].severity, Severity::Warning);
        assert!(findings[0].message.contains("imports 13 internal modules"));
    }

    #[test]
    fn flags_unstable_hub_and_allows_stable_hub_and_leaf() {
        let unstable = TempRepo::new("dep9-unstable");
        let mut tree: Vec<(String, String)> = (0..5)
            .map(|index| {
                (
                    format!("src/d{index}.ts"),
                    format!("export const d{index} = {index};\n"),
                )
            })
            .collect();
        let dep_imports = (0..5)
            .map(|index| format!("import {{ d{index} }} from './d{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        tree.push((
            String::from("src/hub.ts"),
            format!("{dep_imports}\nexport const hub = d0 + d1 + d2 + d3 + d4;\n"),
        ));
        for index in 0..8 {
            tree.push((
                format!("src/c{index}.ts"),
                format!("import {{ hub }} from './hub';\nexport const c{index} = hub;\n"),
            ));
        }
        let findings = check(&unstable, &tree);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].path, "src/hub.ts");
        assert_eq!(findings[0].severity, Severity::Warning);
        assert!(
            findings[0]
                .message
                .contains("unstable hub (8 importers, 5 internal imports)")
        );

        let stable = TempRepo::new("dep9-stable");
        let mut stable_tree = tree.clone();
        stable_tree.push((
            String::from("src/c8.ts"),
            "import { hub } from './hub';\nexport const c8 = hub;\n".to_string(),
        ));
        stable_tree.push((
            String::from("src/c9.ts"),
            "import { hub } from './hub';\nexport const c9 = hub;\n".to_string(),
        ));
        assert!(check(&stable, &stable_tree).is_empty());

        let leaf = TempRepo::new("dep9-leaf");
        let mut leaf_tree: Vec<(String, String)> = (0..4)
            .map(|index| {
                (
                    format!("src/d{index}.ts"),
                    format!("export const d{index} = {index};\n"),
                )
            })
            .collect();
        let leaf_imports = (0..4)
            .map(|index| format!("import {{ d{index} }} from './d{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        leaf_tree.push((
            String::from("src/contract.ts"),
            format!("{leaf_imports}\nexport const contract = d0 + d1 + d2 + d3;\n"),
        ));
        for index in 0..10 {
            leaf_tree.push((
                format!("src/c{index}.ts"),
                format!("import {{ contract }} from './contract';\nexport const c{index} = contract;\n"),
            ));
        }
        assert!(check(&leaf, &leaf_tree).is_empty());
    }

    #[test]
    fn skips_composition_roots_pure_barrels_and_tests() {
        let repo = TempRepo::new("dep9-skips");
        let mut files: Vec<(String, String)> = (0..15)
            .map(|index| {
                (
                    format!("src/m{index}.ts"),
                    format!("export const v{index} = {index};\n"),
                )
            })
            .collect();
        let exports = (0..15)
            .map(|index| format!("export {{ v{index} }} from './m{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        let imports = (0..15)
            .map(|index| format!("import {{ v{index} }} from './m{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        files.push((String::from("src/index.ts"), format!("{exports}\n")));
        files.push((
            String::from("src/router.ts"),
            format!("{imports}\nexport const r = v0;\n"),
        ));
        files.push((
            String::from("src/App.tsx"),
            format!("{imports}\nexport const App = () => v0;\n"),
        ));
        let test_imports = (0..15)
            .map(|index| format!("import {{ v{index} }} from '../src/m{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        files.push((
            String::from("tests/all.test.ts"),
            format!("{test_imports}\nexport const ok = v0;\n"),
        ));
        assert!(check(&repo, &files).is_empty());
    }

    #[test]
    fn excludes_intra_package_siblings_and_respects_checked_subset() {
        let nested = TempRepo::new("dep9-nested");
        let mut files: Vec<(String, String)> = (0..9)
            .map(|index| {
                (
                    format!("src/shared/s{index}.ts"),
                    format!("export const s{index} = {index};\n"),
                )
            })
            .collect();
        for index in 0..4 {
            files.push((
                format!("src/features/billing/h{index}.ts"),
                format!("export const h{index} = {index};\n"),
            ));
        }
        let external = (0..9)
            .map(|index| format!("import {{ s{index} }} from '../../shared/s{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        let local = (0..4)
            .map(|index| format!("import {{ h{index} }} from './h{index}';"))
            .collect::<Vec<_>>()
            .join("\n");
        files.push((
            String::from("src/features/billing/service.ts"),
            format!("{external}\n{local}\nexport const run = s0 + h0;\n"),
        ));
        assert!(check(&nested, &files).is_empty());

        let subset = TempRepo::new("dep9-subset");
        let over = fan_out_tree(14, "src/orchestrator.ts");
        write_tree(subset.path(), &over);
        let paths = vec![String::from("src/m0.ts")];
        assert!(run_path_check(subset.path(), &paths, check_coupling_budgets).is_empty());
    }
}
