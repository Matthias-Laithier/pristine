use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::process::Command;
use std::sync::atomic::AtomicUsize;

use super::codec::{Protocol, encode_binary_batch_request, read_replies, run_binary_loop};
use super::queue::WorkQueue;
use super::worker::{Fresh, Worker};
use crate::engine::inspect::inspect_file_impl;
use crate::engine::plan::{FactNeeds, FilePlan};
use crate::reports::outcomes::Outcome;

fn sample_paths(count: usize) -> Vec<String> {
    (0..count).map(|index| format!("file_{index}.py")).collect()
}

fn echo_worker() -> io::Result<Worker> {
    let mut cmd = Command::new("/bin/sh");
    cmd.args([
        "-c",
        r#"while read -r _; do printf '[{"Skipped":"data"},null]\n'; done"#,
    ]);
    Worker::start(&mut cmd)
}

fn test_queue(paths: &[String]) -> WorkQueue<'_, fn() -> io::Result<Worker>> {
    WorkQueue {
        paths,
        single_prefix: 0,
        next: AtomicUsize::new(0),
        only: &[],
        edges: false,
        start_worker: echo_worker,
    }
}

fn assert_all_skipped(results: &[Fresh], paths: Vec<String>) {
    let seen: BTreeSet<String> = results.iter().map(|(p, _, _)| p.clone()).collect();
    assert_eq!(results.len(), paths.len());
    assert_eq!(seen, paths.into_iter().collect::<BTreeSet<_>>());
    assert_eq!(
        results
            .iter()
            .filter(|(_, o, _)| *o == Outcome::Skipped("data".into()))
            .count(),
        seen.len()
    );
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
    let results = test_queue(&paths).consume(Some(Worker::start_binary(&mut Command::new("/usr/bin/false")).unwrap()));
    assert_all_skipped(&results, paths);
}

#[test]
fn pipelined_batch_crash_retries_both_batches_without_losing_files() {
    let paths = sample_paths(128);
    let results = test_queue(&paths).consume(Some(
        Worker::start_binary(Command::new("/bin/sh").args(["-c", "sleep 0.05; exit 1"])).unwrap(),
    ));
    assert_all_skipped(&results, paths);
}
