use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use rustc_hash::FxHashMap;

use crate::checks::definitions::{FindingScope, PathCheck, PathCheckContext, SOURCE_LANGUAGES};
use crate::files::paths::{FileStat, S_IFREG, discovered_file_stat, fresh_file_stats, record_discovered_file_stat};
use crate::reports::findings::{Finding, FindingKind, Severity};

use super::{PathRun, run_live_path_checks};

static ACTIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static SHARED_INIT: OnceLock<usize> = OnceLock::new();

const CHECKS: [PathCheck; 6] = [
    synthetic_check("CHK-0", |_| record_bounded_work("CHK-0", 1)),
    synthetic_check("CHK-1", |_| record_bounded_work("CHK-1", 2)),
    synthetic_check("CHK-2", |_| panic!("synthetic path check panic")),
    synthetic_check("CHK-3", |_| record_bounded_work("CHK-3", 4)),
    synthetic_check("CHK-4", |_| record_bounded_work("CHK-4", 5)),
    synthetic_check("CHK-5", |_| record_bounded_work("CHK-5", 6)),
];

const fn synthetic_check(check_id: &'static str, run: fn(&PathCheckContext<'_>) -> Vec<Finding>) -> PathCheck {
    PathCheck {
        anchor: FindingScope::File,
        uses_graph: false,
        languages: SOURCE_LANGUAGES,
        check_id,
        title: "Synthetic",
        summary: "Synthetic test check",
        run,
    }
}

fn record_bounded_work(check_id: &str, line: usize) -> Vec<Finding> {
    let now = ACTIVE.fetch_add(1, Ordering::SeqCst) + 1;
    PEAK.fetch_max(now, Ordering::SeqCst);
    let total = *SHARED_INIT.get_or_init(|| {
        let (left, right) = rayon::join(|| 20usize, || 22usize);
        left + right
    });
    let stat_seen = discovered_file_stat("cached.rs").is_some();
    ACTIVE.fetch_sub(1, Ordering::SeqCst);
    vec![Finding::code(
        "cached.rs",
        line,
        check_id,
        Severity::Error,
        format!("total={total} stat={stat_seen}"),
    )]
}

fn sample_stat() -> FileStat {
    FileStat {
        mode: S_IFREG | 0o644,
        dev: 1,
        ino: 2,
        size: 10,
        mtime_ns: 3,
        ctime_ns: 4,
    }
}

#[test]
fn bounded_scoped_path_checks_honor_jobs_order_caches_and_nested_rayon() {
    ACTIVE.store(0, Ordering::SeqCst);
    PEAK.store(0, Ordering::SeqCst);
    let _stats = fresh_file_stats();
    record_discovered_file_stat("cached.rs", sample_stat());
    let refs: Vec<&PathCheck> = CHECKS.iter().collect();
    let files = vec!["cached.rs".to_string()];
    let outcomes = FxHashMap::default();
    let run = PathRun {
        checks: &refs,
        files: &files,
        graph_files: None,
        outcomes: &outcomes,
    };
    let findings = run_live_path_checks(run, 2);
    assert!(PEAK.load(Ordering::SeqCst) <= 2);
    let ids: Vec<&str> = findings.iter().map(|finding| finding.check_id.as_str()).collect();
    assert_eq!(ids, vec!["CHK-0", "CHK-1", "CHK-2", "CHK-3", "CHK-4", "CHK-5"]);
    assert_eq!(findings[2].kind, FindingKind::Verification);
    for index in [0, 1, 3, 4, 5] {
        assert_eq!(findings[index].message, "total=42 stat=true");
    }
}
