mod python;
mod python_literals;
mod rust;
mod script;
mod shared;
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};

pub const CHECK: FileCheck = FileCheck {
    check_id: shared::CHECK_ID,
    anchor: FindingScope::Line,
    title: "Canonical Filesystem Paths",
    summary: "Hardcoded filesystem paths in Rust Path/PathBuf and filesystem calls, Python pathlib/os.path/open or JS/TS path.join/path.resolve outside a canonical paths module (paths.*, paths/, or contract path_files). Variable-only path calls, tests, migrations, and .d.ts files are exempt.",
    languages: CheckLanguages::All,
    run: check_path_ownership,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/orders/loader.rs",
    "use std::path::Path;\npub fn load() -> &'static Path { Path::new(\"/var/app/orders.json\") }\n",
));

pub(crate) fn check_path_ownership(parsed: &ParsedFile) -> Vec<Finding> {
    if parsed.is_test || shared::is_statically_exempt(parsed) {
        return Vec::new();
    }
    let findings = match parsed.language {
        Language::Python => {
            if !parsed.text.contains("open") && !parsed.text.contains("import") {
                return Vec::new();
            }
            python::python_findings(parsed)
        }
        Language::Rust => rust::rust_findings(parsed),
        language if language.is_script() => {
            let text = parsed.text.as_str();
            if !(text.contains("path")
                && (text.contains("join") || text.contains("resolve"))
                && (text.contains("import") || text.contains("require")))
            {
                return Vec::new();
            }
            script::script_findings(parsed)
        }
        _ => return Vec::new(),
    };
    if !findings.is_empty() && shared::is_contract_path_file(&parsed.path) {
        Vec::new()
    } else {
        findings
    }
}

#[cfg(test)]
mod tests {
    use super::check_path_ownership;
    use crate::checks::core::placement::common::test_support::{TempRepo, parse};
    use crate::reports::findings::Severity;
    use crate::syntax::Language;

    const PY_PATHS: &str = concat!(
        "import os\nfrom pathlib import Path, PurePosixPath\na = Path(\".env\")\nb = PurePosixPath(\"/etc/app.conf\")\n",
        "c = Path(__file__)\nd = os.path.join(base, \"data/users.json\")\ne = os.path.abspath(__file__)\n",
        "f = os.path.expanduser(\"~/.config/app\")\ng = open(\"data/report.csv\", \"r\")\nh = open(file=\"secret.key\")\n",
        "i = Path(user_path)\nj = os.path.join(base, name)\nk = open(target, \"rb\")\n",
    );
    const TS_PATHS: &str = concat!(
        "import path from \"node:path\";\nimport { join as joinPath } from \"path\";\nconst a = path.join(__dirname, \"data.json\");\n",
        "const b = path.resolve(\"/etc/app.conf\");\nconst c = joinPath(import.meta.dirname, name);\nconst d = path.join(base, name);\n",
        "const e = path.posix.join(\"etc\", \"app.conf\");\n",
    );
    const REQUIRED: &str = "const { resolve } = require(\"node:path\");\nconst out = resolve(\"dist/bundle.js\");\n";
    const RUST_PATHS: &str = concat!(
        "use std::fs;\nuse std::path::{Path, PathBuf};\nfn load() {\n    let a = Path::new(\"/tmp/app.conf\");\n",
        "    let b = PathBuf::from(\"/Users/me/data\");\n    let c = std::path::Path::new(\"/home/me/x\");\n",
        "    let d = fs::read(\"/etc/hosts\");\n    let e = std::fs::write(\"/var/log/app.log\", payload);\n",
        "    let f = File::open(\"/tmp/x\");\n    let g = Path::new(\"relative/path\");\n    let h = Path::new(dynamic);\n",
        "    let i = Path::new(\".env\");\n}\n",
    );
    const RUST_CFG: &str = concat!(
        "fn load() {\n    let a = Path::new(\"/tmp/app.conf\");\n}\n#[cfg(test)]\nmod tests {\n",
        "    fn load() {\n        let a = Path::new(\"/tmp/app.conf\");\n    }\n}\n#[cfg(test)]\n",
        "fn helper() {\n    let a = std::path::PathBuf::from(\"/etc/app.conf\");\n}\n",
        "#[test]\nfn unit_test() {\n    let a = Path::new(\"/tmp/unit.conf\");\n}\n",
        "#[tokio::test]\nasync fn async_test() {\n    let a = File::open(\"/tmp/async.conf\");\n}\n",
        "mod inner_tests {\n    #![cfg(test)]\n    fn inner() { let _ = Path::new(\"/tmp/inner.conf\"); }\n}\n",
        "#[cfg(any(test, feature = \"test-utils\"))]\nfn prod_shared() { let _ = Path::new(\"/tmp/prod.conf\"); }\n",
    );
    const PY_SOURCE: &str = "from pathlib import Path\nP = Path(\".env\")\n";
    const TS_SOURCE: &str = "import path from \"node:path\";\nexport const p = path.join(__dirname, \".env\");\n";
    const RUST_SOURCE: &str = "fn load() { let a = Path::new(\"/tmp/app.conf\"); }\n";
    const ARRAY_JOIN: &str = "const path = [\"a\", \"b\"];\nconst joined = path.join(\"/\");\n";
    const PY_ALLOWED: &str = "import os\nfrom pathlib import Path\na = Path(user_path)\nb = Path(\"\")\nc = Path(\".\")\nd = Path(\"..\")\ne = os.path.join(base, name)\nf = os.path.join(base, \".\")\ng = open(target, \"rb\")\nh = a.open(\"rb\")\ni = open(\".\")\n";
    const CONTRACT_CODE: &str = "from pathlib import Path\nENV_PATH = Path(\".env\")\n";

    const FLAG_CASES: &[(&str, &str, Language, &[usize])] = &[
        ("src/app.py", PY_PATHS, Language::Python, &[3, 5, 6, 7, 8, 9, 10]),
        ("src/app.ts", TS_PATHS, Language::TypeScript, &[3, 4, 5, 7]),
        ("src/build.js", REQUIRED, Language::JavaScript, &[2]),
        ("src/config.rs", RUST_PATHS, Language::Rust, &[4, 5, 6, 7, 8, 9]),
        ("src/config.rs", RUST_CFG, Language::Rust, &[2, 27]),
    ];
    const EXEMPT_CASES: &[(&str, &str, Language)] = &[
        ("src/paths.py", PY_SOURCE, Language::Python),
        ("src/paths/files.py", PY_SOURCE, Language::Python),
        ("tests/test_app.py", PY_SOURCE, Language::Python),
        ("conftest.py", PY_SOURCE, Language::Python),
        ("migrations/0001_initial.py", PY_SOURCE, Language::Python),
        ("alembic/env.py", PY_SOURCE, Language::Python),
        ("src/paths.ts", TS_SOURCE, Language::TypeScript),
        ("src/paths/index.ts", TS_SOURCE, Language::TypeScript),
        ("src/types.d.ts", TS_SOURCE, Language::TypeScript),
        ("src/app.test.ts", TS_SOURCE, Language::TypeScript),
        ("src/paths.rs", RUST_SOURCE, Language::Rust),
        ("src/paths/files.rs", RUST_SOURCE, Language::Rust),
        ("tests/config.rs", RUST_SOURCE, Language::Rust),
        ("src/format.ts", ARRAY_JOIN, Language::TypeScript),
        ("src/app.py", PY_ALLOWED, Language::Python),
    ];

    #[test]
    fn flags_only_hardcoded_paths() {
        for (path, source, language, expected) in FLAG_CASES {
            let findings = check_path_ownership(&parse(path, source, *language));
            assert_eq!(
                findings.iter().map(|finding| finding.line).collect::<Vec<_>>(),
                *expected,
                "{path}"
            );
            assert!(
                findings.iter().all(|finding| finding.severity == Severity::Error),
                "{path}"
            );
        }
    }

    #[test]
    fn exempts_canonical_tests_variables_and_non_path_calls() {
        for (path, source, language) in EXEMPT_CASES {
            assert!(
                check_path_ownership(&parse(path, source, *language)).is_empty(),
                "{path}"
            );
        }
    }

    #[test]
    fn exempts_contract_path_files() {
        let repo = TempRepo::new("path-contract");
        repo.write("pristine.toml", "path_files = [\"src/config/locations.py\"]\n");
        repo.write("src/config/locations.py", CONTRACT_CODE);
        repo.write("src/config/other.py", CONTRACT_CODE);
        let allowed = format!("{}/src/config/locations.py", repo.root());
        let blocked = format!("{}/src/config/other.py", repo.root());
        assert!(check_path_ownership(&parse(&allowed, CONTRACT_CODE, Language::Python)).is_empty());
        let findings = check_path_ownership(&parse(&blocked, CONTRACT_CODE, Language::Python));
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].line, 2);
    }
}
