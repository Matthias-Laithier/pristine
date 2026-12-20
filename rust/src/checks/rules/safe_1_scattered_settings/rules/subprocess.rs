use crate::checks::boundaries::data_flow::common::mentions as contains_any_ascii_case_insensitive;
use regex::Regex;
use std::sync::LazyLock;

pub const PY_SUBPROCESS_PREFIXES: &[&str] = &[
    "subprocess.",
    "asyncio.create_subprocess_",
    "anyio.open_process",
    "os.exec",
    "os.spawn",
    "os.posix_spawn",
    "pty.",
];
pub const SCRIPT_SUBPROCESS_MODULES: &[&str] = &[
    "child_process",
    "node:child_process",
    "worker_threads",
    "node:worker_threads",
    "execa",
    "cross-spawn",
];
pub const SCRIPT_RUNTIME_SUBPROCESSES: &[&str] = &["Deno.Command", "electron.launch"];
const COMMAND_RUNNER_TAILS: &[&str] = &["run", "run_checked", "run_inherited", "sh", "execute"];
static CAMEL_SPLIT_RE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"([a-z0-9])([A-Z])").ok());
static SUBPROCESS_NAME_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?:^|_)(?:popen|spawn\w*|execve\w*|exec_file\w*|exec_sync|exec_async|exec_cmd|exec_command|exec_shell|exec_tool|execa|fork|subprocess|stdio_server_parameters|run_cmd|run_command|run_subprocess|run_process|run_shell|run_tool)(?:_|$)",
    )
    .ok()
});

fn snake_case(tail: &str) -> String {
    CAMEL_SPLIT_RE.as_ref().map_or_else(
        || tail.to_lowercase(),
        |pattern| pattern.replace_all(tail, "${1}_${2}").to_lowercase(),
    )
}

fn qualified_is_subprocess(qualified: &str) -> bool {
    PY_SUBPROCESS_PREFIXES
        .iter()
        .any(|prefix| qualified.starts_with(prefix))
        || SCRIPT_SUBPROCESS_MODULES.contains(&qualified.split('/').next().unwrap_or_default())
}

fn matches_subprocess_name(snake: &str) -> bool {
    matches!(snake, "exec" | "execfile" | "execsync" | "execfilesync")
        || SUBPROCESS_NAME_RE
            .as_ref()
            .is_some_and(|pattern| pattern.is_match(snake))
}

pub fn is_subprocess_callee(callee: &str, qualified: Option<&str>) -> bool {
    if SCRIPT_RUNTIME_SUBPROCESSES.contains(&callee) {
        return true;
    }
    if let Some(qualified) = qualified
        && qualified_is_subprocess(qualified)
    {
        return true;
    }
    let tail = callee.rsplit('.').next().unwrap_or_default();
    if !contains_any_ascii_case_insensitive(tail, &["popen", "spawn", "exec", "fork", "subprocess", "stdio", "run"]) {
        return false;
    }
    matches_subprocess_name(&snake_case(tail))
}

pub fn is_command_runner_callee(callee: &str) -> bool {
    let tail = callee.rsplit('.').next().unwrap_or_default().trim_start_matches('_');
    if !contains_any_ascii_case_insensitive(tail, &["run", "sh", "execute"]) {
        return false;
    }
    COMMAND_RUNNER_TAILS.contains(&snake_case(tail).as_str())
}
