//! DEP-7: repository architecture contract (layers, boundaries, isolated
//! features, forbidden imports, and ownership).

mod layers;
mod ownership;

use std::path::Path;

use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::contract::{
    BoundaryRule, ForbiddenImportRule, RepoContract, contract_relative, load_contract, matches_glob,
};
use crate::files::paths::{exists, pure_path_string, pure_posix_parts};
use crate::imports::edges::{ImportEdge, SourceFile};
use crate::imports::repository::graph::repository_import_graph;
use crate::reports::findings::{Finding, Severity};

pub const CHECK_ID: &str = "DEP-7";

fn isolated_group(path: &str, pattern: &str) -> Option<String> {
    let parts = pure_posix_parts(path);
    let cleaned = pattern.trim_end_matches('/');
    let pattern_parts = pure_posix_parts(cleaned);
    if parts.len() <= pattern_parts.len() {
        return None;
    }
    let prefix = join_parts(&parts[..pattern_parts.len()]);
    matches_glob(&prefix, cleaned).then_some(prefix)
}

fn join_parts(parts: &[&str]) -> String {
    let mut prefix = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index == 0 && (*part == "/" || *part == "//") {
            prefix.push_str(part);
        } else {
            if !prefix.is_empty() && !prefix.ends_with('/') {
                prefix.push('/');
            }
            prefix.push_str(part);
        }
    }
    pure_path_string(&prefix)
}

fn edge_boundary_finding(
    edge: &ImportEdge,
    rule: &BoundaryRule,
    rel_paths: &FxHashMap<String, String>,
) -> Option<Finding> {
    let source = rel_paths.get(&edge.source)?;
    if !matches_glob(source, &rule.source) {
        return None;
    }
    let target = rel_paths.get(&edge.target)?;
    if !rule.forbid.iter().any(|item| matches_glob(target, item)) {
        return None;
    }
    let suffix = if rule.reason.is_empty() {
        String::new()
    } else {
        format!("; {}", rule.reason)
    };
    Some(Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!("forbidden cross-boundary import of '{}'{suffix}", edge.target),
    ))
}

fn boundary_findings(
    edges: &[ImportEdge],
    checked: &FxHashSet<String>,
    rules: &[BoundaryRule],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for edge in edges.iter().filter(|edge| checked.contains(&edge.source)) {
        for rule in rules {
            if let Some(finding) = edge_boundary_finding(edge, rule, rel_paths) {
                findings.push(finding);
            }
        }
    }
    findings
}

fn edge_isolated_finding(edge: &ImportEdge, pattern: &str, rel_paths: &FxHashMap<String, String>) -> Option<Finding> {
    let source_feature = isolated_group(rel_paths.get(&edge.source)?, pattern)?;
    let target_feature = isolated_group(rel_paths.get(&edge.target)?, pattern)?;
    if source_feature == target_feature {
        return None;
    }
    Some(Finding::code(
        edge.source.clone(),
        edge.line,
        CHECK_ID,
        Severity::Error,
        format!(
            "isolated feature '{source_feature}' imports sibling feature '{target_feature}' ({}); extract shared contracts to a lower shared module",
            edge.target
        ),
    ))
}

fn isolated_findings(
    edges: &[ImportEdge],
    checked: &FxHashSet<String>,
    patterns: &[String],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for edge in edges.iter().filter(|edge| checked.contains(&edge.source)) {
        for pattern in patterns {
            if let Some(finding) = edge_isolated_finding(edge, pattern, rel_paths) {
                findings.push(finding);
            }
        }
    }
    findings
}

fn import_rule_finding(path: &str, imported: &str, line: usize, rule: &ForbiddenImportRule) -> Option<Finding> {
    if !ownership::module_matches(imported, &rule.module) {
        return None;
    }
    let suffix = if rule.reason.is_empty() {
        String::new()
    } else {
        format!("; {}", rule.reason)
    };
    Some(Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Error,
        format!("forbidden import '{imported}'{suffix}"),
    ))
}

fn file_forbidden_findings(
    source: &SourceFile,
    rules: &[ForbiddenImportRule],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    let relative = rel_paths.get(&source.path).map(String::as_str).unwrap_or(&source.path);
    let active: Vec<&ForbiddenImportRule> = rules
        .iter()
        .filter(|rule| !rule.allow_in.iter().any(|pattern| matches_glob(relative, pattern)))
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let mut findings = Vec::new();
    for (imported, line) in ownership::external_imports(source) {
        for rule in &active {
            if let Some(finding) = import_rule_finding(&source.path, &imported, line, rule) {
                findings.push(finding);
            }
        }
    }
    findings
}

fn forbidden_import_findings(
    sources: &FxHashMap<String, SourceFile>,
    checked: &FxHashSet<String>,
    rules: &[ForbiddenImportRule],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut paths: Vec<&String> = checked.iter().collect();
    paths.sort();
    let mut findings = Vec::new();
    for path in paths {
        if let Some(source) = sources.get(path) {
            findings.extend(file_forbidden_findings(source, rules, rel_paths));
        }
    }
    findings
}

fn ownership_findings(
    sources: &FxHashMap<String, SourceFile>,
    checked: &FxHashSet<String>,
    rules: &[crate::contract::OwnershipRule],
    rel_paths: &FxHashMap<String, String>,
) -> Vec<Finding> {
    if rules.is_empty() {
        return Vec::new();
    }
    let mut paths: Vec<&String> = checked.iter().collect();
    paths.sort();
    let mut findings = Vec::new();
    for path in paths {
        if let Some(source) = sources.get(path) {
            findings.extend(ownership::file_ownership_findings(source, rules, rel_paths));
        }
    }
    findings
}

fn load_for_paths(paths: &[String]) -> (Option<RepoContract>, Option<Finding>) {
    let anchor = paths.iter().find(|path| exists(path.as_str())).map_or_else(
        || Path::new(".").to_path_buf(),
        |path| Path::new(path.as_str()).to_path_buf(),
    );
    match load_contract(Some(&anchor)) {
        Ok(contract) => (Some(contract), None),
        Err(error) => (
            None,
            Some(Finding::verification(
                error.path,
                1,
                CHECK_ID,
                Severity::Error,
                error.message,
            )),
        ),
    }
}

pub fn check_contract_boundaries(ctx: &PathCheckContext) -> Vec<Finding> {
    let paths = ctx.files;
    let (contract, error_finding) = load_for_paths(paths);
    if let Some(finding) = error_finding {
        return vec![finding];
    }
    let Some(contract) = contract else {
        return Vec::new();
    };
    if !contract.has_architecture_rules() {
        return Vec::new();
    }
    let checked: FxHashSet<String> = paths.iter().cloned().collect();
    let graph = repository_import_graph(paths);
    let mut all_paths: FxHashSet<&str> = graph.sources.keys().map(String::as_str).collect();
    all_paths.extend(checked.iter().map(String::as_str));
    for edge in &graph.edges {
        all_paths.insert(edge.source.as_str());
        all_paths.insert(edge.target.as_str());
    }
    let root_dir = contract.root_dir.as_deref();
    let rel_paths: FxHashMap<String, String> = all_paths
        .into_iter()
        .map(|path| (path.to_string(), contract_relative(path, root_dir)))
        .collect();
    let mut findings = layers::layer_findings(&graph.edges, &checked, &contract.layers, &rel_paths);
    findings.extend(boundary_findings(
        &graph.edges,
        &checked,
        &contract.boundaries,
        &rel_paths,
    ));
    findings.extend(isolated_findings(
        &graph.edges,
        &checked,
        &contract.isolated,
        &rel_paths,
    ));
    findings.extend(forbidden_import_findings(
        &graph.sources,
        &checked,
        &contract.forbidden_imports,
        &rel_paths,
    ));
    findings.extend(ownership_findings(
        &graph.sources,
        &checked,
        &contract.ownership,
        &rel_paths,
    ));
    findings
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Repository Architecture Contract",
    summary: "Enforces optional pristine.toml or [tool.pristine] layers (direct and transitive one-way top-down flow), cross-boundary import restrictions, isolated sibling feature directories, forbidden module imports, and declarative ownership rules.",
    run: check_contract_boundaries,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::architecture_a::test_support::{TempRepo, run_path_check, with_repo, write_tree};
    use crate::reports::outcomes::Outcome;

    fn dep7(findings: &[Finding]) -> Vec<(String, usize, Severity)> {
        findings
            .iter()
            .filter(|finding| finding.check_id == CHECK_ID)
            .map(|finding| (finding.path.clone(), finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn enforces_top_down_layers() {
        let repo = TempRepo::new("dep7-layers");
        write_tree(
            repo.path(),
            &[
                ("pristine.toml", "layers = [\"api\", \"services\", \"domain\"]\n"),
                ("pkg/__init__.py", ""),
                ("pkg/api/__init__.py", ""),
                ("pkg/api/dto.py", "DTO = 1\n"),
                ("pkg/services/__init__.py", ""),
                ("pkg/domain/__init__.py", ""),
                ("pkg/domain/order.py", "from pkg.api.dto import DTO\nVALUE = DTO\n"),
                (
                    "pkg/services/order.py",
                    "from pkg.domain.order import VALUE\nVALUE2 = VALUE\n",
                ),
            ],
        );
        let paths = vec!["pkg/domain/order.py".to_string(), "pkg/services/order.py".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![("pkg/domain/order.py".to_string(), 1, Severity::Error)]
        );
        assert!(
            findings[0]
                .message
                .contains("layer 'domain' imports broader layer 'api'")
        );
    }

    #[test]
    fn flags_isolated_features_and_forbidden_imports() {
        let repo = TempRepo::new("dep7-isolated");
        write_tree(
            repo.path(),
            &[
                (
                    "pristine.toml",
                    "isolated = [\"src/features/*\"]\nservice_dirs = [\"adapters\"]\nexclude = [\"generated/**\"]\n\n[[forbidden_imports]]\nmodule = \"requests\"\nreason = \"use httpx instead\"\nallow_in = [\"adapters/**\"]\n",
                ),
                ("src/features/auth/index.ts", "export const user = 1;\n"),
                (
                    "src/features/billing/pay.ts",
                    "import { user } from '../auth/index';\nexport const bill = user;\n",
                ),
                ("app/client.py", "import requests\nCLIENT = requests\n"),
                ("adapters/http_adapter.py", "import requests\nCLIENT = requests\n"),
                ("generated/noise.py", "value = 1\n"),
            ],
        );
        let paths = vec![
            "src/features/billing/pay.ts".to_string(),
            "app/client.py".to_string(),
            "adapters/http_adapter.py".to_string(),
        ];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![
                ("src/features/billing/pay.ts".to_string(), 1, Severity::Error),
                ("app/client.py".to_string(), 1, Severity::Error)
            ]
        );
        assert!(findings[0].message.contains("isolated feature 'src/features/billing'"));
        assert!(findings[1].message.contains("use httpx instead"));
    }

    #[test]
    fn reports_transitive_layer_bypass_chain() {
        let repo = TempRepo::new("dep7-transitive");
        write_tree(
            repo.path(),
            &[
                ("pristine.toml", "layers = [\"api\", \"services\", \"domain\"]\n"),
                ("pkg/__init__.py", ""),
                ("pkg/api/__init__.py", ""),
                ("pkg/api/dto.py", "DTO = 1\n"),
                ("pkg/utils/__init__.py", ""),
                ("pkg/utils/bridge.py", "from pkg.api.dto import DTO\nBRIDGED = DTO\n"),
                ("pkg/domain/__init__.py", ""),
                (
                    "pkg/domain/order.py",
                    "from pkg.utils.bridge import BRIDGED\nVALUE = BRIDGED\n",
                ),
            ],
        );
        let paths = vec!["pkg/domain/order.py".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![("pkg/domain/order.py".to_string(), 1, Severity::Error)]
        );
        assert!(
            findings[0]
                .message
                .contains("pkg/domain/order.py -> pkg/utils/bridge.py -> pkg/api/dto.py")
        );
    }

    #[test]
    fn enforces_ownership_imports_and_calls_in_python_and_typescript() {
        let repo = TempRepo::new("dep7-ownership");
        write_tree(
            repo.path(),
            &[
                (
                    "pristine.toml",
                    "[[ownership]]\nonly_in = [\"src/db/**\"]\nimports = [\"sqlite3\"]\ncalls = [\"sqlite3.connect\", \"create_engine\"]\nreason = \"database access belongs in src/db\"\n\n[[ownership]]\nonly_in = [\"src/http/**\"]\ncalls = [\"fetch\"]\n",
                ),
                ("src/db/repo.py", "import sqlite3\nCONN = sqlite3.connect(':memory:')\n"),
                ("src/app.py", "import sqlite3 as sq\nCONN = sq.connect(':memory:')\n"),
                ("src/http/client.ts", "export const run = () => fetch('/api');\n"),
                (
                    "src/ui/page.ts",
                    "function fetch(url: string) { return url; }\nexport const load = () => fetch('/api');\n",
                ),
            ],
        );
        let paths = vec![
            "src/db/repo.py".to_string(),
            "src/app.py".to_string(),
            "src/http/client.ts".to_string(),
            "src/ui/page.ts".to_string(),
        ];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![
                ("src/app.py".to_string(), 1, Severity::Error),
                ("src/app.py".to_string(), 2, Severity::Error),
                ("src/ui/page.ts".to_string(), 2, Severity::Error),
            ]
        );
        assert!(findings[0].message.contains("ownership violation: import 'sqlite3'"));
        assert!(
            findings[1]
                .message
                .contains("ownership violation: call 'sqlite3.connect'")
        );
    }

    #[test]
    fn ignores_commented_js_import_aliases_in_ownership_checks() {
        let repo = TempRepo::new("dep7-comments");
        write_tree(
            repo.path(),
            &[
                (
                    "pristine.toml",
                    "[[ownership]]\nonly_in = [\"src/http/**\"]\ncalls = [\"fetch\"]\n",
                ),
                (
                    "src/ui/page.ts",
                    "// import { fetch as f } from './http';\n/* import { fetch as g } from './http'; */\nconst f = (x: string) => x;\nconst g = (x: string) => x;\nexport const out = f('a') + g('b');\n",
                ),
            ],
        );
        let paths = vec!["src/ui/page.ts".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert!(dep7(&findings).is_empty());
    }

    #[test]
    fn reports_memoized_transitive_violation_for_each_source() {
        let repo = TempRepo::new("dep7-memo");
        write_tree(
            repo.path(),
            &[
                ("pristine.toml", "layers = [\"api\", \"domain\"]\n"),
                ("pkg/__init__.py", ""),
                ("pkg/api/__init__.py", ""),
                ("pkg/api/dto.py", "DTO = 1\n"),
                ("pkg/utils/__init__.py", ""),
                ("pkg/utils/bridge.py", "from pkg.api.dto import DTO\nVAL = DTO\n"),
                ("pkg/domain/__init__.py", ""),
                ("pkg/domain/a.py", "from pkg.utils.bridge import VAL\nA = VAL\n"),
                ("pkg/domain/b.py", "from pkg.utils.bridge import VAL\nB = VAL\n"),
            ],
        );
        let paths = vec!["pkg/domain/a.py".to_string(), "pkg/domain/b.py".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![
                ("pkg/domain/a.py".to_string(), 1, Severity::Error),
                ("pkg/domain/b.py".to_string(), 1, Severity::Error)
            ]
        );
    }

    #[test]
    fn reports_invalid_contract_as_incomplete_verification() {
        let repo = TempRepo::new("dep7-invalid");
        write_tree(
            repo.path(),
            &[
                ("pristine.toml", "unknown_option = [\"oops\"]\n"),
                ("app.py", "value = 1\n"),
            ],
        );
        let paths = vec!["app.py".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 1);
        assert_eq!(findings[0].severity, Severity::Error);
        assert_eq!(findings[0].kind, crate::reports::findings::FindingKind::Verification);
        assert!(findings[0].message.contains("unknown key in pristine contract"));
    }

    #[test]
    fn reads_pyproject_tool_pristine_boundaries() {
        let repo = TempRepo::new("dep7-pyproject");
        write_tree(
            repo.path(),
            &[
                (
                    "pyproject.toml",
                    "[tool.pristine]\n[[tool.pristine.boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/web/**\"]\nreason = \"keep domain pure\"\n",
                ),
                ("src/web/view.ts", "export const view = 1;\n"),
                (
                    "src/domain/model.ts",
                    "import { view } from '../web/view';\nexport const model = view;\n",
                ),
            ],
        );
        let paths = vec!["src/domain/model.ts".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![("src/domain/model.ts".to_string(), 1, Severity::Error)]
        );
        assert!(findings[0].message.contains("keep domain pure"));
    }

    #[test]
    fn exempts_tests_and_enforces_contract_from_subdirectory() {
        let repo = TempRepo::new("dep7-subdir");
        write_tree(
            repo.path(),
            &[
                (
                    "pristine.toml",
                    "layers = [\"api\", \"domain\"]\nservice_dirs = [\"src/adapters\"]\n[[boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/api/**\"]\n",
                ),
                ("src/api/dto.ts", "export const dto = 1;\n"),
                (
                    "src/domain/order.ts",
                    "import { dto } from '../api/dto';\nexport const order = dto;\n",
                ),
                (
                    "tests/domain/order.test.ts",
                    "import { dto } from '../../src/api/dto';\nexpect(dto).toBe(1);\n",
                ),
            ],
        );
        let nested = repo.path().join("src");
        let paths = vec![
            String::from("domain/order.ts"),
            String::from("../tests/domain/order.test.ts"),
        ];
        let findings = with_repo(&nested, || {
            let outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
            let context = PathCheckContext {
                files: &paths,
                outcomes: &outcomes,
                graph_files: None,
            };
            check_contract_boundaries(&context)
        });
        assert_eq!(
            dep7(&findings),
            vec![
                ("domain/order.ts".to_string(), 1, Severity::Error),
                ("domain/order.ts".to_string(), 1, Severity::Error)
            ]
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.message.contains("layer 'domain'"))
        );
        assert!(
            findings
                .iter()
                .any(|finding| finding.message.contains("forbidden cross-boundary import"))
        );
        assert!(findings.iter().all(|finding| finding.path == "domain/order.ts"));
    }

    #[test]
    fn resolves_tsconfig_path_aliases_for_layers() {
        let repo = TempRepo::new("dep7-tsconfig");
        write_tree(
            repo.path(),
            &[
                (
                    "tsconfig.json",
                    "{\"compilerOptions\": {\"baseUrl\": \".\", \"paths\": {\"@/*\": [\"src/*\"]}}}\n",
                ),
                ("pristine.toml", "layers = [\"api\", \"domain\"]\n"),
                ("src/api/dto.ts", "export const dto = 1;\n"),
                (
                    "src/domain/order.ts",
                    "import { dto } from '@/api/dto';\nexport const order = dto;\n",
                ),
            ],
        );
        let paths = vec!["src/domain/order.ts".to_string()];
        let findings = run_path_check(repo.path(), &paths, check_contract_boundaries);
        assert_eq!(
            dep7(&findings),
            vec![("src/domain/order.ts".to_string(), 1, Severity::Error)]
        );
    }
}
