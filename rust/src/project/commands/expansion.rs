use std::collections::{BTreeMap, VecDeque};

use rustc_hash::FxHashSet;

use crate::project::commands::runners::{TestRunnerCall, strip_env_prefix, unwrap_test_runner};
use crate::project::commands::shell::{SCRIPT_RUNNERS, command_segments, invoked_script, program_name};

const FORWARDING_RUNNERS: &[&str] = &["pnpm", "yarn", "bun"];
pub fn test_runner_calls(commands: &[String], scripts: &BTreeMap<String, String>) -> Vec<TestRunnerCall> {
    let mut calls = Vec::new();
    if !mentions_test_runner(commands, scripts) {
        return calls;
    }
    let mut expansion = Expansion {
        scripts,
        visited: FxHashSet::default(),
        pending: commands
            .iter()
            .map(|command| (command.clone(), false, Vec::new()))
            .collect(),
    };
    expansion.run(&mut calls);
    calls
}
struct Expansion<'a> {
    scripts: &'a BTreeMap<String, String>,
    visited: FxHashSet<(String, bool, Vec<String>)>,
    pending: VecDeque<(String, bool, Vec<String>)>,
}
impl Expansion<'_> {
    fn run(&mut self, calls: &mut Vec<TestRunnerCall>) {
        while let Some((command, ci_enabled, extra_args)) = self.pending.pop_front() {
            self.visit(&command, ci_enabled, &extra_args, calls);
        }
    }
    fn visit(&mut self, command: &str, ci_enabled: bool, extra_args: &[String], calls: &mut Vec<TestRunnerCall>) {
        let scripts = self.scripts;
        let fresh: Vec<(String, bool, Vec<String>)> = expand_command(command, scripts, ci_enabled, extra_args, calls)
            .into_iter()
            .filter(|item| !self.visited.contains(item))
            .collect();
        for item in &fresh {
            self.visited.insert(item.clone());
        }
        for (name, ci, arguments) in fresh {
            if let Some(body) = scripts.get(&name) {
                self.pending.push_back((body.clone(), ci, arguments));
            }
        }
    }
}
fn mentions_test_runner(commands: &[String], scripts: &BTreeMap<String, String>) -> bool {
    commands
        .iter()
        .chain(scripts.values())
        .any(|text| text.contains("vitest") || text.contains("jest"))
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
        let extra = if index == last { extra_args } else { &[] };
        let (prefix_ci, stripped) = strip_env_prefix(segment);
        let ci_enabled = ci_enabled || prefix_ci;
        if let Some((script, forwarded)) = script_step(stripped, scripts) {
            queued.push((script, ci_enabled, forwarded_with(forwarded, extra)));
            continue;
        }
        if let Some((name, arguments)) = unwrap_test_runner(stripped) {
            let arguments = forwarded_with(arguments, extra);
            calls.push(TestRunnerCall {
                name,
                arguments,
                ci_enabled,
            });
        }
    }
    queued
}
fn forwarded_with(mut arguments: Vec<String>, extra: &[String]) -> Vec<String> {
    arguments.extend(extra.iter().cloned());
    arguments
}
fn script_step(stripped: &[String], scripts: &BTreeMap<String, String>) -> Option<(String, Vec<String>)> {
    let (runner, arguments) = stripped.split_first()?;
    let runner = program_name(runner);
    if !SCRIPT_RUNNERS.contains(&runner) {
        return None;
    }
    let script = invoked_script(runner, arguments)?;
    if !scripts.contains_key(&script) {
        return None;
    }
    Some((script.clone(), forwarded_script_args(runner, arguments, &script)))
}
fn forwarded_script_args(runner: &str, arguments: &[String], script: &str) -> Vec<String> {
    if let Some(index) = arguments.iter().position(|argument| argument == "--") {
        return arguments[index + 1..].to_vec();
    }
    if !FORWARDING_RUNNERS.contains(&runner) {
        return Vec::new();
    }
    let Some(index) = arguments.iter().position(|argument| argument == script) else {
        return Vec::new();
    };
    arguments[index + 1..].to_vec()
}
