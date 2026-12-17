//! Project inspection entry point and check-group metadata.

use std::path::Path;

use rustc_hash::FxHashMap;

use crate::project::contract::{ContractError, RepoContract, load_contract};
use crate::project::repository::loading::{Project, load_project};
use crate::project::repository::paths::full_match;
use crate::project::{automation, gates, installs, layout, lockfiles, runtimes, strict_mode};
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::reports::report::{Report, build_report};

type ProjectCheck = fn(&Project) -> Vec<Finding>;

/// Catalog metadata for the four project check groups.
pub const CHECK_GROUPS: &[(&str, &str, &str)] = &[
    (
        "PROJ-1",
        "Makefile Contract",
        "Root Makefile targets and component Makefile locations.",
    ),
    (
        "PROJ-2",
        "Verification Gates",
        "The complete gate includes the fast gate.",
    ),
    (
        "PROJ-3",
        "Static Analysis",
        "Supported formatter, lint, type-checker configuration and gate commands.",
    ),
    (
        "PROJ-4",
        "Reproducible Dependencies",
        "Supported lockfiles, frozen installs and runtime declarations.",
    ),
];

fn project_checks() -> Vec<ProjectCheck> {
    let mut checks: Vec<ProjectCheck> = Vec::new();
    checks.extend_from_slice(layout::CHECKS);
    checks.extend_from_slice(gates::CHECKS);
    checks.extend_from_slice(automation::CHECKS);
    checks.extend_from_slice(strict_mode::CHECKS);
    checks.extend_from_slice(lockfiles::CHECKS);
    checks.extend_from_slice(installs::CHECKS);
    checks.extend_from_slice(runtimes::CHECKS);
    checks
}

fn contract_globs(contract: &RepoContract) -> Vec<(&'static str, String)> {
    let mut globs: Vec<(&'static str, String)> = Vec::new();
    for boundary in &contract.boundaries {
        globs.push(("boundaries.from", boundary.source.clone()));
        globs.extend(
            boundary
                .forbid
                .iter()
                .map(|pattern| ("boundaries.forbid", pattern.clone())),
        );
    }
    globs.extend(contract.isolated.iter().map(|pattern| ("isolated", pattern.clone())));
    for rule in &contract.ownership {
        globs.extend(
            rule.only_in
                .iter()
                .map(|pattern| ("ownership.only_in", pattern.clone())),
        );
    }
    let mut unique: Vec<(&'static str, String)> = Vec::new();
    for entry in globs {
        if !unique.contains(&entry) {
            unique.push(entry);
        }
    }
    unique
}

/// `PurePath.full_match`, also trying the pattern as a directory subtree.
fn matches_glob(path: &str, pattern: &str) -> bool {
    let cleaned = pattern.trim_end_matches('/');
    !cleaned.is_empty() && (full_match(path, cleaned) || full_match(path, &format!("{cleaned}/**")))
}

fn project_root_text(project: &Project) -> String {
    project.root.to_string_lossy().replace('\\', "/")
}

fn stale_contract_globs(project: &Project, contract: &RepoContract) -> Vec<Finding> {
    let Some(source_path) = &contract.source_path else {
        return Vec::new();
    };
    let root_matches = contract
        .root_dir
        .as_deref()
        .is_some_and(|root_dir| root_dir == project_root_text(project));
    if project.files.is_empty() || !root_matches {
        return Vec::new();
    }
    contract_globs(contract)
        .into_iter()
        .filter(|(_, pattern)| !project.files.iter().any(|path| matches_glob(path, pattern)))
        .map(|(section, pattern)| {
            Finding::code(
                source_path.clone(),
                1,
                "PROJ-3",
                Severity::Warning,
                format!("stale contract glob '{pattern}' in {section} matches no files in the repository"),
            )
        })
        .collect()
}

/// Inspect a repository root and aggregate every project finding.
pub fn inspect_project(directory: &Path) -> Report {
    let project = load_project(directory);
    let mut findings: Vec<Finding> = Vec::new();
    for check in project_checks() {
        findings.extend(check(&project));
    }
    match load_contract(directory) {
        Err(ContractError { path, message }) => {
            findings.push(Finding::verification(path, 1, "PROJ-3", Severity::Error, message))
        }
        Ok(contract) => findings.extend(stale_contract_globs(&project, &contract)),
    }
    let mut outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
    for path in project.reader.checked.borrow().iter() {
        outcomes.insert(project.shown(path), Outcome::Checked(CheckedOutcome::new(Vec::new())));
    }
    for (path, reason) in project.reader.unchecked.borrow().iter() {
        outcomes.insert(project.shown(path), Outcome::Unchecked(reason.clone()));
    }
    build_report(&outcomes, findings, Vec::new())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::project::tests_support::TempProject;
    use crate::reports::findings::FindingKind;

    fn inspect(files: &[(&str, &str)]) -> (TempProject, Report) {
        let project = TempProject::new();
        for (path, content) in files {
            project.write(path, content);
        }
        let report = inspect_project(&project.path());
        (project, report)
    }

    fn messages(report: &Report, check_id: &str) -> Vec<(Severity, String)> {
        report
            .findings
            .iter()
            .filter(|finding| finding.check_id == check_id)
            .map(|finding| (finding.severity, finding.message.clone()))
            .collect()
    }

    #[test]
    fn current_repository_project_check_is_clean() {
        let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
        let Some(root) = manifest_dir
            .ancestors()
            .find(|directory| directory.join("Makefile").exists() && directory.join("pyproject.toml").exists())
        else {
            return;
        };
        let report = inspect_project(root);
        assert!(
            report.findings.is_empty(),
            "project self-check must report zero findings: {:#?}",
            report.findings
        );
    }

    #[test]
    fn stale_contract_globs_are_warnings_in_contract_order() {
        let (_project, report) = inspect(&[
            (
                "pristine.toml",
                "isolated = [\"src/features/*\", \"src/missing_features/*\"]\n\n[[boundaries]]\nfrom = \"src/domain/**\"\nforbid = [\"src/web/**\", \"src/ghost/**\"]\n\n[[ownership]]\nonly_in = [\"src/db/**\", \"src/nowhere/**\"]\nimports = [\"sqlite3\"]\n",
            ),
            ("src/features/auth/login.py", "VALUE = 1\n"),
            ("src/domain/order.py", "VALUE = 1\n"),
            ("src/web/view.py", "VALUE = 1\n"),
            ("src/db/repo.py", "VALUE = 1\n"),
        ]);
        assert_eq!(
            messages(&report, "PROJ-3"),
            vec![
                (
                    Severity::Warning,
                    "stale contract glob 'src/ghost/**' in boundaries.forbid matches no files in the repository"
                        .to_string()
                ),
                (
                    Severity::Warning,
                    "stale contract glob 'src/missing_features/*' in isolated matches no files in the repository"
                        .to_string()
                ),
                (
                    Severity::Warning,
                    "stale contract glob 'src/nowhere/**' in ownership.only_in matches no files in the repository"
                        .to_string()
                ),
            ]
        );
    }

    #[test]
    fn contract_excludes_broad_source_patterns() {
        let (_project, report) = inspect(&[("pristine.toml", "exclude = [\"src/**\"]\n")]);
        assert_eq!(
            messages(&report, "PROJ-3"),
            vec![(
                Severity::Error,
                "pristine contract excludes broad source patterns (src/**); restrict exclude to generated or vendored paths"
                    .to_string()
            )]
        );
    }

    #[test]
    fn contract_validation_errors_are_verification_findings() {
        let (_project, report) = inspect(&[("pristine.toml", "service_dirs = [1]\n")]);
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.message.contains("service_dirs"))
            .expect("contract error");
        assert_eq!(finding.check_id, "PROJ-3");
        assert_eq!(finding.kind, FindingKind::Verification);
        assert_eq!(finding.severity, Severity::Error);
        assert_eq!(
            finding.message,
            "pristine contract.service_dirs must be a list of non-empty strings"
        );
    }

    #[test]
    fn contracts_load_from_pyproject_and_prefer_pristine_toml() {
        let (_project, report) = inspect(&[
            (
                "pyproject.toml",
                "[project]\nname = \"app\"\n[tool.pristine]\nisolated = [\"src/ghost/*\"]\n",
            ),
            ("src/feature/x.py", "VALUE = 1\n"),
        ]);
        assert!(
            messages(&report, "PROJ-3")
                .iter()
                .any(|(_, message)| { message.contains("stale contract glob 'src/ghost/*' in isolated") })
        );
        let (_project, report) = inspect(&[
            ("pristine.toml", "isolated = [\"src/feature/*\"]\n"),
            (
                "pyproject.toml",
                "[project]\nname = \"app\"\n[tool.pristine]\nisolated = [\"src/ghost/*\"]\n",
            ),
            ("src/feature/x.py", "VALUE = 1\n"),
        ]);
        assert!(
            messages(&report, "PROJ-3")
                .iter()
                .all(|(_, message)| !message.contains("stale contract glob"))
        );
    }

    #[test]
    fn invalid_manifest_is_unchecked_and_never_a_finding() {
        let (_project, report) = inspect(&[("package.json", "{")]);
        assert!(messages(&report, "PROJ-3").is_empty());
        let unchecked: Vec<&String> = report
            .unchecked
            .iter()
            .filter(|(path, _)| path.ends_with("package.json"))
            .map(|(_, reason)| reason)
            .collect();
        assert_eq!(unchecked.len(), 1);
        assert!(unchecked[0].starts_with("invalid package.json"));
    }

    #[test]
    fn mypy_strictness_configuration() {
        let base = "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\ndependencies = [\"mypy\"]\n";
        for (config, expected) in [
            (String::new(), true),
            ("\n[tool.mypy]\nstrict = true\n".to_string(), false),
        ] {
            let (_project, report) = inspect(&[("pyproject.toml", &(base.to_string() + &config))]);
            let strict: Vec<&Finding> = report
                .findings
                .iter()
                .filter(|finding| finding.message.contains("strict mode"))
                .collect();
            assert_eq!(!strict.is_empty(), expected, "config {config:?}");
        }
        let (_project, report) = inspect(&[("pyproject.toml", base), ("setup.cfg", "[mypy]\nstrict = True\n")]);
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.message.contains("strict mode"))
        );
    }

    #[test]
    fn unverifiable_typescript_config_is_a_verification_warning() {
        let (_project, report) = inspect(&[
            (
                "package.json",
                "{\"engines\":{\"node\":\"22\"},\"devDependencies\":{\"typescript\":\"5\"}}",
            ),
            ("tsconfig.json", "{\"extends\": \"@tsconfig/strictest\"}"),
        ]);
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.message.contains("strict mode"))
            .expect("verification finding");
        assert_eq!(finding.severity, Severity::Warning);
        assert_eq!(finding.kind, FindingKind::Verification);
        assert_eq!(report.verification_failures(), 1);
        assert!(report.verification_failed());
    }

    #[test]
    fn typescript_advisories_follow_extends_and_vite() {
        let package = "{\"engines\":{\"node\":\"22\"},\"devDependencies\":{\"typescript\":\"5\"}}";
        let (_project, report) = inspect(&[
            ("package.json", package),
            (
                "tsconfig.json",
                "{\"compilerOptions\":{\"strict\":true,\"noUncheckedIndexedAccess\":true,\"verbatimModuleSyntax\":false,\"isolatedModules\":false}}",
            ),
            ("vite.config.ts", "export default {};\n"),
        ]);
        assert!(messages(&report, "PROJ-3").iter().any(|(_, message)| {
            message.contains("Vite TypeScript project") && message.contains("isolatedModules")
        }));
        let (_project, report) = inspect(&[
            ("package.json", package),
            ("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"),
        ]);
        assert!(
            messages(&report, "PROJ-3")
                .iter()
                .any(|(_, message)| message.contains("noUncheckedIndexedAccess"))
        );
    }

    #[test]
    fn mypy_subflag_overrides_are_strictness_errors() {
        let (_project, report) = inspect(&[
            (
                "package.json",
                "{\"engines\":{\"node\":\"22\"},\"devDependencies\":{\"typescript\":\"5\"}}",
            ),
            (
                "tsconfig.json",
                "{\"compilerOptions\":{\"strict\":true,\"noImplicitAny\":false}}",
            ),
        ]);
        assert!(
            messages(&report, "PROJ-3")
                .iter()
                .any(|(_, message)| message.contains("noImplicitAny"))
        );
    }

    #[test]
    fn ruff_rule_sets_and_dynamic_configs() {
        let base = "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\"]\n";
        let makefile =
            "dev:\n\t./run\ncheck:\n\truff check .\n\truff format --check .\n\tmypy --strict .\ncheck-all: check\n";
        let (_project, report) = inspect(&[
            (
                "pyproject.toml",
                &(base.to_string() + "\n[tool.ruff.lint]\nselect = [\"S\"]\n"),
            ),
            ("Makefile", makefile),
        ]);
        assert!(messages(&report, "PROJ-3").iter().any(|(severity, message)| {
            *severity == Severity::Error && message.contains("Ruff does not enable the required rule sets")
        }));
        let (_project, report) = inspect(&[
            (
                "pyproject.toml",
                &(base.to_string() + "[tool.ruff]\nextend = \"ruff-${mode}.toml\"\n"),
            ),
            ("Makefile", makefile),
        ]);
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.message.contains("Ruff rule sets"))
            .expect("verification gap");
        assert_eq!(finding.kind, FindingKind::Verification);
        assert!(finding.message.contains("which is not a file of the repository"));
    }

    #[test]
    fn eslint_presets_and_flat_configs() {
        let package = "{\"engines\":{\"node\":\">=22\"},\"dependencies\":{\"react\":\"19\"},\"devDependencies\":{\"eslint\":\"9\",\"prettier\":\"3\",\"typescript\":\"5\"},\"scripts\":{\"check\":\"eslint . && prettier --check . && tsc --noEmit\"}}";
        let makefile = "dev:\n\tnpm start\ncheck:\n\tnpm run check\ncheck-all: check\n";
        let tsconfig = "{\"compilerOptions\":{\"strict\":true,\"noUncheckedIndexedAccess\":true}}";
        let config = "{\"extends\":[\"plugin:react-hooks/recommended\",\"plugin:jsx-a11y/recommended\",\"plugin:@typescript-eslint/strict-type-checked\"],\"rules\":{\"@typescript-eslint/switch-exhaustiveness-check\":\"error\"}}";
        let (_project, report) = inspect(&[
            ("package.json", package),
            (".eslintrc.json", config),
            ("Makefile", makefile),
            ("tsconfig.json", tsconfig),
        ]);
        assert!(
            messages(&report, "PROJ-3")
                .iter()
                .all(|(_, message)| !message.contains("ESLint does not enable"))
        );
        let (_project, report) = inspect(&[
            ("package.json", package),
            ("Makefile", makefile),
            ("tsconfig.json", tsconfig),
            (
                "eslint.config.js",
                "import tseslint from 'typescript-eslint';\nimport reactHooks from 'eslint-plugin-react-hooks';\nimport jsxA11y from 'eslint-plugin-jsx-a11y';\nexport default [...tseslint.configs.strictTypeChecked, reactHooks.configs['recommended-latest'], jsxA11y.flatConfigs.recommended, { rules: { '@typescript-eslint/switch-exhaustiveness-check': 'error' } }];\n",
            ),
        ]);
        assert!(
            messages(&report, "PROJ-3")
                .iter()
                .all(|(_, message)| !message.contains("ESLint does not enable"))
        );
        let (_project, report) = inspect(&[
            ("package.json", package),
            ("Makefile", makefile),
            ("tsconfig.json", tsconfig),
            (
                "eslint.config.js",
                "import { buildConfig } from './helper.js';\nexport default buildConfig({ strict: true });\n",
            ),
        ]);
        assert!(report.findings.iter().any(|finding| {
            finding.kind == FindingKind::Verification && finding.message.contains("dynamic flat configuration")
        }));
    }

    #[test]
    fn biome_requires_explicit_any_and_recommended_rules() {
        let package = "{\"engines\":{\"node\":\">=22\"},\"dependencies\":{\"react\":\"19\"},\"devDependencies\":{\"@biomejs/biome\":\"1.9\",\"typescript\":\"5\"},\"scripts\":{\"check\":\"biome check . && tsc --noEmit\"}}";
        let makefile = "dev:\n\tnpm start\ncheck:\n\tnpm run check\ncheck-all: check\n";
        let tsconfig = "{\"compilerOptions\":{\"strict\":true,\"noUncheckedIndexedAccess\":true}}";
        let (_project, report) = inspect(&[
            ("package.json", package),
            ("Makefile", makefile),
            ("tsconfig.json", tsconfig),
            (
                "biome.json",
                "{\"linter\":{\"enabled\":true,\"rules\":{\"recommended\":true,\"suspicious\":{\"noExplicitAny\":\"off\"}}}}",
            ),
        ]);
        assert!(
            messages(&report, "PROJ-3").iter().any(|(_, message)| {
                message.contains("Biome does not enable the required rule sets (noExplicitAny)")
            })
        );
    }

    #[test]
    fn annotations_require_enforcing_ruff_or_mypy_runs() {
        let pyproject = "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\"]\n";
        let makefile =
            "dev:\n\t./run\ncheck:\n\truff check .\n\truff format --check .\n\tty check .\ncheck-all: check\n";
        let annotations = "\n[tool.ruff.lint]\nextend-select = [\"S\", \"ASYNC\", \"DTZ\", \"G\", \"T20\", \"FBT\", \"BLE\", \"ARG\", \"ERA\", \"ANN\"]\n";
        let (_project, report) = inspect(&[
            ("pyproject.toml", &(pyproject.to_string() + annotations)),
            ("Makefile", makefile),
        ]);
        assert!(
            !report
                .findings
                .iter()
                .any(|finding| finding.message.contains("explicit Python annotations"))
        );
        let (_project, report) = inspect(&[
            (
                "pyproject.toml",
                &(pyproject.to_string() + "\n[tool.ruff.lint]\nselect = [\"ALL\"]\nignore = [\"ANN\"]\n"),
            ),
            ("Makefile", makefile),
        ]);
        assert!(messages(&report, "PROJ-3").iter().any(|(severity, message)| {
            *severity == Severity::Error && message.contains("explicit Python annotations")
        }));
        let (_project, report) = inspect(&[
            (
                "pyproject.toml",
                &(pyproject.to_string() + annotations + "per-file-ignores = {\"src/legacy.py\" = [\"ANN\"]}\n"),
            ),
            ("Makefile", makefile),
        ]);
        let finding = report
            .findings
            .iter()
            .find(|finding| finding.message.contains("explicit Python annotations"))
            .expect("verification gap");
        assert_eq!(finding.kind, FindingKind::Verification);
    }

    #[test]
    fn dependency_checks_run_end_to_end() {
        let (_project, report) = inspect(&[
            (
                "Makefile",
                "dev:\n\t./run\ncheck:\n\t./test\ncheck-all: check\ninstall:\n\tuv sync --project app\n",
            ),
            ("Dockerfile", "FROM python\n"),
            ("package.json", "{\"engines\":{\"node\":\"22\"}}"),
            ("package-lock.json", ""),
            ("pnpm-lock.yaml", ""),
        ]);
        assert!(messages(&report, "PROJ-4").iter().any(|(severity, message)| {
            *severity == Severity::Error && message.contains("'uv sync' can rewrite the lockfile")
        }));
        assert!(messages(&report, "PROJ-4").iter().any(|(severity, message)| {
            *severity == Severity::Error && message.contains("conflicting JavaScript lockfiles")
        }));
        assert!(messages(&report, "PROJ-1").iter().any(|(severity, message)| {
            *severity == Severity::Warning && message.contains("produces artifacts (container build file Dockerfile)")
        }));
    }
}
