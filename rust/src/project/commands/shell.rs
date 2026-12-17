//! Shell command word splitting and call extraction for Makefile recipes.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::FxHashSet;

use crate::project::commands::wrappers::{is_wrapper, wrapper_child};

const OPERATOR_CHARACTERS: &[char] = &['(', ')', ';', '&', '|'];
const PUNCTUATION_CHARACTERS: &[char] = &['(', ')', ';', '<', '>', '|', '&'];
const MAKE_PROGRAMS: &[&str] = &["make", "gmake"];
const MAKE_REDIRECTING_OPTIONS: &[&str] = &["-C", "--directory", "-f", "--file", "--makefile"];
const MAKE_PREFIX_CHARS: &[char] = &['@', '-', '+'];
const SWALLOW_FALLBACKS: &[&str] = &["true", ":"];
pub const SCRIPT_RUNNERS: &[&str] = &["npm", "pnpm", "yarn", "bun"];
const RUN_COMMANDS: &[&str] = &["run", "run-script"];
const DIRECT_SCRIPT_RUNNERS: &[&str] = &["pnpm", "yarn"];
const OTHER_PACKAGE_OPTIONS: &[&str] = &[
    "--prefix",
    "-C",
    "--dir",
    "--cwd",
    "--filter",
    "-F",
    "-w",
    "--workspace",
    "-r",
    "--recursive",
];

static GUARDED_COMMAND: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^"?\$\$(.+)"?$"#).expect("valid regex"));

/// Split a command like `shlex.shlex(posix=True, punctuation_chars=True)`.
pub fn words_of(command: &str) -> Vec<String> {
    shlex_words(command).unwrap_or_else(|()| command.split_whitespace().map(str::to_string).collect())
}

fn shlex_words(command: &str) -> Result<Vec<String>, ()> {
    let characters: Vec<char> = command.chars().collect();
    let mut words: Vec<String> = Vec::new();
    let mut index = 0;
    while index < characters.len() {
        let current = characters[index];
        if current.is_whitespace() {
            index += 1;
            continue;
        }
        if current == '#' {
            while index < characters.len() && characters[index] != '\n' {
                index += 1;
            }
            continue;
        }
        let mut token = String::new();
        while index < characters.len() {
            let character = characters[index];
            if character.is_whitespace() {
                break;
            }
            if character == '#' {
                while index < characters.len() && characters[index] != '\n' {
                    index += 1;
                }
                break;
            }
            if PUNCTUATION_CHARACTERS.contains(&character) {
                if token.is_empty() {
                    while index < characters.len() && PUNCTUATION_CHARACTERS.contains(&characters[index]) {
                        token.push(characters[index]);
                        index += 1;
                    }
                }
                break;
            }
            if character == '\\' {
                if index + 1 >= characters.len() {
                    return Err(());
                }
                token.push(characters[index + 1]);
                index += 2;
                continue;
            }
            if character == '\'' {
                index += 1;
                loop {
                    if index >= characters.len() {
                        return Err(());
                    }
                    if characters[index] == '\'' {
                        index += 1;
                        break;
                    }
                    token.push(characters[index]);
                    index += 1;
                }
                continue;
            }
            if character == '"' {
                index += 1;
                loop {
                    if index >= characters.len() {
                        return Err(());
                    }
                    let inner = characters[index];
                    if inner == '"' {
                        index += 1;
                        break;
                    }
                    if inner == '\\' {
                        if index + 1 >= characters.len() {
                            return Err(());
                        }
                        let escaped = characters[index + 1];
                        if escaped == '"' || escaped == '\\' {
                            token.push(escaped);
                            index += 2;
                            continue;
                        }
                        token.push('\\');
                        index += 1;
                        continue;
                    }
                    token.push(inner);
                    index += 1;
                }
                continue;
            }
            token.push(character);
            index += 1;
        }
        words.push(token);
    }
    Ok(words)
}

/// True when a word is a punctuation operator run such as `&&` or `|;`.
pub fn is_operator(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .next()
            .is_some_and(|first| OPERATOR_CHARACTERS.contains(&first))
        && word.chars().all(|character| OPERATOR_CHARACTERS.contains(&character))
}

/// Command segments split on shell operators.
pub fn command_segments(command: &str) -> Vec<Vec<String>> {
    let mut segments: Vec<Vec<String>> = vec![Vec::new()];
    for word in words_of(command) {
        if is_operator(&word) {
            segments.push(Vec::new());
        } else {
            if let Some(segment) = segments.last_mut() {
                segment.push(word);
            }
        }
    }
    segments.into_iter().filter(|segment| !segment.is_empty()).collect()
}

/// Last component of a program path.
pub fn program_name(word: &str) -> &str {
    match word.rfind('/') {
        Some(index) => &word[index + 1..],
        None => word,
    }
}

/// Program invocations inside one segment, including a wrapped child program.
fn call_words(words: &[String]) -> Vec<(String, Vec<String>)> {
    let Some(first) = words.first() else {
        return Vec::new();
    };
    let name = program_name(first).to_string();
    let arguments = words[1..].to_vec();
    let mut calls = vec![(name.clone(), arguments.clone())];
    if is_wrapper(&name) {
        if let Some(child) = wrapper_child(&name, &arguments) {
            if let Some(child_first) = child.first() {
                calls.push((program_name(child_first).to_string(), child[1..].to_vec()));
            }
        }
    }
    calls
}

fn strip_make_prefix(command: &str) -> (&str, bool) {
    let stripped = command.trim_start();
    let mut index = 0;
    let bytes = stripped.as_bytes();
    while index < bytes.len() && MAKE_PREFIX_CHARS.contains(&(bytes[index] as char)) {
        index += 1;
    }
    (&stripped[index..], stripped[..index].contains('-'))
}

fn is_swallow_fallback(segment: &[String]) -> bool {
    let Some(first) = segment.first() else {
        return false;
    };
    let head = program_name(first);
    if SWALLOW_FALLBACKS.contains(&head) {
        return true;
    }
    head == "exit" && segment.len() > 1 && segment[1] == "0"
}

fn segment_after(words: &[String], start: usize) -> Vec<String> {
    let mut rest = Vec::new();
    for word in &words[start.min(words.len())..] {
        if is_operator(word) {
            break;
        }
        rest.push(word.clone());
    }
    rest
}

/// True when the recipe ignores a non-zero exit code.
pub fn command_swallows_failure(command: &str) -> bool {
    let (cleaned, ignores_exit) = strip_make_prefix(command);
    if ignores_exit {
        return true;
    }
    let words = words_of(cleaned);
    words
        .iter()
        .enumerate()
        .any(|(index, word)| word == "||" && is_swallow_fallback(&segment_after(&words, index + 1)))
}

fn unescaped_segments(command: &str) -> Vec<Vec<String>> {
    let (cleaned, ignores_exit) = strip_make_prefix(command);
    if ignores_exit {
        return Vec::new();
    }
    let words = words_of(cleaned);
    let mut segments: Vec<(Vec<String>, String)> = vec![(Vec::new(), String::new())];
    for word in words {
        if is_operator(&word) {
            if let Some(last) = segments.last_mut() {
                last.1 = word;
            }
            segments.push((Vec::new(), String::new()));
        } else if let Some(last) = segments.last_mut() {
            last.0.push(word);
        }
    }
    let mut kept: Vec<Vec<String>> = Vec::new();
    for (index, (segment, operator)) in segments.iter().enumerate() {
        if segment.is_empty() {
            continue;
        }
        let next = segments
            .get(index + 1)
            .map(|(next, _)| next.clone())
            .unwrap_or_default();
        if operator == "||" && is_swallow_fallback(&next) {
            continue;
        }
        kept.push(segment.clone());
    }
    kept
}

fn command_calls(command: &str) -> Vec<(String, Vec<String>)> {
    unescaped_segments(command)
        .into_iter()
        .flat_map(|words| call_words(&words))
        .collect()
}

/// Program calls for `command`, restricted to the given program names.
pub fn program_calls(command: &str, programs: &[&str]) -> Vec<(String, Vec<String>)> {
    command_calls(command)
        .into_iter()
        .filter(|(name, _)| programs.contains(&name.as_str()))
        .collect()
}

/// Calls hidden inside a `test -z "$$(...)"` guard.
pub fn guarded_program_calls(command: &str, programs: &[&str]) -> Vec<(String, Vec<String>)> {
    if !command.contains("$$(") {
        return Vec::new();
    }
    let words = words_of(command);
    if words.len() != 3 || words[0] != "test" || words[1] != "-z" {
        return Vec::new();
    }
    let Some(captures) = GUARDED_COMMAND.captures(&words[2]) else {
        return Vec::new();
    };
    program_calls(&captures[1], programs)
}

/// Arguments that are not options.
pub fn positionals(arguments: &[String]) -> Vec<String> {
    arguments
        .iter()
        .filter(|argument| !argument.starts_with('-'))
        .cloned()
        .collect()
}

/// Make targets explicitly invoked by a recipe command.
pub fn invoked_make_targets(command: &str) -> Vec<String> {
    let mut targets = Vec::new();
    for (_, arguments) in program_calls(command, MAKE_PROGRAMS) {
        if arguments
            .iter()
            .any(|option| MAKE_REDIRECTING_OPTIONS.iter().any(|prefix| option.starts_with(prefix)))
        {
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

fn starts_with_any(argument: &str, options: &[&str]) -> bool {
    options.iter().any(|option| argument.starts_with(option))
}

/// Script name a package manager command runs.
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

fn starts_with_any_in(arguments: &[String], options: &[&str]) -> bool {
    arguments.iter().any(|argument| starts_with_any(argument, options))
}

/// Expand package script invocations to the script bodies they reach.
pub fn with_package_scripts(
    commands: impl IntoIterator<Item = String>,
    scripts: &std::collections::BTreeMap<String, String>,
) -> Vec<String> {
    let expanded: Vec<String> = commands.into_iter().collect();
    if scripts.is_empty() {
        return expanded;
    }
    let mut visited: FxHashSet<String> = FxHashSet::default();
    let mut pending: Vec<String> = expanded.clone();
    while let Some(command) = pending.pop() {
        let mut names: Vec<String> = Vec::new();
        for (runner, arguments) in program_calls(&command, SCRIPT_RUNNERS) {
            if let Some(name) = invoked_script(&runner, &arguments) {
                if scripts.contains_key(&name) && !visited.contains(&name) && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        names.sort();
        visited.extend(names.iter().cloned());
        for name in &names {
            if let Some(body) = scripts.get(name) {
                pending.push(body.clone());
            }
        }
    }
    let mut result = expanded;
    let mut visited_sorted: Vec<String> = visited.into_iter().collect();
    visited_sorted.sort();
    for name in visited_sorted {
        if let Some(body) = scripts.get(&name) {
            result.push(body.clone());
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn shlex_matches_python_quoting() {
        assert_eq!(
            words_of("test -z \"$$(prettier --check .)\""),
            args(&["test", "-z", "$$(prettier --check .)"])
        );
        assert_eq!(words_of("a&&b"), args(&["a", "&&", "b"]));
        assert_eq!(words_of("echo 'a b'"), args(&["echo", "a b"]));
        assert_eq!(words_of("a@#comment"), args(&["a@"]));
        assert_eq!(words_of("echo \"unterminated"), args(&["echo", "\"unterminated"]));
    }

    #[test]
    fn swallowed_failures_are_detected() {
        assert!(command_swallows_failure("-ruff check ."));
        assert!(command_swallows_failure("ruff check . || true"));
        assert!(command_swallows_failure("ruff check . || :"));
        assert!(command_swallows_failure("ruff check . || exit 0"));
        assert!(!command_swallows_failure("ruff check . || exit 1"));
        assert!(!command_swallows_failure("ruff check ."));
    }

    #[test]
    fn wrappers_and_guards_expose_children() {
        let calls = program_calls("uv run pristine check .", &["pristine"]);
        assert_eq!(calls, vec![("pristine".to_string(), args(&["check", "."]))]);
        let guarded = guarded_program_calls("test -z \"$$(prettier --check .)\"", &["prettier"]);
        assert_eq!(guarded, vec![("prettier".to_string(), args(&["--check", "."]))]);
    }

    #[test]
    fn make_targets_skip_redirecting_options() {
        assert_eq!(
            invoked_make_targets("@$(MAKE) --no-print-directory check"),
            Vec::<String>::new()
        );
        assert_eq!(invoked_make_targets("make check-all"), args(&["check-all"]));
    }

    #[test]
    fn package_scripts_are_expanded_once() {
        let scripts = std::collections::BTreeMap::from([
            ("lint".to_string(), "eslint .".to_string()),
            ("verify".to_string(), "npm run lint".to_string()),
            ("format".to_string(), "prettier --check .".to_string()),
        ]);
        let expanded = with_package_scripts(vec!["npm run verify".to_string()], &scripts);
        assert_eq!(expanded, args(&["npm run verify", "eslint .", "npm run lint"]));
    }
}
