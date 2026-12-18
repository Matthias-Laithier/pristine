use std::collections::BTreeMap;

use rustc_hash::FxHashSet;

use super::calls::program_calls;

const RUN_COMMANDS: &[&str] = &["run", "run-script"];
const DIRECT_SCRIPT_RUNNERS: &[&str] = &["pnpm", "yarn"];
const MAKE_PROGRAMS: &[&str] = &["make", "gmake"];
const MAKE_REDIRECTING_OPTIONS: &[&str] = &["-C", "--directory", "-f", "--file", "--makefile"];
const OTHER_PACKAGE_OPTIONS: &str = "--prefix -C --dir --cwd --filter -F -w --workspace -r --recursive";
pub const SCRIPT_RUNNERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
pub fn positionals(arguments: &[String]) -> Vec<String> {
    arguments
        .iter()
        .filter(|argument| !argument.starts_with('-'))
        .cloned()
        .collect()
}
pub fn invoked_script(runner: &str, arguments: &[String]) -> Option<String> {
    let words = positionals(arguments);
    if words.is_empty() || starts_with_any_in(arguments, OTHER_PACKAGE_OPTIONS) {
        return None;
    }
    if RUN_COMMANDS.contains(&words[0].as_str()) {
        return words.get(1).cloned();
    }
    if DIRECT_SCRIPT_RUNNERS.contains(&runner) {
        return Some(words[0].clone());
    }
    if runner == "npm" {
        return match words[0].as_str() {
            "test" | "t" => Some("test".to_string()),
            "start" => Some("start".to_string()),
            _ => None,
        };
    }
    None
}
pub fn invoked_make_targets(command: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for (_, arguments) in program_calls(command, MAKE_PROGRAMS) {
        if redirects_make(&arguments) {
            continue;
        }
        targets.extend(
            positionals(&arguments)
                .into_iter()
                .filter(|argument| !argument.contains('=')),
        );
    }
    targets
}
pub fn with_package_scripts(
    commands: impl IntoIterator<Item = String>,
    scripts: &BTreeMap<String, String>,
) -> Vec<String> {
    let mut result: Vec<String> = commands.into_iter().collect();
    if scripts.is_empty() {
        return result;
    }
    let mut invoked = expand_scripts(&result, scripts);
    invoked.sort();
    result.extend(invoked.into_iter().filter_map(|name| scripts.get(&name).cloned()));
    result
}
fn expand_scripts(commands: &[String], scripts: &BTreeMap<String, String>) -> Vec<String> {
    let mut visited: FxHashSet<String> = FxHashSet::default();
    let mut pending: Vec<String> = commands.to_vec();
    while let Some(command) = pending.pop() {
        let names = invoked_scripts(&command, scripts, &visited);
        visited.extend(names.iter().cloned());
        pending.extend(names.iter().filter_map(|name| scripts.get(name).cloned()));
    }
    visited.into_iter().collect()
}
fn invoked_scripts(command: &str, scripts: &BTreeMap<String, String>, visited: &FxHashSet<String>) -> Vec<String> {
    let mut names: Vec<String> = program_calls(command, SCRIPT_RUNNERS)
        .into_iter()
        .filter_map(|(runner, arguments)| invoked_script(&runner, &arguments))
        .filter(|name| scripts.contains_key(name) && !visited.contains(name))
        .collect();
    names.sort();
    names.dedup();
    names
}
fn redirects_make(arguments: &[String]) -> bool {
    arguments
        .iter()
        .any(|option| MAKE_REDIRECTING_OPTIONS.iter().any(|prefix| option.starts_with(prefix)))
}
fn starts_with_any_in(arguments: &[String], options: &str) -> bool {
    arguments
        .iter()
        .any(|argument| options.split_whitespace().any(|option| argument.starts_with(option)))
}
