//! Interactive test runner detection inside the fast gate.

use std::collections::{BTreeMap, VecDeque};

use rustc_hash::FxHashSet;

use crate::project::commands::shell::{SCRIPT_RUNNERS, command_segments, invoked_script, program_name};
use crate::project::commands::wrappers::{is_wrapper, wrapper_child};

const ENV_WRAPPERS: &[&str] = &["env", "cross-env"];
const CI_TRUTHY: &[&str] = &["true", "1"];
const TEST_RUNNERS: &[&str] = &["vitest", "jest"];
const EXEC_WRAPPERS: &[&str] = &["pnpx", "bunx"];
const EXEC_PACKAGE_OPTIONS: &[&str] = &["-p", "--package"];
const RUNNER_EXEC_SUBCOMMANDS: &[&str] = &["exec", "dlx", "x"];
const FORWARDING_RUNNERS: &[&str] = &["pnpm", "yarn", "bun"];
const VITEST_SAFE: &[&str] = &[
    "--run",
    "--run=true",
    "--watch=false",
    "--no-watch",
    "--version",
    "-v",
    "--help",
    "-h",
    "run",
    "list",
];
const VITEST_WATCH_ENABLE: &[&str] = &["--watch", "--watch=true", "--run=false"];
const WATCH_DISABLE: &[&str] = &["--watch=false", "--no-watch"];
const JEST_WATCH_FLAGS: &[&str] = &["--watch", "--watch=true"];
const JEST_WATCH_ALL_FLAGS: &[&str] = &["--watchAll", "--watchAll=true"];
const JEST_WATCH_ALL_DISABLE: &[&str] = &["--watchAll=false", "--no-watchAll"];

pub const VITEST_HANG_MESSAGE: &str = "make check runs vitest without 'run', '--run', or CI=true/CI=1, which launches interactive watch mode and can hang automated runs";
pub const JEST_HANG_MESSAGE: &str = "make check runs jest in watch mode (--watch/--watchAll), which hangs automated runs; remove watch flags or pass --watchAll=false";

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TestRunnerCall {
    pub name: String,
    pub arguments: Vec<String>,
    pub ci_enabled: bool,
}

fn strip_env_prefix(words: &[String]) -> (bool, &[String]) {
    let mut prefix_ci = false;
    let mut index = 0;
    while index < words.len() {
        let word = &words[index];
        if ENV_WRAPPERS.contains(&program_name(word)) {
            index += 1;
        } else if let Some((name, value)) = environment_assignment(word) {
            if name == "CI" {
                prefix_ci = CI_TRUTHY.contains(&value);
            }
            index += 1;
        } else {
            break;
        }
    }
    (prefix_ci, &words[index..])
}

fn environment_assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
    if name.is_empty() {
        return None;
    }
    let mut characters = name.chars();
    let first = characters.next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return None;
    }
    if !characters.all(|character| character.is_ascii_alphanumeric() || character == '_') {
        return None;
    }
    Some((name, value))
}

fn unwrap_exec(arguments: &[String]) -> Option<(String, Vec<String>)> {
    let mut index = 0;
    while index < arguments.len() {
        let argument = &arguments[index];
        if EXEC_PACKAGE_OPTIONS.contains(&argument.as_str()) {
            index += 2;
        } else if argument.starts_with('-') {
            index += 1;
        } else {
            let child = program_name(argument);
            return if TEST_RUNNERS.contains(&child) {
                Some((child.to_string(), arguments[index + 1..].to_vec()))
            } else {
                None
            };
        }
    }
    None
}

fn unwrap_script_runner_exec(arguments: &[String]) -> Option<(String, Vec<String>)> {
    let mut index = 0;
    while index < arguments.len() && arguments[index].starts_with('-') && arguments[index] != "--" {
        index += 1;
    }
    if index < arguments.len() && RUNNER_EXEC_SUBCOMMANDS.contains(&arguments[index].as_str()) {
        index += 1;
    }
    if index < arguments.len() && arguments[index] == "--" {
        index += 1;
    }
    if index >= arguments.len() {
        return None;
    }
    let child = program_name(&arguments[index]);
    if TEST_RUNNERS.contains(&child) {
        Some((child.to_string(), arguments[index + 1..].to_vec()))
    } else {
        None
    }
}

fn unwrap_test_runner(words: &[String]) -> Option<(String, Vec<String>)> {
    let first = words.first()?;
    let name = program_name(first);
    if TEST_RUNNERS.contains(&name) {
        return Some((name.to_string(), words[1..].to_vec()));
    }
    if is_wrapper(name) {
        let child = wrapper_child(name, &words[1..])?;
        let child_first = child.first()?;
        let target = program_name(child_first);
        if TEST_RUNNERS.contains(&target) {
            return Some((target.to_string(), child[1..].to_vec()));
        }
        return None;
    }
    if EXEC_WRAPPERS.contains(&name) {
        return unwrap_exec(&words[1..]);
    }
    let script_runner = SCRIPT_RUNNERS.contains(&name);
    if script_runner {
        unwrap_script_runner_exec(&words[1..])
    } else {
        None
    }
}

fn forwarded_script_args(runner: &str, arguments: &[String], script: &str) -> Vec<String> {
    if let Some(index) = arguments.iter().position(|argument| argument == "--") {
        return arguments[index + 1..].to_vec();
    }
    if FORWARDING_RUNNERS.contains(&runner) {
        if let Some(index) = arguments.iter().position(|argument| argument == script) {
            return arguments[index + 1..].to_vec();
        }
    }
    Vec::new()
}

fn script_step(stripped: &[String], scripts: &BTreeMap<String, String>) -> Option<(String, Vec<String>)> {
    if stripped.is_empty() || scripts.is_empty() {
        return None;
    }
    let runner = program_name(&stripped[0]);
    if !SCRIPT_RUNNERS.contains(&runner) {
        return None;
    }
    let arguments = &stripped[1..];
    let script = invoked_script(runner, arguments)?;
    if !scripts.contains_key(&script) {
        return None;
    }
    Some((script.clone(), forwarded_script_args(runner, arguments, &script)))
}

fn expand_command(
    command: &str,
    scripts: &BTreeMap<String, String>,
    ci_enabled: bool,
    extra_args: &[String],
    calls: &mut Vec<TestRunnerCall>,
) -> Vec<(String, bool, Vec<String>)> {
    let mut queued: Vec<(String, bool, Vec<String>)> = Vec::new();
    let segments = command_segments(command);
    let last = segments.len().saturating_sub(1);
    for (index, segment) in segments.iter().enumerate() {
        let (prefix_ci, stripped) = strip_env_prefix(segment);
        let segment_ci = ci_enabled || prefix_ci;
        let segment_extra = if index == last { extra_args } else { &[] };
        if let Some((script, forwarded)) = script_step(stripped, scripts) {
            let mut arguments = forwarded;
            arguments.extend(segment_extra.iter().cloned());
            queued.push((script, segment_ci, arguments));
        } else if let Some((name, arguments)) = unwrap_test_runner(stripped) {
            let mut arguments = arguments;
            arguments.extend(segment_extra.iter().cloned());
            calls.push(TestRunnerCall {
                name,
                arguments,
                ci_enabled: segment_ci,
            });
        }
    }
    queued
}

/// Every test runner invocation reachable from the gate commands and scripts.
pub fn test_runner_calls(commands: &[String], scripts: &BTreeMap<String, String>) -> Vec<TestRunnerCall> {
    let mentions = commands
        .iter()
        .chain(scripts.values())
        .any(|text| text.contains("vitest") || text.contains("jest"));
    if !mentions {
        return Vec::new();
    }
    let mut calls: Vec<TestRunnerCall> = Vec::new();
    let mut visited: FxHashSet<(String, bool, Vec<String>)> = FxHashSet::default();
    let mut pending: VecDeque<(String, bool, Vec<String>)> = commands
        .iter()
        .map(|command| (command.clone(), false, Vec::new()))
        .collect();
    while let Some((command, ci_enabled, extra_args)) = pending.pop_front() {
        let fresh: Vec<(String, bool, Vec<String>)> =
            expand_command(&command, scripts, ci_enabled, &extra_args, &mut calls)
                .into_iter()
                .filter(|item| !visited.contains(item))
                .collect();
        for item in &fresh {
            visited.insert(item.clone());
        }
        for (name, ci, arguments) in fresh {
            if let Some(body) = scripts.get(&name) {
                pending.push_back((body.clone(), ci, arguments));
            }
        }
    }
    calls
}

fn last_flag_state(arguments: &[String], enable: &[&str], disable: &[&str]) -> Option<bool> {
    let mut state = None;
    for argument in arguments {
        if enable.contains(&argument.as_str()) {
            state = Some(true);
        } else if disable.contains(&argument.as_str()) {
            state = Some(false);
        }
    }
    state
}

/// Reason a test runner call would hang an automated gate, when it would.
pub fn hanging_reason(call: &TestRunnerCall) -> Option<&'static str> {
    if call.name == "vitest" {
        if last_flag_state(&call.arguments, VITEST_WATCH_ENABLE, WATCH_DISABLE) == Some(true) {
            return Some(VITEST_HANG_MESSAGE);
        }
        let safe = call.ci_enabled
            || call
                .arguments
                .iter()
                .any(|argument| VITEST_SAFE.contains(&argument.as_str()));
        return if safe { None } else { Some(VITEST_HANG_MESSAGE) };
    }
    let watch = last_flag_state(&call.arguments, JEST_WATCH_FLAGS, WATCH_DISABLE) == Some(true);
    let watch_all = last_flag_state(&call.arguments, JEST_WATCH_ALL_FLAGS, JEST_WATCH_ALL_DISABLE) == Some(true);
    if watch || watch_all {
        Some(JEST_HANG_MESSAGE)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scripts() -> BTreeMap<String, String> {
        BTreeMap::from([
            ("test".to_string(), "vitest".to_string()),
            ("check".to_string(), "vitest && eslint .".to_string()),
            ("watch".to_string(), "jest --watchAll".to_string()),
        ])
    }

    #[test]
    fn bare_vitest_hangs() {
        for command in ["vitest", "npx vitest", "pnpm exec vitest", "yarn vitest"] {
            let calls = test_runner_calls(&[command.to_string()], &BTreeMap::new());
            assert_eq!(calls.len(), 1, "{command}");
            assert!(hanging_reason(&calls[0]).is_some(), "{command}");
        }
    }

    #[test]
    fn non_interactive_vitest_passes() {
        for command in [
            "vitest run",
            "npx vitest --run",
            "CI=true vitest",
            "cross-env CI=true vitest",
        ] {
            let calls = test_runner_calls(&[command.to_string()], &BTreeMap::new());
            assert!(calls.iter().all(|call| hanging_reason(call).is_none()), "{command}");
        }
    }

    #[test]
    fn script_forwarded_arguments_are_honoured() {
        let calls = test_runner_calls(&["npm test -- --run".to_string()], &scripts());
        assert!(calls.iter().all(|call| hanging_reason(call).is_none()));
        let calls = test_runner_calls(&["npm run check -- --run".to_string()], &scripts());
        assert!(calls.iter().any(|call| hanging_reason(call).is_some()));
    }

    #[test]
    fn jest_watch_flags_are_detected() {
        for command in ["jest --watch", "jest --watchAll", "npx jest --watchAll=true"] {
            let calls = test_runner_calls(&[command.to_string()], &BTreeMap::new());
            assert!(calls.iter().any(|call| hanging_reason(call).is_some()), "{command}");
        }
        let calls = test_runner_calls(&["jest --watch --watchAll=false".to_string()], &BTreeMap::new());
        assert_eq!(hanging_reason(&calls[0]), Some(JEST_HANG_MESSAGE));
        let calls = test_runner_calls(&["jest --watchAll --watchAll=false".to_string()], &BTreeMap::new());
        assert_eq!(hanging_reason(&calls[0]), None);
    }
}
