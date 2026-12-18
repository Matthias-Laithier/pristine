use crate::project::commands::shell::wrappers::{is_wrapper, wrapper_child};
use crate::project::commands::shell::{SCRIPT_RUNNERS, program_name};

#[path = "expansion.rs"]
mod expansion;

pub use expansion::test_runner_calls;

const ENV_WRAPPERS: &[&str] = &["env", "cross-env"];
const CI_TRUTHY: &[&str] = &["true", "1"];
const TEST_RUNNERS: &[&str] = &["vitest", "jest"];
const EXEC_WRAPPERS: &[&str] = &["pnpx", "bunx"];
const EXEC_PACKAGE_OPTIONS: &[&str] = &["-p", "--package"];
const RUNNER_EXEC_SUBCOMMANDS: &[&str] = &["exec", "dlx", "x"];
const VITEST_SAFE: &str = "--run --run=true --watch=false --no-watch --version -v --help -h run list";
const VITEST_WATCH_ENABLE: &str = "--watch --watch=true --run=false";
const WATCH_DISABLE: &str = "--watch=false --no-watch";
const JEST_WATCH_FLAGS: &str = "--watch --watch=true";
const JEST_WATCH_ALL_FLAGS: &str = "--watchAll --watchAll=true";
const JEST_WATCH_ALL_DISABLE: &str = "--watchAll=false --no-watchAll";
pub const VITEST_HANG_MESSAGE: &str = "make check runs vitest without 'run', '--run', or CI=true/CI=1, which launches interactive watch mode and can hang automated runs";
pub const JEST_HANG_MESSAGE: &str = "make check runs jest in watch mode (--watch/--watchAll), which hangs automated runs; remove watch flags or pass --watchAll=false";
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct TestRunnerCall {
    pub name: String,
    pub arguments: Vec<String>,
    pub ci_enabled: bool,
}
fn contains_word(words: &str, word: &str) -> bool {
    words.split_whitespace().any(|candidate| candidate == word)
}
fn strip_env_prefix(words: &[String]) -> (bool, &[String]) {
    let mut prefix_ci = false;
    let mut index = 0;
    while let Some(word) = words.get(index) {
        let wrapper = ENV_WRAPPERS.contains(&program_name(word));
        match (wrapper, environment_assignment(word)) {
            (true, _) => index += 1,
            (false, Some(("CI", value))) => {
                prefix_ci = CI_TRUTHY.contains(&value);
                index += 1;
            }
            (false, Some(_)) => index += 1,
            (false, None) => break,
        }
    }
    (prefix_ci, &words[index..])
}
fn unwrap_test_runner(words: &[String]) -> Option<(String, Vec<String>)> {
    let name = program_name(words.first()?);
    if TEST_RUNNERS.contains(&name) {
        return Some((name.to_string(), words[1..].to_vec()));
    }
    if is_wrapper(name) {
        return wrapped_runner(name, &words[1..]);
    }
    if EXEC_WRAPPERS.contains(&name) {
        return unwrap_exec(&words[1..]);
    }
    if SCRIPT_RUNNERS.contains(&name) {
        return unwrap_script_runner_exec(&words[1..]);
    }
    None
}
fn environment_assignment(word: &str) -> Option<(&str, &str)> {
    let (name, value) = word.split_once('=')?;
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
fn wrapped_runner(name: &str, arguments: &[String]) -> Option<(String, Vec<String>)> {
    let child = wrapper_child(name, arguments)?;
    let target = program_name(child.first()?);
    TEST_RUNNERS
        .contains(&target)
        .then(|| (target.to_string(), child[1..].to_vec()))
}
fn test_runner_call(program: &str, arguments: &[String]) -> Option<(String, Vec<String>)> {
    let name = program_name(program);
    TEST_RUNNERS
        .contains(&name)
        .then(|| (name.to_string(), arguments.to_vec()))
}
fn unwrap_exec(arguments: &[String]) -> Option<(String, Vec<String>)> {
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        if EXEC_PACKAGE_OPTIONS.contains(&argument.as_str()) {
            index += 2;
            continue;
        }
        if !argument.starts_with('-') {
            return test_runner_call(argument, arguments.get(index + 1..).unwrap_or_default());
        }
        index += 1;
    }
    None
}
fn unwrap_script_runner_exec(arguments: &[String]) -> Option<(String, Vec<String>)> {
    let mut index = 0;
    while let Some(argument) = arguments.get(index) {
        if !argument.starts_with('-') || argument == "--" {
            break;
        }
        index += 1;
    }
    if is_exec_subcommand(arguments.get(index)) {
        index += 1;
    }
    if arguments.get(index).is_some_and(|argument| argument == "--") {
        index += 1;
    }
    let child = arguments.get(index)?;
    test_runner_call(child, arguments.get(index + 1..).unwrap_or_default())
}
fn is_exec_subcommand(argument: Option<&String>) -> bool {
    argument.is_some_and(|argument| RUNNER_EXEC_SUBCOMMANDS.contains(&argument.as_str()))
}
pub fn hanging_reason(call: &TestRunnerCall) -> Option<&'static str> {
    if call.name != "vitest" {
        return jest_reason(call);
    }
    if last_flag_state(&call.arguments, VITEST_WATCH_ENABLE, WATCH_DISABLE) == Some(true) {
        return Some(VITEST_HANG_MESSAGE);
    }
    let safe = call.ci_enabled
        || call
            .arguments
            .iter()
            .any(|argument| contains_word(VITEST_SAFE, argument));
    if safe { None } else { Some(VITEST_HANG_MESSAGE) }
}
fn jest_reason(call: &TestRunnerCall) -> Option<&'static str> {
    let watch = last_flag_state(&call.arguments, JEST_WATCH_FLAGS, WATCH_DISABLE) == Some(true);
    let watch_all = last_flag_state(&call.arguments, JEST_WATCH_ALL_FLAGS, JEST_WATCH_ALL_DISABLE) == Some(true);
    if watch || watch_all {
        return Some(JEST_HANG_MESSAGE);
    }
    None
}
fn last_flag_state(arguments: &[String], enable: &str, disable: &str) -> Option<bool> {
    let mut state = None;
    for argument in arguments {
        if contains_word(enable, argument) {
            state = Some(true);
        } else if contains_word(disable, argument) {
            state = Some(false);
        }
    }
    state
}
