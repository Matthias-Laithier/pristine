use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::codec::{Protocol, encode_binary_batch_request, read_replies, run_binary_loop};
use super::{Fresh, LOST_FILE_REASON, UNSTARTABLE_WORKER_REASON, Worker, inspect, inspect_files_with, wait_for_exit};
use crate::engine::inspect::inspect_file_impl;
use crate::engine::plan::{FactNeeds, FilePlan};
use crate::reports::outcomes::Outcome;

fn sh_worker(script: &str, args: &[&str]) -> io::Result<Worker> {
    let mut cmd = Command::new("/bin/sh");
    cmd.args(["-c", script]).args(args);
    Worker::start(&mut cmd)
}

fn echo_worker() -> io::Result<Worker> {
    sh_worker(r#"while read -r _; do printf '[{"Skipped":"data"},null]\n'; done"#, &[])
}

fn sample_paths(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("file_{index}.py")).collect()
}

fn count_outcome(results: &[Fresh], target: Outcome) -> usize {
    results.iter().filter(|(_, o, _)| *o == target).count()
}

#[test]
fn crashed_worker_is_retired_without_losing_the_next_file() {
    let mut worker = Some(Worker::start(&mut Command::new("/usr/bin/false")).unwrap());
    assert!(matches!(
        inspect(&mut worker, "lost.py", &[], false).0,
        Outcome::Unchecked(_)
    ));
    assert!(worker.is_none());
    worker = Some(sh_worker(r#"read -r _ && echo '[{"Skipped":"data"},null]'"#, &[]).unwrap());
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
        (attempts.fetch_add(1, Ordering::Relaxed) < 4)
            .then(echo_worker)
            .unwrap_or_else(|| Err(io::Error::from_raw_os_error(24)))
    });
    assert_eq!(results.len(), 60);
    let seen: BTreeSet<String> = results.iter().map(|(p, _, _)| p.clone()).collect();
    assert_eq!(seen, paths.into_iter().collect::<BTreeSet<_>>());
    assert_eq!(count_outcome(&results, Outcome::Skipped("data".into())), 60);
}

#[test]
fn total_startup_failure_reports_every_path_unchecked() {
    let paths = sample_paths(5);
    let results = inspect_files_with(&paths, 3, &[], false, || Err(io::Error::from_raw_os_error(24)));
    assert_eq!(results.len(), 5);
    assert_eq!(
        count_outcome(&results, Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into())),
        5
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
    let seen: BTreeSet<String> = results.iter().map(|(p, _, _)| p.clone()).collect();
    assert_eq!(seen, paths.into_iter().collect::<BTreeSet<_>>());
    let crashed = count_outcome(&results, Outcome::Unchecked(LOST_FILE_REASON.into()));
    let skipped = count_outcome(&results, Outcome::Skipped("data".into()));
    let unstartable = count_outcome(&results, Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into()));
    assert!(crashed <= 1 && unstartable == 0 && crashed + skipped == 12);
}

#[test]
fn last_worker_crash_without_restart_drains_remaining_paths() {
    let paths = sample_paths(5);
    let attempts = AtomicUsize::new(0);
    let results = inspect_files_with(&paths, 1, &[], false, || {
        match attempts.fetch_add(1, Ordering::Relaxed) {
            0 => Worker::start(&mut Command::new("/usr/bin/false")),
            _ => Err(io::Error::from_raw_os_error(24)),
        }
    });
    assert_eq!(results.len(), 5);
    assert_eq!(count_outcome(&results, Outcome::Unchecked(LOST_FILE_REASON.into())), 1);
    assert_eq!(
        count_outcome(&results, Outcome::Unchecked(UNSTARTABLE_WORKER_REASON.into())),
        4
    );
}

#[test]
fn worker_stderr_is_suppressed_while_stdout_replies_succeed() {
    let script = r#"while read -r _; do printf 'noise\n' >&2; printf '[{"Skipped":"data"},null]\n'; done"#;
    let mut worker = Some(sh_worker(script, &[]).unwrap());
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
    let script = r#"while read -r _; do printf '[{"Skipped":"data"},null]\n'; done; printf 'clean' > "$1""#;
    let mut worker = Some(sh_worker(script, &["--", marker.to_str().unwrap()]).unwrap());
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
    let (exited, elapsed) = (wait_for_exit(&mut child, Duration::from_millis(50)), started.elapsed());
    let _ = child.kill();
    let _ = child.wait();
    assert!(!exited && elapsed < Duration::from_secs(1));
}

#[test]
fn binary_batch_round_trip_matches_individual_inspection() {
    let dir = std::env::temp_dir().join(format!("pristine-batch-rt-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let (py, md) = (dir.join("a.py"), dir.join("c.md"));
    fs::write(&py, "def f():\n    ...\n").unwrap();
    fs::write(&md, "# hi\n").unwrap();
    let paths = [py, md].map(|p| p.to_string_lossy().into_owned());
    let req = encode_binary_batch_request(&paths, Some((&[], false))).unwrap();
    let (mut out, mut buf) = (Vec::new(), Vec::new());
    run_binary_loop(&mut io::Cursor::new(req), &mut out).unwrap();
    let replies = read_replies(Protocol::Binary, true, &mut io::Cursor::new(out), &mut buf).unwrap();
    let expected: Vec<_> = paths
        .iter()
        .map(|p| inspect_file_impl(p, &mut FilePlan::default(), FactNeeds::all()))
        .collect();
    let _ = fs::remove_dir_all(&dir);
    assert_eq!(replies, expected);
}

#[test]
fn binary_batch_crash_retries_each_file_individually() {
    let paths = sample_paths(4);
    let (sender, receiver) = std::sync::mpsc::channel();
    let queue = super::WorkQueue {
        paths: &paths,
        single_prefix: 0,
        next: AtomicUsize::new(0),
        only: &[],
        edges: false,
        sender,
        start_worker: echo_worker,
    };
    queue.consume(Some(Worker::start_binary(&mut Command::new("/usr/bin/false")).unwrap()));
    drop(queue);
    let results: Vec<_> = receiver.into_iter().collect();
    assert_eq!(results.len(), 4);
    assert_eq!(count_outcome(&results, Outcome::Skipped("data".into())), 4);
}
