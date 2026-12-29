use super::*;
use crate::reports::findings::FindingKind;

const TYPESCRIPT_PACKAGE: &str = "{\"engines\":{\"node\":\"22\"},\"devDependencies\":{\"typescript\":\"5\"}}";
const ESLINT_PACKAGE: &str = "{\"engines\":{\"node\":\">=22\"},\"dependencies\":{\"react\":\"19\"},\"devDependencies\":{\"eslint\":\"9\",\"prettier\":\"3\",\"typescript\":\"5\"},\"scripts\":{\"check\":\"eslint . && prettier --check . && tsc --noEmit\"}}";
const MAKEFILE: &str = "dev:\n\tnpm start\ncheck:\n\tnpm run check\ncheck-all: check\n";
const TSCONFIG: &str = "{\"compilerOptions\":{\"strict\":true,\"noUncheckedIndexedAccess\":true}}";
const LEGACY_ESLINT: &str = "{\"extends\":[\"plugin:react-hooks/recommended\",\"plugin:jsx-a11y/recommended\",\"plugin:@typescript-eslint/strict-type-checked\"],\"rules\":{\"@typescript-eslint/switch-exhaustiveness-check\":\"error\"}}";
const FLAT_ESLINT: &str = concat!(
    "import tseslint from 'typescript-eslint';\n",
    "import reactHooks from 'eslint-plugin-react-hooks';\n",
    "import jsxA11y from 'eslint-plugin-jsx-a11y';\n",
    "export default [...tseslint.configs.strictTypeChecked, ",
    "reactHooks.configs['recommended-latest'], ",
    "jsxA11y.flatConfigs.recommended, { rules: { ",
    "'@typescript-eslint/switch-exhaustiveness-check': 'error' } }];\n"
);
const DYNAMIC_ESLINT: &str =
    "import { buildConfig } from './helper.js';\nexport default buildConfig({ strict: true });\n";
const ANNOTATION_PYPROJECT: &str = "[project]\nname = \"app\"\nrequires-python = \">=3.13\"\n[dependency-groups]\ndev = [\"ruff>=0.6\", \"mypy>=1.0\"]\n";
const ANNOTATION_MAKEFILE: &str =
    "dev:\n\t./run\ncheck:\n\truff check .\n\truff format --check .\n\tty check .\ncheck-all: check\n";
const ANNOTATIONS: &str = "\n[tool.ruff.lint]\nextend-select = [\"S\", \"ASYNC\", \"DTZ\", \"G\", \"T20\", \"FBT\", \"BLE\", \"ARG\", \"ERA\", \"ANN\"]\n";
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
fn unverifiable_typescript_config_is_a_verification_finding() {
    let (_project, report) = inspect(&[
        ("package.json", TYPESCRIPT_PACKAGE),
        ("tsconfig.json", "{\"extends\": \"@tsconfig/strictest\"}"),
    ]);
    let finding = find_finding(&report, "strict mode");
    assert_eq!(finding.severity, Severity::Error);
    assert_eq!(finding.kind, FindingKind::Verification);
    assert_eq!(report.verification_failures(), 1);
    assert!(report.verification_failed());
}
#[test]
fn typescript_config_findings_and_subflags_are_reported() {
    let (_project, report) = inspect(&[
        ("package.json", TYPESCRIPT_PACKAGE),
        (
            "tsconfig.json",
            "{\"compilerOptions\":{\"strict\":true,\"noUncheckedIndexedAccess\":true,\"verbatimModuleSyntax\":false,\"isolatedModules\":false}}",
        ),
        ("vite.config.ts", "export default {};\n"),
    ]);
    assert!(
        messages(&report, "PROJ-3")
            .iter()
            .any(|(_, message)| { message.contains("Vite TypeScript project") && message.contains("isolatedModules") })
    );
    let (_project, report) = inspect(&[
        ("package.json", TYPESCRIPT_PACKAGE),
        ("tsconfig.json", "{\"compilerOptions\":{\"strict\":true}}"),
    ]);
    assert!(has_message(&report, "PROJ-3", "noUncheckedIndexedAccess"));
    let (_project, report) = inspect(&[
        ("package.json", TYPESCRIPT_PACKAGE),
        (
            "tsconfig.json",
            "{\"compilerOptions\":{\"strict\":true,\"noImplicitAny\":false}}",
        ),
    ]);
    assert!(has_message(&report, "PROJ-3", "noImplicitAny"));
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
    let finding = find_finding(&report, "Ruff rule sets");
    assert_eq!(finding.kind, FindingKind::Verification);
    assert!(finding.message.contains("which is not a file of the repository"));
}

fn eslint_report(path: &str, config: &str) -> Report {
    report(&[
        ("package.json", ESLINT_PACKAGE),
        (path, config),
        ("Makefile", MAKEFILE),
        ("tsconfig.json", TSCONFIG),
    ])
}
fn assert_no_eslint_shortfall(report: &Report) {
    assert!(!has_message(report, "PROJ-3", "ESLint does not enable"));
}
fn annotation_report(config: &str) -> Report {
    let pyproject = ANNOTATION_PYPROJECT.to_string() + config;
    report(&[("pyproject.toml", &pyproject), ("Makefile", ANNOTATION_MAKEFILE)])
}
#[test]
fn eslint_presets_and_dynamic_configs_are_classified() {
    assert_no_eslint_shortfall(&eslint_report(".eslintrc.json", LEGACY_ESLINT));
    assert_no_eslint_shortfall(&eslint_report("eslint.config.js", FLAT_ESLINT));
    let report = eslint_report("eslint.config.js", DYNAMIC_ESLINT);
    assert!(report.findings.iter().any(|finding| {
        finding.kind == FindingKind::Verification && finding.message.contains("dynamic flat configuration")
    }));
}
#[test]
fn biome_requires_explicit_any_and_recommended_rules() {
    let package = "{\"engines\":{\"node\":\">=22\"},\"dependencies\":{\"react\":\"19\"},\"devDependencies\":{\"@biomejs/biome\":\"1.9\",\"typescript\":\"5\"},\"scripts\":{\"check\":\"biome check . && tsc --noEmit\"}}";
    let report = report(&[
        ("package.json", package),
        ("Makefile", MAKEFILE),
        ("tsconfig.json", TSCONFIG),
        (
            "biome.json",
            "{\"linter\":{\"enabled\":true,\"rules\":{\"recommended\":true,\"suspicious\":{\"noExplicitAny\":\"off\"}}}}",
        ),
    ]);
    assert!(has_message(
        &report,
        "PROJ-3",
        "Biome does not enable the required rule sets (noExplicitAny)"
    ));
}
#[test]
fn annotations_enforcement_and_verification_are_classified() {
    let report = annotation_report(ANNOTATIONS);
    assert!(
        !report
            .findings
            .iter()
            .any(|finding| finding.message.contains("explicit Python annotations"))
    );
    let report = annotation_report("\n[tool.ruff.lint]\nselect = [\"ALL\"]\nignore = [\"ANN\"]\n");
    assert!(messages(&report, "PROJ-3").iter().any(|(severity, message)| {
        *severity == Severity::Error && message.contains("explicit Python annotations")
    }));
    let config = ANNOTATIONS.to_string() + "per-file-ignores = {\"src/legacy.py\" = [\"ANN\"]}\n";
    let report = annotation_report(&config);
    let finding = find_finding(&report, "explicit Python annotations");
    assert_eq!(finding.kind, FindingKind::Verification);
}
#[test]
fn dependency_checks_run_end_to_end() {
    let report = report(&[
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
        *severity == Severity::Error && message.contains("produces artifacts (container build file Dockerfile)")
    }));
}
