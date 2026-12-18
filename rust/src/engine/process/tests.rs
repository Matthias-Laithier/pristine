use std::process::Command;
use std::time::Duration;

use super::{Worker, inspect};
use crate::reports::outcomes::Outcome;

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
