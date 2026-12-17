use std::fs::{self, File};
use std::io::Read;
use std::path::Path;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::catalog::check_listing::matches_selector;
use crate::checks::composition::architecture_b::extract_contract_hits;
use crate::checks::core::clones_and_types::{
    extract_python_clone_blocks, extract_python_structural_blocks, extract_script_clone_blocks,
    extract_script_structural_blocks,
};
use crate::checks::core::placement::{extract_cohesion_facts, extract_cohesion_facts_with_tree};
use crate::checks::definitions::PathCheckContext;
use crate::checks::registry::{file_checks_for, path_checks};
use crate::files::classification::{BINARY_SNIFF_BYTES, is_generated, is_minified, skip_reason};
use crate::files::git::repository_root;
use crate::files::path_roles::is_test_path;
use crate::imports::python_statements::{PythonImport, may_have_imports, python_imports_with_tree};
use crate::imports::repository::graph::{build_import_graph, enter_shared_graph_session, seed_worker_imports};
use crate::imports::script_imports::specifiers::raw_script_specifiers;
use crate::reports::findings::{Finding, FindingKind, Severity};
use crate::reports::outcomes::{CheckedOutcome, Outcome};
use crate::reports::triage::DependencyEdge;
use crate::services::outcome_cache::OutcomeCache;
use crate::syntax::{Language, ParsedFile};

pub const GRAPH_CONTEXT_CHECKS: &[&str] = &["TEST-9", "DEP-3", "DEP-6", "DEP-7", "DEP-8", "DEP-12", "DEP-14"];

pub fn default_jobs() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1)
}

fn read_head(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; BINARY_SNIFF_BYTES];
    let n = file.read(&mut buf)?;
    buf.truncate(n);
    Ok(buf)
}

fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        std::borrow::Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn inspect_file_with_bytes(shown_path: &str) -> (Outcome, Option<Vec<u8>>) {
    let path = Path::new(shown_path);
    let language = Language::from_path(path);
    let name_skip = skip_reason(path, b"");

    if language.is_none() || name_skip.is_some() {
        return match read_head(path) {
            Ok(head) => match skip_reason(path, &head) {
                Some(reason) => (Outcome::Skipped(reason.to_string()), Some(head)),
                None => (
                    Outcome::Unsupported("no grammar for this file type".to_string()),
                    Some(head),
                ),
            },
            Err(err) => (Outcome::Unchecked(format!("could not read the file: {err}")), None),
        };
    }

    let language = language.expect("checked above");
    let content = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => return (Outcome::Unchecked(format!("could not read the file: {err}")), None),
    };

    if let Some(reason) = skip_reason(path, &content) {
        return (Outcome::Skipped(reason.to_string()), Some(content));
    }

    let text = match String::from_utf8(content.clone()) {
        Ok(s) => s,
        Err(err) => String::from_utf8_lossy(err.as_bytes()).into_owned(),
    };

    if is_generated(&text) || is_minified(path, &text) {
        return (Outcome::Skipped("generated file".to_string()), Some(content));
    }

    let is_test = is_test_path(path);
    let parsed = match ParsedFile::parse(shown_path.to_string(), language, text, is_test) {
        Ok(parsed) => parsed,
        Err(err) => return (Outcome::Unchecked(err), None),
    };

    if parsed.root().has_error() {
        return (
            Outcome::Unchecked(format!(
                "could not parse as {}: the parser recovered from a syntax error",
                language.as_str()
            )),
            None,
        );
    }

    let checks = file_checks_for(language);
    let mut findings = Vec::new();
    for check in checks {
        findings.extend((check.run)(&parsed));
    }

    let mut checked = CheckedOutcome::new(findings);
    let normalized = normalize_newlines(&parsed.text);
    if language == Language::Python {
        if may_have_imports(&parsed.text) {
            checked.py_imports = python_imports_with_tree(&parsed.text, &parsed.tree)
                .into_iter()
                .map(|item| (item.line, item.level, item.module, item.names))
                .collect();
        }
        if !is_test {
            if parsed.text.contains("def ") {
                checked.py_blocks = extract_python_clone_blocks(&parsed.text);
                checked.structural_blocks = extract_python_structural_blocks(&parsed);
            }
            checked.cohesion_facts = extract_cohesion_facts_with_tree(shown_path, &normalized, &parsed.tree);
        }
        checked.contract_hits = Some(extract_contract_hits(shown_path, &normalized));
    } else if language.is_script() {
        checked.script_specs = raw_script_specifiers(&parsed.text);
        if !is_test {
            checked.clone_blocks = extract_script_clone_blocks(&parsed);
            checked.structural_blocks = extract_script_structural_blocks(&parsed);
            checked.cohesion_facts = extract_cohesion_facts(shown_path, &normalized);
        }
        checked.contract_hits = Some(extract_contract_hits(shown_path, &normalized));
    }

    (Outcome::Checked(checked), Some(content))
}

pub fn inspect_file(shown_path: &str) -> Outcome {
    inspect_file_with_bytes(shown_path).0
}

pub struct ExecutionResult {
    pub outcomes: FxHashMap<String, Outcome>,
    pub path_findings: Vec<Finding>,
    pub edges: Option<Vec<DependencyEdge>>,
}

fn seed_imports_from_outcomes(outcomes: &FxHashMap<String, Outcome>) {
    let mut py_map: FxHashMap<String, Vec<PythonImport>> = FxHashMap::default();
    let mut script_map: FxHashMap<String, Vec<(String, usize)>> = FxHashMap::default();
    for (path, outcome) in outcomes {
        let Outcome::Checked(checked) = outcome else {
            continue;
        };
        if path.ends_with(".py") {
            let imports = checked
                .py_imports
                .iter()
                .map(|(line, level, module, names)| PythonImport {
                    line: *line,
                    level: *level,
                    module: module.clone(),
                    names: names.clone(),
                })
                .collect();
            py_map.insert(path.clone(), imports);
        } else if Language::from_path(Path::new(path)).is_some_and(Language::is_script) {
            script_map.insert(path.clone(), checked.script_specs.clone());
        }
    }
    if !py_map.is_empty() || !script_map.is_empty() {
        seed_worker_imports(py_map, script_map);
    }
}

pub fn execute_checks(
    files: &[String],
    jobs: usize,
    no_cache: bool,
    only: &[String],
    need_edges: bool,
    graph_files: Option<&[String]>,
) -> ExecutionResult {
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let cache_root = repository_root(&cwd).unwrap_or_else(|| cwd.clone());
    let mut cache = if no_cache {
        None
    } else {
        Some(OutcomeCache::open(&cache_root))
    };

    let mut outcomes: FxHashMap<String, Outcome> = FxHashMap::default();
    let mut unchecked_files: Vec<String> = Vec::new();

    if let Some(ref store) = cache {
        for path in files {
            if let Some(hit) = store.lookup_fast(path) {
                outcomes.insert(path.clone(), hit);
            } else {
                unchecked_files.push(path.clone());
            }
        }
    } else {
        unchecked_files.extend(files.iter().cloned());
    }

    // Sort descending by size for optimal work-stealing load balance (LPT scheduling)
    if unchecked_files.len() > 1 {
        let mut sized: Vec<(u64, String)> = unchecked_files
            .into_iter()
            .map(|p| {
                let sz = fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                (sz, p)
            })
            .collect();
        sized.sort_by(|a, b| b.0.cmp(&a.0));
        unchecked_files = sized.into_iter().map(|(_, p)| p).collect();
    }

    let pool = rayon::ThreadPoolBuilder::new().num_threads(jobs.max(1)).build();

    if !unchecked_files.is_empty() {
        let fresh: Vec<(String, Outcome, Option<Vec<u8>>)> = match &pool {
            Ok(tp) => tp.install(|| {
                unchecked_files
                    .par_iter()
                    .map(|path| {
                        let (outcome, bytes) = inspect_file_with_bytes(path);
                        (path.clone(), outcome, bytes)
                    })
                    .collect()
            }),
            Err(_) => unchecked_files
                .iter()
                .map(|path| {
                    let (outcome, bytes) = inspect_file_with_bytes(path);
                    (path.clone(), outcome, bytes)
                })
                .collect(),
        };

        for (path, outcome, bytes) in fresh {
            if let Some(ref mut store) = cache {
                if let Some(ref raw) = bytes {
                    store.insert_with_bytes(&path, raw, outcome.clone());
                } else {
                    store.insert(&path, outcome.clone());
                }
            }
            outcomes.insert(path, outcome);
        }

        if let Some(ref mut store) = cache {
            let _ = store.save();
        }
    }

    let selected_path_checks: Vec<_> = path_checks()
        .iter()
        .copied()
        .filter(|check| only.is_empty() || only.iter().any(|sel| matches_selector(check.check_id, sel)))
        .collect();

    // Fast path: reuse cached path findings when repository snapshot is unchanged
    let can_cache_paths = cache.is_some() && graph_files.is_none() && !selected_path_checks.is_empty();
    let snapshot_key = if can_cache_paths {
        cache.as_ref().map(|c| c.path_snapshot_key(files, only))
    } else {
        None
    };

    if let (Some(store), Some(key)) = (cache.as_ref(), snapshot_key)
        && !need_edges
        && let Some(cached_path_findings) = store.path_findings_lookup(&key)
    {
        return ExecutionResult {
            outcomes,
            path_findings: cached_path_findings,
            edges: None,
        };
    }

    // Enter shared graph session and seed imports already extracted during file inspection
    let _graph_session = enter_shared_graph_session();
    seed_imports_from_outcomes(&outcomes);

    let mut path_findings: Vec<Finding> = if selected_path_checks.is_empty() {
        Vec::new()
    } else {
        let run_one = |check: &&crate::checks::definitions::PathCheck| -> Vec<Finding> {
            let targets = if let Some(gf) = graph_files {
                if GRAPH_CONTEXT_CHECKS.contains(&check.check_id) {
                    gf
                } else {
                    files
                }
            } else {
                files
            };
            let ctx = PathCheckContext {
                files: targets,
                outcomes: &outcomes,
                graph_files,
            };
            match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (check.run)(&ctx))) {
                Ok(found) => found,
                Err(_) => vec![Finding::verification(
                    ".",
                    1,
                    check.check_id,
                    Severity::Warning,
                    format!("path check {} failed (panic)", check.check_id),
                )],
            }
        };

        match &pool {
            Ok(tp) => tp.install(|| selected_path_checks.par_iter().flat_map(run_one).collect()),
            Err(_) => selected_path_checks.iter().flat_map(run_one).collect(),
        }
    };

    if graph_files.is_some() {
        let changed_set: FxHashSet<&str> = files.iter().map(String::as_str).collect();
        path_findings.retain(|f| {
            f.kind == FindingKind::Verification
                || !GRAPH_CONTEXT_CHECKS.contains(&f.check_id.as_str())
                || changed_set.contains(f.path.as_str())
        });
    }

    if let (Some(store), Some(key)) = (cache.as_ref(), snapshot_key) {
        let _ = store.path_findings_save(key, path_findings.clone());
    }

    let edges = if need_edges {
        let graph_targets = graph_files.unwrap_or(files);
        let graph = build_import_graph(graph_targets);
        Some(
            graph
                .edges
                .into_iter()
                .map(|e| DependencyEdge {
                    source: e.source,
                    target: e.target,
                })
                .collect(),
        )
    } else {
        None
    };

    ExecutionResult {
        outcomes,
        path_findings,
        edges,
    }
}
