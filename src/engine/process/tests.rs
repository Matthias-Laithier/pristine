use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::{LOST_FILE_REASON, UNSTARTABLE_WORKER_REASON, Worker, inspect, inspect_files_with, wait_for_exit};
use crate::reports::outcomes::Outcome;

fn echo_worker() -> io::Result<Worker> {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        r#"while read -r _; do printf '[{"Skipped":"data"},null]\n'; done"#,
    ]);
    Worker::start(&mut command)
}

fn sample_paths(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("file_{index}.py")).collect()
}

#[test]
fn crashed_worker_is_retired_without_losing_the_next_file() {
    let mut worker = Some(Worker::start(&mut Command::new("/usr/bin/false")).unwrap());
    assert!(matches!(
        inspect(&mut worker, "lost.py", &[], false).0,
        Outcome::Unchecked(_)
    ));
    assert!(worker.is_none());
    let mut reply = Command::new("/bin/sh");
    reply.args(["-c", r#"read -r request && echo '[{"Skipped":"data"},null]'"#]);
    worker = Some(Worker::start(&mut reply).unwrap());
    assert_eq!(
        inspect(&mut worker, "next.txt", &[], false).0,
        Outcome::Skipped("data".into())
    );
}

#[test]
fn blocked_worker_is_reaped_after_deadline() {
    let mut worker = Worker::start(Command::new("/bin/sleep").arg("30")).unwrap();
    assert!(
        worker
            .request("slow.ts", &[], false, Duration::from_millis(50))
            .is_err()
    );
    assert!(worker.child.try_wait().unwrap().is_none());
    drop(worker);
}

#[test]
fn startup_fd_exhaustion_preserves_healthy_workers_and_all_paths() {
    let paths = sample_paths(60);
    let attempts = AtomicUsize::new(0);
    let results = inspect_files_with(&paths, 30, &[], false, || {
        if attempts.fetch_add(1, Ordering::Relaxed) < 4 {
            echo_worker()
        } else {
            Err(io::Error::from_raw_os_error(24))
        }
    });
    assert_eq!(results.len(), 60);
    let seen: BTreeSet<String> = results.iter().map(|(path, _, _)| path.clone()).collect();
    let expected: BTreeSet<String> = paths.into_iter().collect();
    assert_eq!(seen, expected);
    assert!(
        results
            .iter()
            .all(|(_, outcome, _)| *outcome == Outcome::Skipped("data".into()))
    );
}

#[test]
fn total_startup_failure_reports_every_path_unchecked() {
    let paths = sample_paths(5);
    let results = inspect_files_with(&paths, 3, &[], false, || Err(io::Error::from_raw_os_error(24)));
    assert_eq!(results.len(), 5);
    assert!(
        results
            .iter()
            .all(|(_, outcome, _)| *outcome == Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()))
    );
}

#[test]
fn crashed_worker_without_restart_does_not_starve_healthy_workers() {
    let paths = sample_paths(12);
    let attempts = AtomicUsize::new(0);
    let results = inspect_files_with(&paths, 2, &[], false, || {
        match attempts.fetch_add(1, Ordering::Relaxed) {
            0 => Worker::start(&mut Command::new("/usr/bin/false")),
            1 => echo_worker(),
            _ => Err(io::Error::from_raw_os_error(24)),
        }
    });
    assert_eq!(results.len(), 12);
    let seen: BTreeSet<String> = results.iter().map(|(path, _, _)| path.clone()).collect();
    let expected: BTreeSet<String> = paths.into_iter().collect();
    assert_eq!(seen, expected);
    let crashed = results
        .iter()
        .filter(|(_, outcome, _)| *outcome == Outcome::Unchecked(LOST_FILE_REASON.into()))
        .count();
    let skipped = results
        .iter()
        .filter(|(_, outcome, _)| *outcome == Outcome::Skipped("data".into()))
        .count();
    let unstartable = results
        .iter()
        .filter(|(_, outcome, _)| *outcome == Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()))
        .count();
    assert!(crashed <= 1);
    assert_eq!(unstartable, 0);
    assert_eq!(crashed + skipped, 12);
}

#[test]
fn last_worker_crash_without_restart_drains_remaining_paths() {
    let paths = sample_paths(5);
    let attempts = AtomicUsize::new(0);
    let results = inspect_files_with(&paths, 1, &[], false, || {
        if attempts.fetch_add(1, Ordering::Relaxed) == 0 {
            Worker::start(&mut Command::new("/usr/bin/false"))
        } else {
            Err(io::Error::from_raw_os_error(24))
        }
    });
    assert_eq!(results.len(), 5);
    let crashed = results
        .iter()
        .filter(|(_, outcome, _)| *outcome == Outcome::Unchecked(LOST_FILE_REASON.into()))
        .count();
    let unstartable = results
        .iter()
        .filter(|(_, outcome, _)| *outcome == Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()))
        .count();
    assert_eq!(crashed, 1);
    assert_eq!(unstartable, 4);
}

#[test]
fn worker_stderr_is_suppressed_while_stdout_replies_succeed() {
    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        r#"while read -r _; do printf 'noise\n' >&2; printf '[{"Skipped":"data"},null]\n'; done"#,
    ]);
    let mut worker = Some(Worker::start(&mut command).unwrap());
    assert_eq!(
        inspect(&mut worker, "noisy.py", &[], false).0,
        Outcome::Skipped("data".into())
    );
}

#[test]
fn healthy_worker_exits_cleanly_on_eof_during_shutdown() {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    let marker = std::env::temp_dir().join(format!("pristine-worker-eof-{}-{id}", std::process::id()));
    let _ = fs::remove_file(&marker);

    let mut command = Command::new("/bin/sh");
    command.args([
        "-c",
        r#"while read -r _; do printf '[{"Skipped":"data"},null]\n'; done; printf 'clean' > "$1""#,
        "--",
        marker.to_str().unwrap(),
    ]);
    let mut worker = Some(Worker::start(&mut command).unwrap());
    assert_eq!(
        inspect(&mut worker, "ok.py", &[], false).0,
        Outcome::Skipped("data".into())
    );
    drop(worker);

    let recorded = fs::read_to_string(&marker).unwrap_or_default();
    let _ = fs::remove_file(&marker);
    assert_eq!(recorded, "clean");
}

#[test]
fn wait_for_exit_is_bounded_for_unresponsive_worker() {
    let mut child = Command::new("/bin/sleep").arg("30").spawn().unwrap();
    let started = Instant::now();
    let exited = wait_for_exit(&mut child, Duration::from_millis(50));
    let elapsed = started.elapsed();
    let _ = child.kill();
    let _ = child.wait();
    assert!(!exited);
    assert!(elapsed < Duration::from_secs(1));
}
