use super::super::check_python_pitfalls;
use crate::checks::boundaries::execution_b::test_support::{E, Python, W, case, run};

const CARGO_CULT: &str = include_str!("fixtures/cargo_cult.py.txt");
const ASYNCIO_RUNS: &str = include_str!("fixtures/asyncio_runs.py.txt");
const SUBPROCESS: &str = include_str!("fixtures/subprocess.py.txt");
const DRAINED_PIPE: &str = include_str!("fixtures/drained_pipe.py.txt");
const SUBPROCESS_EXEMPTIONS: &str = include_str!("fixtures/subprocess_exemptions.py.txt");
const FINALLY_AND_PRIMITIVES: &str = include_str!("fixtures/finally_and_primitives.py.txt");
const ALEMBIC: &str = include_str!("fixtures/alembic.py.txt");

#[test]
fn safe40_async_hygiene_cases() {
    case! { check_python_pitfalls, "app/service.py", Python, CARGO_CULT, [(3, W), (21, W), (31, W)], [(0, "async function 'bad_sync'")] };
    assert!(run(check_python_pitfalls, "tests/test_service.py", CARGO_CULT, Python).is_empty());
    case! { check_python_pitfalls, "app/worker.py", Python, ASYNCIO_RUNS, [(4, E), (5, W), (6, E)], [(0, "inside an async function"), (1, "library module"), (2, "get_running_loop")] };
    for path in ["app/cli/run.py", "migrations/env.py", "alembic/env.py"] {
        case! { check_python_pitfalls, path, Python, ASYNCIO_RUNS, [(4, E), (6, E)], [] };
    }
    case! { check_python_pitfalls, "tests/test_worker.py", Python, ASYNCIO_RUNS, [(4, E)], [] };
}

#[test]
fn safe40_runtime_footgun_cases() {
    case! { check_python_pitfalls, "src/ops.py", Python, SUBPROCESS, [(4, E), (7, W), (9, E), (11, E), (14, W)], [(1, "without check=True"), (2, "can deadlock")] };
    assert!(run(check_python_pitfalls, "src/ok.py", DRAINED_PIPE, Python).is_empty());
    assert!(run(check_python_pitfalls, "app/service.py", SUBPROCESS_EXEMPTIONS, Python).is_empty());
    case! { check_python_pitfalls, "app/service.py", Python, ALEMBIC, [(2, W), (5, W)], [] };
    let findings = run(check_python_pitfalls, "app/service.py", FINALLY_AND_PRIMITIVES, Python);
    let global: Vec<_> = findings
        .iter()
        .filter(|f| f.message.contains("module/class-level"))
        .collect();
    assert_eq!(global.len(), 5);
    assert!(global.iter().all(|finding| finding.severity == E));
    for (line, needle) in [
        (11, "'break' inside a finally"),
        (12, "'continue' inside a finally"),
        (16, "'return' inside a finally"),
    ] {
        assert!(
            findings
                .iter()
                .any(|finding| finding.line == line && finding.message.contains(needle))
        );
    }
    assert!(!findings.iter().any(|finding| finding.line == 15));
    assert!(
        run(check_python_pitfalls, "app/service.py", ALEMBIC, Python)
            .iter()
            .all(|f| f.message.contains("server_default="))
    );
}
