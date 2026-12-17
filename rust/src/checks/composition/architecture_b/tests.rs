use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use rustc_hash::FxHashMap;

use super::{PATH_CHECKS, contract_strings, dead_modules, declared_deps, fullstack_parity};
use crate::reports::findings::Severity;
use crate::reports::outcomes::{CheckedOutcome, Outcome};

static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

struct TempRepo {
    root: PathBuf,
    current: String,
    files: BTreeSet<String>,
}

impl TempRepo {
    fn new(label: &str) -> Self {
        let sequence = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "pristine-architecture-b-{label}-{}-{sequence}",
            std::process::id()
        ));
        if root.exists() {
            std::fs::remove_dir_all(&root).expect("clear stale fixture");
        }
        std::fs::create_dir_all(&root).expect("create fixture");
        let current = std::fs::canonicalize(&root)
            .expect("canonical fixture")
            .to_string_lossy()
            .into_owned();
        Self {
            root,
            current,
            files: BTreeSet::new(),
        }
    }

    fn write(&mut self, path: &str, text: &str) {
        let target = self.root.join(path);
        std::fs::create_dir_all(target.parent().expect("fixture parent")).expect("create parent");
        std::fs::write(target, text).expect("write fixture");
        self.files.insert(path.to_string());
    }

    fn git_init(&self) {
        let status = Command::new("git")
            .arg("-C")
            .arg(&self.root)
            .args(["init", "--quiet"])
            .status()
            .expect("run git init");
        assert!(status.success());
    }

    fn code_paths(&self) -> Vec<String> {
        self.files
            .iter()
            .filter(|path| {
                [".py", ".ts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".mts", ".cts"]
                    .iter()
                    .any(|suffix| path.ends_with(suffix))
            })
            .cloned()
            .collect()
    }

    fn paths(&self, paths: &[&str]) -> Vec<String> {
        paths.iter().map(|path| (*path).to_string()).collect()
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn locations(findings: &[crate::reports::findings::Finding]) -> Vec<(&str, usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.path.as_str(), finding.line, finding.severity))
        .collect()
}

#[test]
fn exports_all_four_checks_in_id_order() {
    let ids: Vec<&str> = PATH_CHECKS.iter().map(|check| check.check_id).collect();
    assert_eq!(ids, ["DEP-12", "DEP-13", "DEP-14", "DEP-15"]);
    assert_eq!(PATH_CHECKS[0].title, "Unreachable Production Modules");
    assert_eq!(PATH_CHECKS[1].title, "Scattered Contract Strings");
    assert_eq!(PATH_CHECKS[2].title, "Full-Stack API and Settings Parity");
    assert_eq!(PATH_CHECKS[3].title, "Declared Package Dependencies");
}

#[test]
fn dep12_flags_zero_importer_and_test_only_modules() {
    let mut repo = TempRepo::new("dep12-basic");
    repo.write("pyproject.toml", "[project.scripts]\napp = \"pkg.runner:run\"\n");
    repo.write("pkg/__init__.py", "");
    repo.write(
        "pkg/runner.py",
        "from pkg.used import work\ndef run() -> int:\n    return work()\n",
    );
    repo.write("pkg/used.py", "def work() -> int:\n    return 1\n");
    repo.write("pkg/dead.py", "def unused() -> int:\n    return 2\n");
    repo.write("pkg/only_tested.py", "def helper() -> int:\n    return 3\n");
    repo.write(
        "tests/test_pkg.py",
        "from pkg.only_tested import helper\ndef test_it() -> None:\n    assert helper() == 3\n",
    );
    let paths = repo.code_paths();
    let findings = dead_modules::run_at(&paths, &paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("pkg/dead.py", 1, Severity::Warning),
            ("pkg/only_tested.py", 1, Severity::Warning),
        ]
    );
    assert!(findings[0].message.contains("zero importers"));
    assert!(findings[1].message.contains("only imported by tests"));
}

#[test]
fn dep12_requires_an_entrypoint_and_detects_dead_islands() {
    let mut empty = TempRepo::new("dep12-valve");
    empty.write("lib/alpha.py", "def a() -> int:\n    return 1\n");
    empty.write("lib/beta.py", "def b() -> int:\n    return 2\n");
    let paths = empty.code_paths();
    assert!(dead_modules::run_at(&paths, &paths, &empty.current).is_empty());

    let mut repo = TempRepo::new("dep12-island");
    repo.write("pyproject.toml", "[project.scripts]\nrun = \"pkg.main:main\"\n");
    repo.write("pkg/__init__.py", "");
    repo.write("pkg/main.py", "def main() -> int:\n    return 1\n");
    repo.write("pkg/island_a.py", "from pkg.island_b import b\nA = b\n");
    repo.write("pkg/island_b.py", "from pkg.island_a import A\nb = A\n");
    let paths = repo.code_paths();
    let findings = dead_modules::run_at(&paths, &paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("pkg/island_a.py", 1, Severity::Warning),
            ("pkg/island_b.py", 1, Severity::Warning),
        ]
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("dead import island"))
    );
}

#[test]
fn dep12_discovers_web_manifest_and_contract_entrypoints() {
    let mut web = TempRepo::new("dep12-web");
    web.write(
        "package.json",
        "{\"main\": \"./src/lib_entry.ts\", \"exports\": {\".\": {\"import\": \"./dist/exported.js\"}}}",
    );
    web.write("index.html", "<script type=\"module\" src=\"/src/boot.tsx\"></script>");
    web.write("src/lib_entry.ts", "export const lib = 1;\n");
    web.write("src/exported.ts", "export const exp = 2;\n");
    web.write(
        "src/boot.tsx",
        "import { used } from './used';\nexport const v = used;\n",
    );
    web.write("src/used.ts", "export const used = 3;\n");
    web.write("src/pages/home.tsx", "export const Home = () => null;\n");
    web.write("src/orphan.ts", "export const orphan = 4;\n");
    let paths = web.code_paths();
    let findings = dead_modules::run_at(&paths, &paths, &web.current);
    assert_eq!(locations(&findings), [("src/orphan.ts", 1, Severity::Warning)]);

    let mut contract = TempRepo::new("dep12-contract");
    contract.write("pristine.toml", "entrypoints = [\"custom/entry.py\"]\n");
    contract.write("custom/entry.py", "from custom.dep import val\nX = val\n");
    contract.write("custom/dep.py", "val = 1\n");
    contract.write("custom/dead.py", "dead = 2\n");
    let paths = contract.code_paths();
    let findings = dead_modules::run_at(&paths, &paths, &contract.current);
    assert_eq!(locations(&findings), [("custom/dead.py", 1, Severity::Warning)]);
}

#[test]
fn dep12_subset_scan_reports_only_checked_files() {
    let mut repo = TempRepo::new("dep12-subset");
    repo.git_init();
    repo.write("pkg/main.py", "from pkg.used import a\nX = a\n");
    repo.write("pkg/used.py", "a = 1\n");
    repo.write("pkg/dead_one.py", "b = 2\n");
    repo.write("pkg/dead_two.py", "c = 3\n");
    let paths = repo.code_paths();
    let checked = repo.paths(&["pkg/dead_one.py"]);
    let findings = dead_modules::run_at(&paths, &checked, &repo.current);
    assert_eq!(locations(&findings), [("pkg/dead_one.py", 1, Severity::Warning)]);
    let checked = repo.paths(&["pkg/used.py"]);
    assert!(dead_modules::run_at(&paths, &checked, &repo.current).is_empty());
}

#[test]
fn dep12_discovers_content_roots_and_nested_web_roots() {
    let mut content = TempRepo::new("dep12-content");
    content.write(
        "pyproject.toml",
        "[project.entry-points.\"my.plugins\"]\nplug = \"pkg.plugin:load\"\n",
    );
    content.write("pkg/__init__.py", "from pkg.api import greet\n__all__ = [\"greet\"]\n");
    content.write("pkg/api.py", "def greet() -> str:\n    return 'hi'\n");
    content.write("pkg/plugin.py", "def load() -> int:\n    return 1\n");
    content.write(
        "pkg/worker.py",
        "def run() -> None:\n    return None\nif __name__ == \"__main__\":\n    run()\n",
    );
    content.write("pkg/dead.py", "VAL = 9\n");
    let paths = content.code_paths();
    let findings = dead_modules::run_at(&paths, &paths, &content.current);
    assert_eq!(locations(&findings), [("pkg/dead.py", 1, Severity::Warning)]);

    let mut nested = TempRepo::new("dep12-nested");
    nested.write("backend/pyproject.toml", "[project.scripts]\nrun = \"pkg.cli:main\"\n");
    nested.write("backend/src/pkg/__init__.py", "");
    nested.write(
        "backend/src/pkg/cli.py",
        "from pkg.core import work\ndef main() -> int:\n    return work()\n",
    );
    nested.write("backend/src/pkg/core.py", "def work() -> int:\n    return 1\n");
    nested.write("packages/web/package.json", "{\"main\": \"./dist/index.js\"}");
    nested.write(
        "packages/web/src/index.ts",
        "import { helper } from './helper';\nexport const out = helper;\n",
    );
    nested.write("packages/web/src/helper.ts", "export const helper = 2;\n");
    nested.write(
        "packages/web/src/app/dashboard/page.tsx",
        "export default function Page() { return null; }\n",
    );
    nested.write(
        "packages/web/src/app/layout.tsx",
        "export default function Layout() { return null; }\n",
    );
    nested.write(
        "packages/web/src/middleware.ts",
        "export function middleware() { return null; }\n",
    );
    nested.write("packages/web/src/main.jsx", "export const boot = 1;\n");
    nested.write("packages/web/src/orphan.ts", "export const dead = 9;\n");
    let paths = nested.code_paths();
    let findings = dead_modules::run_at(&paths, &paths, &nested.current);
    assert_eq!(
        locations(&findings),
        [("packages/web/src/orphan.ts", 1, Severity::Warning)]
    );
}

#[test]
fn dep13_extracts_literals_and_skips_comments_and_exemptions() {
    let source = concat!(
        "const tok = localStorage.getItem(\"auth_token\");\n",
        "const res = fetch(\"/api/users\");\n",
        "const q = { queryKey: [\"user-profile\"] };\n",
        "bus.emit(\"order.created\", {});\n",
        "// localStorage.getItem(\"ignored_comment\");\n",
        "/* fetch(\"/api/ignored\"); */\n",
    );
    let hits = contract_strings::extract_contract_hits("src/a.ts", source);
    let simplified: Vec<(&str, &str, usize)> = hits
        .iter()
        .map(|(kind, value, line)| (kind.as_str(), value.as_str(), *line))
        .collect();
    assert_eq!(
        simplified,
        [
            ("storage", "auth_token", 1),
            ("route", "/api/users", 2),
            ("queryKey", "user-profile", 3),
            ("event", "order.created", 4),
        ]
    );
    assert!(contract_strings::extract_contract_hits("src/constants.ts", source).is_empty());
    assert!(contract_strings::extract_contract_hits("tests/a.test.ts", source).is_empty());
    assert!(contract_strings::extract_contract_hits("src/a.ts", "localStorage.getItem(\"abc\");").is_empty());
}

#[test]
fn dep13_flags_duplicates_across_script_and_python_families() {
    let mut scripts = TempRepo::new("dep13-scripts");
    scripts.write(
        "src/a.ts",
        concat!(
            "const tok = localStorage.getItem(\"auth_token\");\n",
            "const res = fetch(\"/api/users\");\n",
            "const q = { queryKey: [\"user-profile\"] };\n",
            "bus.emit(\"order.created\", { tok, res, q });\n",
        ),
    );
    scripts.write(
        "src/b.tsx",
        concat!(
            "sessionStorage.setItem(\"auth_token\", \"v\");\n",
            "fetch(\"/api/users\");\n",
            "const q = { queryKey: [\"user-profile\"] };\n",
            "bus.subscribe(\"order.created\", () => {});\n",
        ),
    );
    let paths = scripts.code_paths();
    let findings = contract_strings::run_at(&paths, &scripts.current, &FxHashMap::default());
    assert_eq!(findings.len(), 8);
    assert!(findings.iter().all(|finding| finding.severity == Severity::Warning));
    assert!(findings.iter().any(|finding| {
        finding
            .message
            .contains("contract literal 'auth_token' is hardcoded in 2 files")
    }));

    let mut python = TempRepo::new("dep13-python");
    python.write(
        "app/orders.py",
        "@router.get(\"/v1/orders/{id}\")\ndef get_order() -> None:\n    bus.publish(\"invoice.paid\")\n",
    );
    python.write(
        "app/billing.py",
        "@app.post(\"/v1/orders/{id}\")\ndef pay_order() -> None:\n    bus.subscribe(\"invoice.paid\")\n",
    );
    let paths = python.code_paths();
    let findings = contract_strings::run_at(&paths, &python.current, &FxHashMap::default());
    assert_eq!(
        locations(&findings),
        [
            ("app/billing.py", 1, Severity::Warning),
            ("app/billing.py", 3, Severity::Warning),
            ("app/orders.py", 1, Severity::Warning),
            ("app/orders.py", 3, Severity::Warning),
        ]
    );
}

#[test]
fn dep13_subset_uses_repository_occurrences_and_cached_hits() {
    let mut repo = TempRepo::new("dep13-subset");
    repo.git_init();
    repo.write("src/a.ts", "localStorage.getItem(\"session_id\");\n");
    repo.write("src/b.ts", "localStorage.removeItem(\"session_id\");\n");
    let checked = repo.paths(&["src/a.ts"]);
    let findings = contract_strings::run_at(&checked, &repo.current, &FxHashMap::default());
    assert_eq!(locations(&findings), [("src/a.ts", 1, Severity::Warning)]);
    assert!(findings[0].message.contains("hardcoded in 2 files"));

    let mut cached = TempRepo::new("dep13-cache");
    cached.write("src/a.ts", "export const a = 1;\n");
    cached.write("src/b.ts", "export const b = 2;\n");
    let paths = cached.code_paths();
    let mut outcomes = FxHashMap::default();
    for path in &paths {
        let mut outcome = CheckedOutcome::new(Vec::new());
        outcome.contract_hits = Some(vec![("storage".to_string(), "cached_key".to_string(), 7)]);
        outcomes.insert(path.clone(), Outcome::Checked(outcome));
    }
    let findings = contract_strings::run_at(&paths, &cached.current, &outcomes);
    assert_eq!(
        locations(&findings),
        [("src/a.ts", 7, Severity::Warning), ("src/b.ts", 7, Severity::Warning)]
    );
}

#[test]
fn dep13_separates_kind_and_language_keys() {
    let mut repo = TempRepo::new("dep13-keys");
    repo.write("src/a.ts", "localStorage.getItem(\"user_session\");\n");
    repo.write("src/b.ts", "export const q = { queryKey: [\"user_session\"] };\n");
    repo.write(
        "app/routes.py",
        "@app.get(\"/api/single\")\ndef single() -> None:\n    return None\n",
    );
    repo.write("web/client.ts", "fetch(\"/api/single\");\n");
    let paths = repo.code_paths();
    assert!(contract_strings::run_at(&paths, &repo.current, &FxHashMap::default()).is_empty());
}

#[test]
fn dep14_flags_only_unregistered_routers() {
    let mut repo = TempRepo::new("dep14-unregistered");
    repo.write("backend/__init__.py", "");
    repo.write(
        "backend/routes/__init__.py",
        "from backend.routes.users import router as users_router\n",
    );
    repo.write(
        "backend/routes/users.py",
        concat!(
            "from fastapi import APIRouter\n",
            "router = APIRouter()\n",
            "@router.get(\"/api/users\")\n",
            "def list_users() -> list[str]:\n    return []\n",
        ),
    );
    repo.write(
        "backend/routes/orphan.py",
        concat!(
            "from fastapi import APIRouter\n",
            "orphan_router = APIRouter()\n",
            "@orphan_router.post(\"/api/orphan\")\n",
            "def create_orphan() -> dict[str, str]:\n    return {}\n",
        ),
    );
    repo.write(
        "backend/main.py",
        concat!(
            "from fastapi import FastAPI\n",
            "from backend.routes import users_router\n",
            "app = FastAPI()\n",
            "app.include_router(users_router)\n",
        ),
    );
    let paths = repo.code_paths();
    let findings = fullstack_parity::run_at(&paths, &paths, &repo.current);
    assert_eq!(locations(&findings), [("backend/routes/orphan.py", 2, Severity::Error)]);
    assert!(findings[0].message.contains("APIRouter 'orphan_router'"));
}

#[test]
fn dep14_normalizes_duplicate_routes_and_frontend_fetches() {
    let mut repo = TempRepo::new("dep14-routes");
    repo.write(
        "backend/users_a.py",
        concat!(
            "from fastapi import APIRouter\n",
            "router = APIRouter(prefix=\"/api/users\")\n",
            "@router.get(\"/{user_id}\")\n",
            "def get_a() -> dict[str, str]:\n    return {}\n",
        ),
    );
    repo.write(
        "backend/users_b.py",
        concat!(
            "from fastapi import FastAPI\n",
            "from backend.users_a import router\n",
            "app = FastAPI()\n",
            "app.include_router(router)\n",
            "@app.get(\"/api/users/{id:int}\")\n",
            "def get_b() -> dict[str, str]:\n    return {}\n",
            "@app.post(\"/api/users/{id:int}\")\n",
            "def post_b() -> dict[str, str]:\n    return {}\n",
        ),
    );
    let paths = repo.code_paths();
    let findings = fullstack_parity::run_at(&paths, &paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("backend/users_a.py", 3, Severity::Error),
            ("backend/users_b.py", 5, Severity::Error),
        ]
    );
    assert!(
        findings
            .iter()
            .all(|finding| finding.message.contains("GET /api/users/{}")),
        "{findings:#?}"
    );

    let mut fetch = TempRepo::new("dep14-fetch");
    fetch.write(
        "backend/users.py",
        concat!(
            "from fastapi import APIRouter\n",
            "router = APIRouter()\n",
            "@router.get(\"/users/{user_id}\")\n",
            "def get_user() -> dict[str, str]:\n    return {}\n",
        ),
    );
    fetch.write(
        "backend/main.py",
        concat!(
            "from fastapi import FastAPI\n",
            "from backend.users import router\n",
            "app = FastAPI()\n",
            "app.include_router(router, prefix=\"/api\")\n",
        ),
    );
    fetch.write(
        "web/client.ts",
        concat!(
            "export const ok = (id: string) => fetch(`/api/users/${id}?full=1`);\n",
            "export const bad = () => fetch(\"/api/orders\");\n",
            "export const dyn = (res: string) => fetch(`/api/${res}`);\n",
        ),
    );
    let paths = fetch.code_paths();
    let findings = fullstack_parity::run_at(&paths, &paths, &fetch.current);
    assert_eq!(locations(&findings), [("web/client.ts", 2, Severity::Warning)]);
    assert!(findings[0].message.contains("/api/orders"));
}

#[test]
fn dep14_flags_duplicate_settings_and_honors_env_prefixes() {
    let mut repo = TempRepo::new("dep14-settings");
    let template = |class: &str, field: &str| {
        format!(
            "from typing import ClassVar\nfrom pydantic_settings import BaseSettings, SettingsConfigDict\nclass {class}(BaseSettings):\n    model_config: SettingsConfigDict = SettingsConfigDict()\n    _internal: str = 'x'\n    SHARED_CONST: ClassVar[str] = 'v'\n    {field}: str = 'sqlite://'\n"
        )
    };
    repo.write("app/config_a.py", &template("SettingsA", "database_url"));
    repo.write("app/config_b.py", &template("SettingsB", "DATABASE_URL"));
    let paths = repo.code_paths();
    let findings = fullstack_parity::run_at(&paths, &paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("app/config_a.py", 7, Severity::Warning),
            ("app/config_b.py", 7, Severity::Warning),
        ]
    );

    let mut prefixes = TempRepo::new("dep14-prefixes");
    prefixes.write(
        "backend/db_cfg.py",
        concat!(
            "from pydantic_settings import BaseSettings, SettingsConfigDict\n",
            "class DbSettings(BaseSettings):\n",
            "    model_config = SettingsConfigDict(env_prefix=\"DB_\")\n",
            "    host: str = \"localhost\"\n",
        ),
    );
    prefixes.write(
        "backend/redis_cfg.py",
        concat!(
            "from pydantic_settings import BaseSettings\n",
            "class RedisSettings(BaseSettings):\n",
            "    class Config:\n",
            "        env_prefix = \"REDIS_\"\n",
            "    host: str = \"localhost\"\n",
        ),
    );
    let paths = prefixes.code_paths();
    assert!(fullstack_parity::run_at(&paths, &paths, &prefixes.current).is_empty());
}

#[test]
fn dep14_supports_keyword_mounts_and_multiple_routers() {
    let mut repo = TempRepo::new("dep14-mounts");
    repo.write(
        "backend/routers.py",
        concat!(
            "from fastapi import APIRouter\n",
            "pub_router = APIRouter()\n",
            "adm_router = APIRouter()\n",
            "root_router = APIRouter()\n",
            "@pub_router.get(\"/items\")\ndef pub_items() -> list[str]:\n    return []\n",
            "@adm_router.get(\"/items\")\ndef adm_items() -> list[str]:\n    return []\n",
            "@root_router.get(\"/api/ping\")\ndef ping() -> dict[str, str]:\n    return {}\n",
        ),
    );
    repo.write(
        "backend/main.py",
        concat!(
            "from fastapi import FastAPI\n",
            "from backend.routers import adm_router, pub_router, root_router\n",
            "app = FastAPI()\n",
            "app.include_router(pub_router, prefix=\"/api/pub\")\n",
            "app.include_router(adm_router, prefix=\"/api/adm\")\n",
            "app.include_router(root_router, prefix=\"\")\n",
        ),
    );
    repo.write(
        "web/client.ts",
        concat!(
            "export const a = () => fetch(\"/api/pub/items\");\n",
            "export const b = () => fetch(\"/api/adm/items\");\n",
            "export const c = () => fetch(\"/api/ping\");\n",
        ),
    );
    let paths = repo.code_paths();
    assert!(fullstack_parity::run_at(&paths, &paths, &repo.current).is_empty());
}

#[test]
fn dep14_supports_empty_routes_keyword_mounts_and_monorepos() {
    let mut empty = TempRepo::new("dep14-empty-route");
    empty.write(
        "backend/users.py",
        concat!(
            "from fastapi import APIRouter\n",
            "router = APIRouter()\n",
            "@router.get(\"\")\n",
            "def list_users() -> list[str]:\n    return []\n",
        ),
    );
    empty.write(
        "backend/main.py",
        concat!(
            "from fastapi import FastAPI\n",
            "from backend.users import router\n",
            "app = FastAPI()\n",
            "app.include_router(router=router, prefix=\"/api/users\")\n",
        ),
    );
    empty.write("web/client.ts", "export const load = () => fetch(\"/api/users\");\n");
    let paths = empty.code_paths();
    assert!(fullstack_parity::run_at(&paths, &paths, &empty.current).is_empty());

    let mut monorepo = TempRepo::new("dep14-monorepo");
    monorepo.write("apps/a/pyproject.toml", "[project]\nname = \"a\"\n");
    monorepo.write(
        "apps/a/src/settings.py",
        "from pydantic_settings import BaseSettings\nclass S(BaseSettings):\n    port: int = 8000\n",
    );
    monorepo.write(
        "apps/a/src/routers/api/v1/items/route.py",
        concat!(
            "from fastapi import APIRouter\n",
            "router = APIRouter()\n",
            "@router.get(\"/{item_id}\")\n",
            "def get_item(item_id: str) -> dict[str, str]:\n    return {}\n",
        ),
    );
    monorepo.write(
        "apps/a/src/routers/api/v1/orders/route.py",
        concat!(
            "from fastapi import APIRouter\n",
            "router = APIRouter()\n",
            "@router.get(\"/{order_id}\")\n",
            "def get_order(order_id: str) -> dict[str, str]:\n    return {}\n",
        ),
    );
    monorepo.write("apps/b/pyproject.toml", "[project]\nname = \"b\"\n");
    monorepo.write(
        "apps/b/src/settings.py",
        "from pydantic_settings import BaseSettings\nclass S(BaseSettings):\n    port: int = 8001\n",
    );
    monorepo.write(
        "apps/b/src/main.py",
        concat!(
            "from fastapi import APIRouter, FastAPI\n",
            "app = FastAPI()\n",
            "router = APIRouter(prefix='/v1')\n",
            "@router.post(\"/skills/match\")\ndef match() -> dict[str, str]:\n    return {}\n",
            "app.include_router(router)\n",
        ),
    );
    monorepo.write(
        "apps/web/src/client.ts",
        "export const run = () => fetch('/api/skills/match');\n",
    );
    let paths = monorepo.code_paths();
    assert!(fullstack_parity::run_at(&paths, &paths, &monorepo.current).is_empty());
}

#[test]
fn dep14_checks_axios_and_ky_fetches() {
    let mut repo = TempRepo::new("dep14-clients");
    repo.write(
        "backend/app.py",
        "from fastapi import FastAPI\napp = FastAPI()\n@app.get(\"/api/users\")\ndef users():\n    return []\n",
    );
    repo.write(
        "web/client.ts",
        concat!(
            "import axios from \"axios\";\n",
            "export const bad = () => axios.get(\"/api/missing\");\n",
            "export const worse = () => ky.post(\"/api/also-missing\");\n",
        ),
    );
    let paths = repo.code_paths();
    let findings = fullstack_parity::run_at(&paths, &paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("web/client.ts", 2, Severity::Warning),
            ("web/client.ts", 3, Severity::Warning),
        ]
    );
}

#[test]
fn dep15_flags_script_dev_and_missing_dependencies() {
    let mut repo = TempRepo::new("dep15-scripts");
    repo.write(
        "package.json",
        concat!(
            "{\"name\": \"@acme/app\", \"dependencies\": {\"react\": \"^19\"}, ",
            "\"peerDependencies\": {\"zod\": \"^3\"}, \"optionalDependencies\": {\"fsevents\": \"^2\"}, ",
            "\"devDependencies\": {\"vitest\": \"^2\", \"@types/node\": \"^22\"}}",
        ),
    );
    repo.write(
        "src/app.tsx",
        concat!(
            "import React from \"react\";\n",
            "import { z } from \"zod/v4\";\n",
            "import fsevents from \"fsevents\";\n",
            "import { own } from \"@acme/app/util\";\n",
            "import { describe } from \"vitest\";\n",
            "import type { Buffer } from \"@types/node\";\n",
            "import axios from \"axios/lib/core\";\n",
            "import { missing } from \"@scope/missing/sub\";\n",
            "export const all = [React, z, fsevents, own, describe, axios, missing];\n",
        ),
    );
    let paths = repo.code_paths();
    let findings = declared_deps::run_at(&paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("src/app.tsx", 5, Severity::Error),
            ("src/app.tsx", 7, Severity::Warning),
            ("src/app.tsx", 8, Severity::Warning),
        ]
    );
    assert!(findings[0].message.contains("devDependency 'vitest'"));
    assert!(findings[1].message.contains("undeclared package 'axios'"));
    assert!(findings[2].message.contains("undeclared package '@scope/missing'"));
}

#[test]
fn dep15_honors_tsconfig_aliases_and_catch_all_local_targets() {
    let mut repo = TempRepo::new("dep15-aliases");
    repo.write(
        "package.json",
        "{\"dependencies\": {}, \"devDependencies\": {\"vitest\": \"^2\"}}",
    );
    repo.write(
        "tsconfig.json",
        "{\"compilerOptions\": {\"baseUrl\": \".\", \"paths\": {\"@/*\": [\"src/*\"], \"~utils\": [\"src/u.ts\"], \"*\": [\"./src/*\"]}}}",
    );
    repo.write("src/u.ts", "export const u = 1;\n");
    repo.write("src/local_util.ts", "export const val = 1;\n");
    repo.write("src/components/Button.tsx", "export const Button = () => null;\n");
    repo.write(
        "src/app.ts",
        concat!(
            "import fs from \"node:fs\";\n",
            "import { readFile } from \"fs/promises\";\n",
            "import rawSvg from \"icons/a.svg?raw\";\n",
            "import { Button } from \"@/components/Button\";\n",
            "import { u } from \"~utils\";\n",
            "import { val } from \"local_util\";\n",
            "import { describe } from \"vitest\";\n",
            "export const out = [fs, readFile, rawSvg, Button, u, val, describe];\n",
        ),
    );
    let paths = repo.code_paths();
    let findings = declared_deps::run_at(&paths, &repo.current);
    assert_eq!(locations(&findings), [("src/app.ts", 7, Severity::Error)]);
}

#[test]
fn dep15_uses_nearest_package_and_deduplicates_subpaths() {
    let mut repo = TempRepo::new("dep15-nearest");
    repo.write("package.json", "{\"dependencies\": {\"vitest\": \"^2\"}}");
    repo.write(
        "packages/web/package.json",
        "{\"dependencies\": {\"react\": \"^19\"}, \"devDependencies\": {\"vitest\": \"^2\"}}",
    );
    repo.write(
        "packages/web/src/index.ts",
        concat!(
            "import React from \"react\";\n",
            "import { vi } from \"vitest\";\n",
            "import { utils } from \"vitest/utils\";\n",
            "export const out = [React, vi, utils];\n",
        ),
    );
    let paths = repo.code_paths();
    let findings = declared_deps::run_at(&paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [("packages/web/src/index.ts", 2, Severity::Error)]
    );
}

#[test]
fn dep15_checks_python_dependencies_aliases_and_transitives() {
    let mut repo = TempRepo::new("dep15-python");
    repo.write(
        "pyproject.toml",
        concat!(
            "[project]\nname = \"demo\"\ndependencies = [\"httpx>=0.27\"]\n",
            "[dependency-groups]\nworker = [\"pyyaml>=6\"]\ndev = [\"pytest>=8\"]\n",
        ),
    );
    repo.write(
        "demo/app.py",
        "import httpx\nimport anyio\nimport yaml\nimport pytest\nimport mystery_pkg\n",
    );
    let paths = repo.code_paths();
    let findings = declared_deps::run_at(&paths, &repo.current);
    assert_eq!(
        locations(&findings),
        [
            ("demo/app.py", 4, Severity::Error),
            ("demo/app.py", 5, Severity::Warning),
        ]
    );
}

#[test]
fn dep15_skips_python_type_checking_optional_and_local_imports() {
    let mut repo = TempRepo::new("dep15-python-skips");
    repo.write(
        "pyproject.toml",
        "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
    );
    repo.write("demo/local.py", "VALUE = 1\n");
    repo.write(
        "demo/app.py",
        concat!(
            "from typing import TYPE_CHECKING\n",
            "from . import local\n",
            "import demo\n",
            "if TYPE_CHECKING:\n",
            "    import pytest\n",
            "try:\n",
            "    import optional_missing\n",
            "except ImportError:\n",
            "    import fallback_missing\n",
            "import httpx\n",
        ),
    );
    repo.write("scripts/tool.py", "import pytest\n");
    repo.write("demo/app_test.py", "import pytest\n");
    let paths = repo.code_paths();
    assert!(declared_deps::run_at(&paths, &repo.current).is_empty());
}

#[test]
fn dep15_python_branch_skipping_and_try_order_match_python() {
    let mut branches = TempRepo::new("dep15-branches");
    branches.write(
        "pyproject.toml",
        "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
    );
    branches.write(
        "demo/branches.py",
        concat!(
            "from typing import TYPE_CHECKING\n",
            "if __debug__:\n",
            "    import httpx\n",
            "elif TYPE_CHECKING:\n",
            "    import pytest\n",
            "else:\n",
            "    import mystery_pkg\n",
        ),
    );
    let paths = branches.code_paths();
    assert!(declared_deps::run_at(&paths, &branches.current).is_empty());

    let mut trying = TempRepo::new("dep15-try-order");
    trying.write(
        "pyproject.toml",
        "[project]\nname = \"demo\"\ndependencies = [\"httpx\"]\n[dependency-groups]\ndev = [\"pytest\"]\n",
    );
    trying.write(
        "demo/app.py",
        concat!(
            "try:\n",
            "    import httpx\n",
            "except ValueError:\n",
            "    import pytest\n",
            "finally:\n",
            "    import pytest\n",
        ),
    );
    let paths = trying.code_paths();
    let findings = declared_deps::run_at(&paths, &trying.current);
    assert_eq!(locations(&findings), [("demo/app.py", 6, Severity::Error)]);
}

#[test]
fn dep15_cached_import_facts_match_a_full_reparse() {
    let mut repo = TempRepo::new("dep15-cached");
    repo.write(
        "pyproject.toml",
        concat!(
            "[project]\nname = \"demo\"\ndependencies = [\"httpx>=0.27\"]\n",
            "[dependency-groups]\ndev = [\"pytest>=8\", \"pyyaml>=6\"]\n",
        ),
    );
    repo.write("demo/local.py", "VALUE = 1\n");
    repo.write(
        "demo/app.py",
        concat!(
            "from typing import TYPE_CHECKING\n",
            "from . import local\n",
            "import demo\n",
            "import os\n",
            "import httpx\n",
            "import anyio\n",
            "import pandas\n",
            "import pytest\n",
            "import pytest as runner\n",
            "import json.decoder\n",
            "if TYPE_CHECKING:\n",
            "    import numpy\n",
        ),
    );
    repo.write(
        "demo/guarded.py",
        concat!(
            "try:\n",
            "    import orjson\n",
            "except ImportError:\n",
            "    import fallback_missing\n",
            "else:\n",
            "    import httpx\n",
            "finally:\n",
            "    import pandas\n",
        ),
    );
    repo.write(
        "demo/repeated.py",
        concat!(
            "try:\n",
            "    import pandas\n",
            "except ImportError:\n",
            "    pass\n",
            "import pandas\n",
            "from yaml import safe_load\n",
        ),
    );
    repo.write(
        "demo/branches.py",
        "if os.name:\n    import pandas\nelif TYPE_CHECKING:\n    import numpy\nelse:\n    import mystery_pkg\n",
    );
    repo.write(
        "demo/dynamic.py",
        "import importlib\nmod = importlib.import_module(\"mystery_dynamic\")\n",
    );
    repo.write("scripts/tool.py", "import pytest\n");
    repo.write(
        "package.json",
        "{\"name\": \"@acme/web\", \"dependencies\": {\"react\": \"^19\"}, \"devDependencies\": {\"vitest\": \"^2\"}}",
    );
    repo.write(
        "web/app.ts",
        concat!(
            "import React from \"react\";\n",
            "import fs from \"node:fs\";\n",
            "import { describe } from \"vitest\";\n",
            "import axios from \"axios/lib/core\";\n",
            "import type { Shape } from \"shape-types\";\n",
            "import { local } from \"./local\";\n",
            "export const all = [React, fs, describe, axios, local];\n",
        ),
    );
    repo.write(
        "web/repeated.ts",
        concat!(
            "import { vi } from \"vitest\";\n",
            "import { utils } from \"vitest/utils\";\n",
            "export const out = [vi, utils];\n",
        ),
    );
    let paths = repo.code_paths();
    let exact = declared_deps::run_at(&paths, &repo.current);
    assert_eq!(
        locations(&exact),
        [
            ("demo/app.py", 7, Severity::Warning),
            ("demo/app.py", 8, Severity::Error),
            ("demo/branches.py", 2, Severity::Warning),
            ("demo/repeated.py", 5, Severity::Warning),
            ("demo/repeated.py", 6, Severity::Error),
            ("web/app.ts", 3, Severity::Error),
            ("web/app.ts", 4, Severity::Warning),
            ("web/repeated.ts", 1, Severity::Error),
        ]
    );

    let all = cached_outcomes(&repo, &paths);
    assert_eq!(declared_deps::run_at_with_outcomes(&paths, &repo.current, &all), exact);

    let partial: FxHashMap<String, Outcome> = paths
        .iter()
        .enumerate()
        .filter(|(index, _)| index % 2 == 0)
        .filter_map(|(_, path)| all.get(path).map(|outcome| (path.clone(), outcome.clone())))
        .collect();
    assert_eq!(
        declared_deps::run_at_with_outcomes(&paths, &repo.current, &partial),
        exact
    );

    let empty = FxHashMap::default();
    assert_eq!(
        declared_deps::run_at_with_outcomes(&paths, &repo.current, &empty),
        exact
    );
}

fn cached_outcomes(repo: &TempRepo, paths: &[String]) -> FxHashMap<String, Outcome> {
    let mut outcomes = FxHashMap::default();
    for path in paths {
        let Ok(text) = std::fs::read_to_string(format!("{}/{path}", repo.current)) else {
            continue;
        };
        let mut outcome = CheckedOutcome::new(Vec::new());
        if path.ends_with(".py") {
            outcome.py_imports = crate::imports::python_statements::python_imports(&text)
                .into_iter()
                .map(|import| (import.line, import.level, import.module, import.names))
                .collect();
        } else {
            outcome.script_specs = crate::imports::script_imports::specifiers::raw_script_specifiers(&text);
        }
        outcomes.insert(path.clone(), Outcome::Checked(outcome));
    }
    outcomes
}

#[test]
fn dep15_exempts_script_configs_tests_stories_and_missing_manifests() {
    let mut repo = TempRepo::new("dep15-exemptions");
    repo.write("package.json", "{\"devDependencies\": {\"vitest\": \"^2\"}}");
    repo.write(
        "vite.config.ts",
        "import { defineConfig } from \"vitest\";\nexport default defineConfig;\n",
    );
    repo.write(
        "scripts/build.ts",
        "import { run } from \"undeclared-tool\";\nexport const r = run;\n",
    );
    repo.write(
        "src/app.test.ts",
        "import { describe } from \"vitest\";\nexport const d = describe;\n",
    );
    repo.write(
        "src/Button.stories.tsx",
        "import { Meta } from \"storybook\";\nexport const m = Meta;\n",
    );
    repo.write(
        "src/global.d.ts",
        "import type { X } from \"undeclared-types\";\nexport type Y = X;\n",
    );
    repo.write(
        "tests/helper.ts",
        "import { expect } from \"vitest\";\nexport const e = expect;\n",
    );
    let paths = repo.code_paths();
    assert!(declared_deps::run_at(&paths, &repo.current).is_empty());

    let mut missing = TempRepo::new("dep15-no-manifest");
    missing.git_init();
    missing.write("src/index.ts", "import x from \"anything\";\nexport const y = x;\n");
    let paths = missing.code_paths();
    assert!(declared_deps::run_at(&paths, &missing.current).is_empty());
}
