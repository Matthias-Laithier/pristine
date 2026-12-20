#[cfg(unix)]
use std::os::unix::process::{CommandExt, ExitStatusExt};
#[cfg(unix)]
use std::process::{Child, Command, Stdio};
#[cfg(unix)]
use std::thread;
#[cfg(unix)]
use std::time::{Duration, Instant};

#[cfg(unix)]
use rustix::io::Errno;
#[cfg(unix)]
use rustix::process::{Pid, Signal, kill_process, test_kill_process};

#[cfg(unix)]
use crate::services::native_tools::processes::{
    GroupSignalError, group_absent, kill_group, observe_exit, probe_group, run_process,
};
#[cfg(unix)]
use crate::services::test_support::TestDirectory;

#[cfg(unix)]
fn spawn_group_child(script: &str) -> Child {
    let mut command = Command::new("/bin/sh");
    command
        .args(["-c", script])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0);
    command.spawn().expect("synthetic child should start")
}

#[cfg(unix)]
fn process_disappeared(pid: Pid) -> bool {
    let deadline = Instant::now() + Duration::from_secs(2);
    loop {
        if matches!(test_kill_process(pid), Err(Errno::SRCH)) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::yield_now();
    }
}

#[cfg(unix)]
#[test]
fn signal_group_kills_active_child_process_group() {
    let mut child = spawn_group_child("exec sleep 30");
    let pid = child.id();
    assert_eq!(probe_group(pid), Ok(()));
    assert_eq!(kill_group(pid), Ok(()));
    let status = child.wait().expect("killed child should be reapable");
    assert_eq!(status.signal(), Some(9));
    assert!(group_absent(pid));
    assert_eq!(probe_group(pid), Err(GroupSignalError::Absent));
}

#[cfg(unix)]
#[test]
fn signal_group_reports_absent_after_own_child_is_reaped() {
    let mut child = spawn_group_child("exit 0");
    let pid = child.id();
    let status = child.wait().expect("exited child should be reapable");
    assert!(status.success());
    assert_eq!(probe_group(pid), Err(GroupSignalError::Absent));
    assert!(group_absent(pid));
    assert_eq!(kill_group(pid), Err(GroupSignalError::Absent));
}

#[cfg(unix)]
#[test]
fn signal_group_rejects_invalid_and_init_process_group_ids() {
    for invalid in [0, 1, u32::MAX] {
        assert_eq!(kill_group(invalid), Err(GroupSignalError::Failed));
        assert_eq!(probe_group(invalid), Err(GroupSignalError::Failed));
        assert!(!group_absent(invalid));
    }
}

#[cfg(unix)]
#[test]
fn observe_exit_keeps_child_unreaped_until_explicit_reap() {
    let mut child = spawn_group_child("exit 7");
    let pid = child.id();
    assert_eq!(observe_exit(pid, Instant::now() + Duration::from_secs(5)), Ok(()));
    let status = child
        .try_wait()
        .expect("child should still be waitable after non-reaping observe_exit")
        .expect("exited child status should be ready");
    assert_eq!(status.code(), Some(7));
}

#[cfg(unix)]
#[test]
fn successful_parent_cleans_up_detached_grandchild_in_process_group() {
    let directory = TestDirectory::new("pristine-native-tools-process-test");
    let script = "sleep 30 </dev/null >/dev/null 2>&1 & printf '%s\\n' \"$!\"";
    let result = run_process(&["/bin/sh", "-c", script], directory.path(), 5.0, 1024);
    assert_eq!(result.problem, None);
    assert_eq!(result.returncode, Some(0));
    let raw_pid: i32 = std::str::from_utf8(&result.stdout)
        .expect("grandchild pid should be utf8")
        .trim()
        .parse()
        .expect("grandchild pid should be an integer");
    let grandchild = Pid::from_raw(raw_pid).expect("grandchild pid should be positive");
    let gone = process_disappeared(grandchild);
    if !gone {
        let _ = kill_process(grandchild, Signal::KILL);
    }
    assert!(gone, "detached grandchild in process group should have been killed");
}

#[cfg(unix)]
#[test]
fn process_closes_pipes_early_then_times_out_and_is_cleaned_up() {
    let directory = TestDirectory::new("pristine-native-tools-process-test");
    let started = Instant::now();
    let result = run_process(
        &["/bin/sh", "-c", "exec >/dev/null 2>&1; exec sleep 30"],
        directory.path(),
        0.05,
        1024,
    );
    assert_eq!(result.problem.as_deref(), Some("native tool timed out"));
    assert_eq!(result.returncode, Some(-9));
    assert!(started.elapsed() < Duration::from_secs(3));
}
