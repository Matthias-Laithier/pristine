use super as dead_modules;
use crate::checks::composition::architecture_b::tests::support::{
    Finding, RepoCase, Severity, TempRepo, assert_locations, cases, check_repo_cases, fixtures, git_repo, repo,
};

static BASIC_FILES: &[(&str, &str)] = fixtures![
    "pyproject.toml" => "[project.scripts]\napp = \"pkg.runner:run\"\n",
    "pkg/__init__.py" => "",
    "pkg/runner.py" => "from pkg.used import work\ndef run() -> int:\n    return work()\n",
    "pkg/used.py" => "def work() -> int:\n    return 1\n",
    "pkg/dead.py" => "def unused() -> int:\n    return 2\n",
    "pkg/only_tested.py" => "def helper() -> int:\n    return 3\n",
    "tests/test_pkg.py" => "from pkg.only_tested import helper\ndef test_it() -> None:\n    assert helper() == 3\n",
];
static ISLAND_FILES: &[(&str, &str)] = fixtures![
    "pyproject.toml" => "[project.scripts]\nrun = \"pkg.main:main\"\n",
    "pkg/__init__.py" => "",
    "pkg/main.py" => "def main() -> int:\n    return 1\n",
    "pkg/island_a.py" => "from pkg.island_b import b\nA = b\n",
    "pkg/island_b.py" => "from pkg.island_a import A\nb = A\n",
];
static CONTRACT_FILES: &[(&str, &str)] = fixtures![
    "pristine.toml" => "entrypoints = [\"custom/entry.py\"]\n",
    "custom/entry.py" => "from custom.dep import val\nX = val\n",
    "custom/dep.py" => "val = 1\n",
    "custom/dead.py" => "dead = 2\n",
];
static WEB_FILES: &[(&str, &str)] = fixtures![
    "package.json" => "{\"main\": \"./src/lib_entry.ts\", \"exports\": {\".\": {\"import\": \"./dist/exported.js\"}}}",
    "index.html" => "<script type=\"module\" src=\"/src/boot.tsx\"></script>",
    "src/lib_entry.ts" => "export const lib = 1;\n",
    "src/exported.ts" => "export const exp = 2;\n",
    "src/boot.tsx" => "import { used } from './used';\nexport const v = used;\n",
    "src/used.ts" => "export const used = 3;\n",
    "src/pages/home.tsx" => "export const Home = () => null;\n",
    "src/orphan.ts" => "export const orphan = 4;\n",
];
static CONTENT_FILES: &[(&str, &str)] = fixtures![
    "pyproject.toml" => "[project.entry-points.\"my.plugins\"]\nplug = \"pkg.plugin:load\"\n",
    "pkg/__init__.py" => "from pkg.api import greet\n__all__ = [\"greet\"]\n",
    "pkg/api.py" => "def greet() -> str:\n    return 'hi'\n",
    "pkg/plugin.py" => "def load() -> int:\n    return 1\n",
    "pkg/worker.py" => "def run() -> None:\n    return None\nif __name__ == \"__main__\":\n    run()\n",
    "pkg/dead.py" => "VAL = 9\n",
];
static NESTED_FILES: &[(&str, &str)] = fixtures![
    "backend/pyproject.toml" => "[project.scripts]\nrun = \"pkg.cli:main\"\n",
    "backend/src/pkg/__init__.py" => "",
    "backend/src/pkg/cli.py" => "from pkg.core import work\ndef main() -> int:\n    return work()\n",
    "backend/src/pkg/core.py" => "def work() -> int:\n    return 1\n",
    "packages/web/package.json" => "{\"main\": \"./dist/index.js\"}",
    "packages/web/src/index.ts" => "import { helper } from './helper';\nexport const out = helper;\n",
    "packages/web/src/helper.ts" => "export const helper = 2;\n",
    "packages/web/src/app/dashboard/page.tsx" => "export default function Page() { return null; }\n",
    "packages/web/src/app/layout.tsx" => "export default function Layout() { return null; }\n",
    "packages/web/src/middleware.ts" => "export function middleware() { return null; }\n",
    "packages/web/src/main.jsx" => "export const boot = 1;\n",
    "packages/web/src/orphan.ts" => "export const dead = 9;\n",
];
static ROOT_CASES: &[RepoCase<'static>] = cases![
    "dep12-web" => (WEB_FILES, &[("src/orphan.ts", 1, Severity::Warning)]),
    "dep12-contract" => (CONTRACT_FILES, &[("custom/dead.py", 1, Severity::Warning)]),
    "dep12-content" => (CONTENT_FILES, &[("pkg/dead.py", 1, Severity::Warning)]),
    "dep12-nested" => (NESTED_FILES, &[("packages/web/src/orphan.ts", 1, Severity::Warning)]),
];

fn run(repo: &TempRepo) -> Vec<Finding> {
    let paths = repo.code_paths();
    dead_modules::run_at(&paths, &paths, &repo.current)
}

#[test]
fn discovers_content_and_nested_roots() {
    check_repo_cases(ROOT_CASES, run);
}

#[test]
fn flags_zero_importer_and_test_only_modules() {
    let repo = repo("dep12-basic", BASIC_FILES);
    let findings = run(&repo);
    assert_locations(
        &findings,
        &[
            ("pkg/dead.py", 1, Severity::Warning),
            ("pkg/only_tested.py", 1, Severity::Warning),
        ],
    );
    assert!(findings[0].message.contains("zero importers"));
    assert!(findings[1].message.contains("only imported by tests"));
}

#[test]
fn requires_an_entrypoint_and_detects_dead_islands() {
    let empty = repo(
        "dep12-valve",
        fixtures![
            "lib/alpha.py" => "def a() -> int:\n    return 1\n",
            "lib/beta.py" => "def b() -> int:\n    return 2\n",
        ],
    );
    assert!(run(&empty).is_empty());
    let repo = repo("dep12-island", ISLAND_FILES);
    let findings = run(&repo);
    assert_locations(
        &findings,
        &[
            ("pkg/island_a.py", 1, Severity::Warning),
            ("pkg/island_b.py", 1, Severity::Warning),
        ],
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("dead import island"))
    );
}

#[test]
fn subset_scan_reports_only_checked_files() {
    let repo = git_repo(
        "dep12-subset",
        fixtures![
            "pkg/main.py" => "from pkg.used import a\nX = a\n",
            "pkg/used.py" => "a = 1\n",
            "pkg/dead_one.py" => "b = 2\n",
            "pkg/dead_two.py" => "c = 3\n",
        ],
    );
    let paths = repo.code_paths();
    let checked = repo.paths(&["pkg/dead_one.py"]);
    let findings = dead_modules::run_at(&paths, &checked, &repo.current);
    assert_locations(&findings, &[("pkg/dead_one.py", 1, Severity::Warning)]);
    let checked = repo.paths(&["pkg/used.py"]);
    assert!(dead_modules::run_at(&paths, &checked, &repo.current).is_empty());
}
