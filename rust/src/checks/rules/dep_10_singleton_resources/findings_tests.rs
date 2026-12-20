use super::tests::{SETTINGS_PROVIDER, check, run_path_check_with_outcomes};
use super::*;
use crate::checks::composition::architecture_a::singleton_facts::{
    extract_script_singletons, is_script_eligible, python_collect, sites,
};
use crate::checks::composition::architecture_a::test_support::{
    TempRepo, expect_locations, fixtures, message_contains, write_tree,
};
use crate::imports::edges::SourceFile;
use crate::reports::outcomes::{CheckedOutcome, Outcome};
const HTTP_SOURCE: &str = "import httpx\ndef client() -> object:\n    return httpx.AsyncClient()\n";
const PRISMA_SOURCE: &str = "import { PrismaClient } from '@prisma/client';\nexport const db = new PrismaClient();\n";
const MONOREPO_TREE: &[(&str, &str)] = fixtures![
    "apps/api/pyproject.toml" => "[project]\nname = \"api\"\n",
    "apps/api/main.py" => HTTP_SOURCE,
    "apps/worker/pyproject.toml" => "[project]\nname = \"worker\"\n",
    "apps/worker/main.py" => HTTP_SOURCE,
];
const SINGLE_SETTINGS_TREE: &[(&str, &str)] = fixtures![
    "app/config.py" => SETTINGS_PROVIDER,
    "app/worker.py" => "from app.config import get_settings\ndef run() -> str:\n    return get_settings().env\n",
];
#[test]
fn reports_only_checked_files_when_scanning_a_subset() {
    let repo = TempRepo::new("dep10-subset");
    write_tree(repo.path(), &[("app/a.py", HTTP_SOURCE), ("app/b.py", HTTP_SOURCE)]);
    let paths = vec![String::from("app/a.py")];
    let findings = run_path_check_with_outcomes(repo.path(), &paths, |_| {});
    expect_locations(&findings, &[("app/a.py", 3)]);
    assert!(message_contains(&findings, 0, "app/b.py"));
}
#[test]
fn allows_independent_monorepo_apps_and_a_single_cached_settings_provider() {
    for (label, files) in [
        ("dep10-monorepo", MONOREPO_TREE),
        ("dep10-settings-single", SINGLE_SETTINGS_TREE),
    ] {
        assert!(check(label, files).is_empty());
    }
}
#[test]
fn unrelated_same_named_non_settings_class_and_deep_attribute_chain() {
    let deep_chain = format!("obj{}()\n", ".a".repeat(1200));
    let deep_source = format!("def run(obj: object) -> object:\n    return {deep_chain}");
    let findings = check(
        "dep10-unrelated",
        fixtures![
            "app/a.py" => "from pydantic_settings import BaseSettings\nclass Settings(BaseSettings):\n    env: str = 'prod'\ndef load() -> Settings:\n    return Settings()\n",
            "app/b.py" => "from pydantic import BaseModel\nclass Settings(BaseModel):\n    theme: str = 'dark'\ndef ui() -> Settings:\n    return Settings()\n",
            "app/deep.py" => deep_source.as_str(),
        ],
    );
    assert!(findings.is_empty());
}
#[test]
fn flags_inherited_settings_subclasses_across_modules() {
    let base = "from pydantic_settings import BaseSettings\nclass Base(BaseSettings):\n    env: str = 'dev'\n";
    let module = "from app.base import Base\nclass Settings(Base):\n    theme: str = 'x'\ndef load() -> Settings:\n    return Settings()\n";
    let findings = check(
        "dep10-settings-inherited",
        &[("app/base.py", base), ("app/a.py", module), ("app/b.py", module)],
    );
    expect_locations(&findings, &[("app/a.py", 5), ("app/b.py", 5)]);
    assert!(findings.iter().all(|finding| finding.message.contains("@lru_cache")));
}
#[test]
fn reports_expected_locations_for_cached_outcomes_and_script_singletons() {
    let repo = TempRepo::new("dep10-outcomes");
    write_tree(repo.path(), &[("app/a.py", HTTP_SOURCE), ("app/b.py", HTTP_SOURCE)]);
    let paths = vec![String::from("app/a.py")];
    let cached = run_path_check_with_outcomes(repo.path(), &paths, |outcomes| {
        let mut checked = CheckedOutcome::new(Vec::new());
        checked.singleton_facts = Some(vec![(String::from("httpx.AsyncClient"), 3)]);
        outcomes.insert(String::from("app/a.py"), Outcome::checked(checked));
    });
    let script = check(
        "dep10-script",
        fixtures!["src/db.ts" => PRISMA_SOURCE, "src/cache.ts" => PRISMA_SOURCE],
    );
    for (findings, expected) in [
        (cached, &[("app/a.py", 3)][..]),
        (script, &[("src/cache.ts", 2), ("src/db.ts", 2)][..]),
    ] {
        expect_locations(&findings, expected);
    }
}
#[test]
fn skips_non_checked_outcomes_and_their_counterparts() {
    let repo = TempRepo::new("dep10-skipped");
    write_tree(repo.path(), &[("app/a.py", HTTP_SOURCE), ("app/b.py", HTTP_SOURCE)]);
    let paths = vec![String::from("app/a.py"), String::from("app/b.py")];
    let findings = run_path_check_with_outcomes(repo.path(), &paths, |outcomes| {
        outcomes.insert(String::from("app/a.py"), Outcome::Skipped(String::new()));
    });
    assert!(findings.is_empty());
}
#[test]
fn extracts_constructor_and_factory_singletons() {
    let source = "import { PrismaClient } from '@prisma/client';\nimport Redis from 'ioredis';\nexport const prisma = new PrismaClient();\nexport const cache = new Redis();\n";
    let found = extract_script_singletons(source);
    for (key, line) in [("PrismaClient", 3), ("ioredis.Redis", 4)] {
        assert!(found.contains(&(key.to_string(), line)));
    }
}
#[test]
fn ignores_type_imports_comments_and_declarations() {
    let source = "import type { PrismaClient } from '@prisma/client';\n// new PrismaClient()\nexport const make = () => new PrismaClient();\n";
    assert!(extract_script_singletons(source).is_empty());
    let source = "import { PrismaClient } from '@prisma/client';\nconst make = () => new PrismaClient();\n";
    assert_eq!(
        extract_script_singletons(source),
        vec![(String::from("PrismaClient"), 2)]
    );
}
#[test]
fn eligibility_exempts_tests_stories_configs_and_declarations() {
    assert!(is_script_eligible("app/db.ts"));
    for path in [
        "tests/db.ts",
        "app/db.test.ts",
        "app/client.config.ts",
        "app/Button.stories.tsx",
        "app/types.d.ts",
        "stories/db.ts",
    ] {
        assert!(!is_script_eligible(path), "{path}");
    }
}
#[test]
fn cache_hits_do_not_load_source_text() {
    for (path, key, line) in [
        ("src/lazy.ts", "PrismaClient", 2),
        ("app/lazy.py", "httpx.AsyncClient", 3),
    ] {
        let path = String::from(path);
        let sources = FxHashMap::from_iter([(path.clone(), SourceFile::lazy(path.clone()))]);
        let mut checked = CheckedOutcome::new(Vec::new());
        checked.singleton_facts = Some(vec![(key.to_string(), line)]);
        let outcomes = FxHashMap::from_iter([(path.clone(), Outcome::checked(checked))]);
        if path.ends_with(".py") {
            let facts = python_collect::collect(&sources, &outcomes);
            assert_eq!(facts[&path], vec![(key.to_string(), line)]);
        } else {
            let found = sites::script_singleton_sites(&sources, &outcomes);
            assert!(found.values().any(|modules| modules.get(&path) == Some(&line)));
        }
        assert!(!sources[&path].is_loaded());
    }
}
