//! DEP-10: duplicate singleton resource construction.

mod file_facts;
mod script_facts;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::checks::definitions::{PathCheck, PathCheckContext};
use crate::imports::edges::SourceFile;
use crate::imports::repository::graph::repository_import_graph;
use crate::imports::repository::roots::nearest_manifest_root;
use crate::reports::findings::{Finding, Severity};
use crate::reports::outcomes::Outcome;

use file_facts::{Facts, PACKED_LINE};
use script_facts::{SCRIPT_SUFFIXES, ScriptSites, script_singleton_sites};

pub const CHECK_ID: &str = "DEP-10";
const SUMMARY: &str = "Detects heavyweight singleton resources (database engines/pools, Prisma/Redis/Supabase/QueryClient/HTTP client pools, AI/vector/cloud SDK clients, and Python pydantic-settings BaseSettings subclasses) constructed in more than one non-test Python or JS/TS module. Tests, migrations, alembic, scripts, and __main__.py are exempt.";

type SiteKey = (String, (String, bool));
type Sites = FxHashMap<SiteKey, FxHashMap<String, usize>>;

fn is_packed(row: &(String, usize)) -> bool {
    row.1 == PACKED_LINE || (row.1 == 0 && row.0.contains('\n'))
}

fn settings_rows(facts: &FxHashMap<String, Facts>) -> Vec<(String, (String, usize))> {
    facts
        .iter()
        .flat_map(|(path, rows)| {
            rows.iter()
                .filter(|row| row.1 == 0 && !row.0.contains('\n'))
                .map(|row| (path.clone(), row.clone()))
        })
        .collect()
}

fn settings(rows: &[(String, (String, usize))]) -> (FxHashSet<String>, FxHashSet<(String, String)>) {
    let mut known: FxHashSet<(String, String)> = FxHashSet::default();
    let mut edges: Vec<(String, char, String, String)> = Vec::new();
    for (path, (key, _)) in rows {
        if let Some(name) = key.strip_prefix("D:") {
            known.insert((path.clone(), name.to_string()));
            continue;
        }
        let Some(kind) = key.chars().next() else {
            continue;
        };
        if key.len() < 3 || key.as_bytes()[1] != b':' {
            continue;
        }
        let Some((name, base)) = key[2..].split_once(':') else {
            continue;
        };
        edges.push((path.clone(), kind, name.to_string(), base.to_string()));
    }
    loop {
        let names: FxHashSet<String> = known.iter().map(|(_, name)| name.clone()).collect();
        let mut added: FxHashSet<(String, String)> = FxHashSet::default();
        for (path, kind, name, base) in &edges {
            let matches = if *kind == 'L' {
                known.contains(&(path.clone(), base.clone()))
            } else {
                names.contains(base)
            };
            if matches {
                added.insert((path.clone(), name.clone()));
            }
        }
        if added.is_subset(&known) {
            return (names, known);
        }
        known.extend(added);
    }
}

fn settings_calls(
    path: &str,
    packed: &str,
    names: &FxHashSet<String>,
    known: &FxHashSet<(String, String)>,
) -> Vec<(String, bool, usize)> {
    if !names.iter().any(|name| packed.contains(&format!("{name}:"))) {
        return Vec::new();
    }
    let mut calls = Vec::new();
    for row in packed.lines() {
        let parts: Vec<&str> = row.split(':').collect();
        if parts.len() != 3 {
            continue;
        }
        let (target, caller, line) = (parts[0], parts[1], parts[2]);
        if !names.contains(target) {
            continue;
        }
        if !caller.is_empty() && !known.contains(&(path.to_string(), caller.to_string())) {
            continue;
        }
        if let Ok(line) = line.parse::<usize>() {
            calls.push((target.to_string(), true, line));
        }
    }
    calls
}

fn sites(facts: &FxHashMap<String, Facts>) -> Sites {
    let (names, known) = settings(&settings_rows(facts));
    let mut sites: Sites = FxHashMap::default();
    let mut roots: FxHashMap<String, String> = FxHashMap::default();
    for (path, items) in facts {
        let mut calls: Vec<(String, bool, usize)> = items
            .iter()
            .filter(|row| row.1 > 0 && row.1 != PACKED_LINE)
            .map(|row| (row.0.clone(), false, row.1))
            .collect();
        if let Some(packed) = items.last().filter(|row| is_packed(row)) {
            calls.extend(settings_calls(path, &packed.0, &names, &known));
        }
        if calls.is_empty() {
            continue;
        }
        let root = roots
            .entry(path.clone())
            .or_insert_with(|| nearest_manifest_root(path, &["pyproject.toml"]))
            .clone();
        for (key, is_settings, line) in calls {
            let modules = sites.entry((root.clone(), (key, is_settings))).or_default();
            match modules.get(path) {
                Some(existing) if *existing <= line => {}
                _ => {
                    modules.insert(path.clone(), line);
                }
            }
        }
    }
    sites
}

fn duplicate(path: &str, line: usize, key: &(String, bool), others: &str) -> Finding {
    let decision = if key.1 { "settings" } else { "resource" };
    let how = if key.1 { "with @lru_cache or " } else { "" };
    Finding::code(
        path,
        line,
        CHECK_ID,
        Severity::Error,
        format!(
            "singleton {decision} '{}' constructed in multiple modules (also in {others}); construct once {how}in lifespan/composition root and inject it",
            key.0
        ),
    )
}

fn outcome_facts(outcomes: &FxHashMap<String, Outcome>, path: &str) -> Option<Facts> {
    match outcomes.get(path) {
        Some(Outcome::Checked(outcome)) => outcome.singleton_facts.clone(),
        _ => None,
    }
}

fn collect(sources: &FxHashMap<String, SourceFile>, outcomes: &FxHashMap<String, Outcome>) -> FxHashMap<String, Facts> {
    let eligible: Vec<(String, &SourceFile, Option<Facts>)> = sources
        .iter()
        .filter(|(path, _)| path.ends_with(".py") && file_facts::is_eligible(path))
        .map(|(path, source)| (path.clone(), source, outcome_facts(outcomes, path)))
        .collect();
    let initial: Vec<(String, Option<Facts>)> = eligible
        .par_iter()
        .map(|(path, source, cached)| {
            if cached.is_some() {
                return (path.clone(), cached.clone());
            }
            if source.text().contains("class ") {
                return (path.clone(), Some(file_facts::extract_classes_only(source.text())));
            }
            (path.clone(), None)
        })
        .collect();
    let facts: FxHashMap<String, Facts> = initial
        .iter()
        .filter_map(|(path, rows)| rows.clone().map(|rows| (path.clone(), rows)))
        .collect();
    let (names, _) = settings(&settings_rows(&facts));
    let full: Vec<(String, Facts)> = eligible
        .par_iter()
        .filter(|(_path, source, cached)| cached.is_none() && file_facts::may_call(source.text(), &names))
        .map(|(path, source, _)| {
            let tree = crate::imports::python_statements::parse_python_ast(source.text());
            (
                path.clone(),
                file_facts::worker_facts(path, source.text(), tree.as_ref()).unwrap_or_default(),
            )
        })
        .collect();
    let mut collected = facts;
    for (path, rows) in full {
        collected.insert(path, rows);
    }
    collected.retain(|_, rows| !rows.is_empty());
    collected
}

pub fn check_singleton_resources(ctx: &PathCheckContext) -> Vec<Finding> {
    let paths = ctx.files;
    let has_python = paths.iter().any(|path| path.ends_with(".py"));
    let has_script = paths.iter().any(|path| {
        let lowered = path.to_lowercase();
        SCRIPT_SUFFIXES.iter().any(|suffix| lowered.ends_with(suffix))
    });
    if !has_python && !has_script {
        return Vec::new();
    }
    let graph = repository_import_graph(paths);
    let checked: FxHashSet<&String> = paths.iter().collect();
    let mut sites: Sites = if has_python {
        sites(&collect(&graph.sources, ctx.outcomes))
    } else {
        FxHashMap::default()
    };
    if has_script {
        let script: ScriptSites = script_singleton_sites(&graph.sources);
        for (key, modules) in script {
            let entry = sites.entry(key).or_default();
            entry.extend(modules);
        }
    }
    let mut findings = Vec::new();
    for ((_, key), modules) in &sites {
        if modules.len() <= 1 {
            continue;
        }
        for (path, line) in modules {
            if !checked.contains(path) {
                continue;
            }
            let mut others: Vec<&String> = modules.keys().filter(|other| *other != path).collect();
            others.sort();
            let others = others.iter().map(|other| other.as_str()).collect::<Vec<_>>().join(", ");
            findings.push(duplicate(path, *line, key, &others));
        }
    }
    findings.sort_by(|left, right| {
        left.path
            .cmp(&right.path)
            .then_with(|| left.line.cmp(&right.line))
            .then_with(|| left.message.cmp(&right.message))
    });
    findings
}

pub const CHECK: PathCheck = PathCheck {
    check_id: CHECK_ID,
    title: "Duplicate Singleton Resource Construction",
    summary: SUMMARY,
    run: check_singleton_resources,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::composition::architecture_a::test_support::{TempRepo, run_path_check, write_tree};
    use crate::reports::outcomes::{CheckedOutcome, Outcome};

    fn check(repo: &TempRepo, files: &[(&str, &str)]) -> Vec<Finding> {
        write_tree(repo.path(), files);
        let paths: Vec<String> = {
            let mut paths: Vec<String> = files.iter().map(|(path, _)| (*path).to_string()).collect();
            paths.sort();
            paths
        };
        run_path_check(repo.path(), &paths, check_singleton_resources)
    }

    fn locations(findings: &[Finding]) -> Vec<(String, usize)> {
        findings
            .iter()
            .map(|finding| (finding.path.clone(), finding.line))
            .collect()
    }

    #[test]
    fn flags_duplicate_db_cache_http_and_sdk_constructions_across_modules() {
        let repo = TempRepo::new("dep10-all");
        let mod_a = "from sqlalchemy import create_engine\nimport redis.asyncio as aioredis\nimport httpx\nfrom openai import AsyncOpenAI\ndef make() -> None:\n    create_engine('sqlite:///a')\n    aioredis.from_url('redis://a')\n    httpx.AsyncClient()\n    AsyncOpenAI()\n";
        let mod_b = "import sqlalchemy as sa\nfrom redis.asyncio import Redis\nfrom httpx import AsyncClient\nimport openai\ndef build() -> None:\n    sa.create_engine('sqlite:///b')\n    Redis.from_url('redis://b')\n    AsyncClient()\n    openai.AsyncOpenAI()\n";
        let findings = check(&repo, &[("app/db_a.py", mod_a), ("app/db_b.py", mod_b)]);
        assert_eq!(findings.len(), 8);
        assert!(
            findings
                .iter()
                .all(|finding| finding.check_id == CHECK_ID && finding.severity == Severity::Error)
        );
        let expected: FxHashSet<(String, usize)> = ["app/db_a.py", "app/db_b.py"]
            .iter()
            .flat_map(|path| (6..=9).map(move |line| ((*path).to_string(), line)))
            .collect();
        let actual: FxHashSet<(String, usize)> = locations(&findings).into_iter().collect();
        assert_eq!(actual, expected);
        assert!(
            findings
                .iter()
                .any(|finding| finding.message.contains("app/db_b.py") && finding.message.contains("lifespan"))
        );
    }

    #[test]
    fn keys_boto3_client_by_service_name_and_allows_distinct_services() {
        let distinct = TempRepo::new("dep10-boto-distinct");
        assert!(
            check(
                &distinct,
                &[
                    (
                        "app/storage.py",
                        "import boto3\ndef s3() -> object:\n    return boto3.client('s3')\n",
                    ),
                    (
                        "app/queue.py",
                        "import boto3\ndef sqs() -> object:\n    return boto3.client('sqs')\n",
                    ),
                ],
            )
            .is_empty()
        );

        let repeated = TempRepo::new("dep10-boto-dup");
        let findings = check(
            &repeated,
            &[
                (
                    "app/storage.py",
                    "import boto3\ndef s3() -> object:\n    return boto3.client('s3')\n",
                ),
                (
                    "app/uploads.py",
                    "from boto3 import client\ndef up() -> object:\n    return client(service_name='s3')\n",
                ),
            ],
        );
        assert_eq!(
            locations(&findings),
            vec![(String::from("app/storage.py"), 3), (String::from("app/uploads.py"), 3)]
        );
        assert!(
            findings
                .iter()
                .all(|finding| finding.message.contains("boto3.client(\"s3\")"))
        );
    }

    #[test]
    fn flags_duplicate_base_settings_subclass_and_allows_single_provider() {
        let single = TempRepo::new("dep10-settings-single");
        assert!(
            check(
                &single,
                &[
                    (
                        "app/config.py",
                        "from functools import lru_cache\nfrom pydantic_settings import BaseSettings\nclass AppSettings(BaseSettings):\n    env: str = 'dev'\n@lru_cache\ndef get_settings() -> AppSettings:\n    return AppSettings()\n",
                    ),
                    (
                        "app/worker.py",
                        "from app.config import get_settings\ndef run() -> str:\n    return get_settings().env\n",
                    ),
                ],
            )
            .is_empty()
        );

        let duplicated = TempRepo::new("dep10-settings-dup");
        let findings = check(
            &duplicated,
            &[
                (
                    "app/config.py",
                    "from functools import lru_cache\nfrom pydantic_settings import BaseSettings\nclass AppSettings(BaseSettings):\n    env: str = 'dev'\n@lru_cache\ndef get_settings() -> AppSettings:\n    return AppSettings()\n",
                ),
                (
                    "app/worker.py",
                    "from .config import AppSettings as Cfg\ndef run() -> str:\n    return Cfg().env\n",
                ),
            ],
        );
        assert_eq!(
            locations(&findings),
            vec![(String::from("app/config.py"), 7), (String::from("app/worker.py"), 3)]
        );
        assert!(
            findings
                .iter()
                .all(|finding| finding.message.contains("@lru_cache") && finding.message.contains("AppSettings"))
        );
    }

    #[test]
    fn exempts_tests_migrations_alembic_scripts_and_main_and_allows_single_module() {
        let repo = TempRepo::new("dep10-exempt");
        assert!(
            check(
                &repo,
                &[
                    (
                        "app/db.py",
                        "from sqlalchemy import create_engine\ndef make() -> tuple[object, object]:\n    return create_engine('sqlite:///a'), create_engine('sqlite:///b')\n",
                    ),
                    (
                        "tests/test_db.py",
                        "from sqlalchemy import create_engine\ndef t() -> object:\n    return create_engine('sqlite://')\n",
                    ),
                    (
                        "migrations/001_init.py",
                        "from sqlalchemy import create_engine\ndef m() -> object:\n    return create_engine('sqlite://')\n",
                    ),
                    (
                        "alembic/env.py",
                        "from sqlalchemy import create_engine\ndef e() -> object:\n    return create_engine('sqlite://')\n",
                    ),
                    (
                        "scripts/seed.py",
                        "from sqlalchemy import create_engine\ndef s() -> object:\n    return create_engine('sqlite://')\n",
                    ),
                    (
                        "app/__main__.py",
                        "from sqlalchemy import create_engine\ndef main() -> object:\n    return create_engine('sqlite://')\n",
                    ),
                ],
            )
            .is_empty()
        );
    }

    #[test]
    fn reports_only_checked_files_when_scanning_a_subset() {
        let repo = TempRepo::new("dep10-subset");
        write_tree(
            repo.path(),
            &[
                (
                    "app/a.py",
                    "import httpx\ndef a() -> object:\n    return httpx.AsyncClient()\n",
                ),
                (
                    "app/b.py",
                    "import httpx\ndef b() -> object:\n    return httpx.AsyncClient()\n",
                ),
            ],
        );
        let paths = vec![String::from("app/a.py")];
        let findings = run_path_check(repo.path(), &paths, check_singleton_resources);
        assert_eq!(locations(&findings), vec![(String::from("app/a.py"), 3)]);
        assert!(findings[0].message.contains("app/b.py"));
    }

    #[test]
    fn scopes_singletons_per_monorepo_app_manifest() {
        let repo = TempRepo::new("dep10-monorepo");
        assert!(
            check(
                &repo,
                &[
                    ("apps/api/pyproject.toml", "[project]\nname = \"api\"\n"),
                    (
                        "apps/api/main.py",
                        "import httpx\ndef client() -> object:\n    return httpx.AsyncClient()\n",
                    ),
                    ("apps/worker/pyproject.toml", "[project]\nname = \"worker\"\n"),
                    (
                        "apps/worker/main.py",
                        "import httpx\ndef client() -> object:\n    return httpx.AsyncClient()\n",
                    ),
                ],
            )
            .is_empty()
        );
    }

    #[test]
    fn unrelated_same_named_non_settings_class_and_deep_attribute_chain() {
        let repo = TempRepo::new("dep10-unrelated");
        let deep_chain = format!("obj{}()\n", ".a".repeat(1200));
        let deep_source = format!("def run(obj: object) -> object:\n    return {deep_chain}");
        assert!(
            check(
                &repo,
                &[
                    (
                        "app/a.py",
                        "from pydantic_settings import BaseSettings\nclass Settings(BaseSettings):\n    env: str = 'prod'\ndef load() -> Settings:\n    return Settings()\n",
                    ),
                    (
                        "app/b.py",
                        "from pydantic import BaseModel\nclass Settings(BaseModel):\n    theme: str = 'dark'\ndef ui() -> Settings:\n    return Settings()\n",
                    ),
                    ("app/deep.py", deep_source.as_str()),
                ],
            )
            .is_empty()
        );
    }

    #[test]
    fn flags_inherited_settings_subclasses_across_modules() {
        let repo = TempRepo::new("dep10-settings-inherited");
        let base = "from pydantic_settings import BaseSettings\nclass Base(BaseSettings):\n    env: str = 'dev'\n";
        let module = "from app.base import Base\nclass Settings(Base):\n    theme: str = 'x'\ndef load() -> Settings:\n    return Settings()\n";
        let findings = check(
            &repo,
            &[("app/base.py", base), ("app/a.py", module), ("app/b.py", module)],
        );
        assert_eq!(
            locations(&findings),
            vec![(String::from("app/a.py"), 5), (String::from("app/b.py"), 5)]
        );
        assert!(findings.iter().all(|finding| finding.message.contains("@lru_cache")));
    }

    #[test]
    fn reuses_singleton_facts_from_checked_outcomes() {
        let repo = TempRepo::new("dep10-outcomes");
        write_tree(
            repo.path(),
            &[
                (
                    "app/a.py",
                    "import httpx\ndef a() -> object:\n    return httpx.AsyncClient()\n",
                ),
                (
                    "app/b.py",
                    "import httpx\ndef b() -> object:\n    return httpx.AsyncClient()\n",
                ),
            ],
        );
        let paths = vec![String::from("app/a.py")];
        let findings = run_path_check_with_outcomes(repo.path(), &paths, |outcomes| {
            let mut checked = CheckedOutcome::new(Vec::new());
            checked.singleton_facts = Some(vec![(String::from("httpx.AsyncClient"), 3)]);
            outcomes.insert(String::from("app/a.py"), Outcome::Checked(checked));
        });
        assert_eq!(locations(&findings), vec![(String::from("app/a.py"), 3)]);
    }

    fn run_path_check_with_outcomes(
        root: &std::path::Path,
        paths: &[String],
        fill: impl FnOnce(&mut FxHashMap<String, Outcome>),
    ) -> Vec<Finding> {
        use crate::checks::composition::architecture_a::test_support::with_repo;
        with_repo(root, || {
            let mut outcomes = FxHashMap::default();
            fill(&mut outcomes);
            let context = PathCheckContext {
                files: paths,
                outcomes: &outcomes,
                graph_files: None,
            };
            check_singleton_resources(&context)
        })
    }

    #[test]
    fn flags_duplicate_script_singletons_and_scopes_per_manifest() {
        let repo = TempRepo::new("dep10-script");
        let findings = check(
            &repo,
            &[
                (
                    "src/db.ts",
                    "import { PrismaClient } from '@prisma/client';\nexport const db = new PrismaClient();\n",
                ),
                (
                    "src/cache.ts",
                    "import { PrismaClient } from '@prisma/client';\nexport const cache = new PrismaClient();\n",
                ),
            ],
        );
        assert_eq!(
            locations(&findings),
            vec![(String::from("src/cache.ts"), 2), (String::from("src/db.ts"), 2)]
        );
    }
}
