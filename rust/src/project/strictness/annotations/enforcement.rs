//! Whether `make check` enforces explicit Python annotations.

use rustc_hash::FxHashSet;

use crate::project::automation::{CHECK_ID, fast_gate};
use crate::project::commands::shell::{program_calls, words_of};
use crate::project::repository::loading::Project;
use crate::project::repository::tools::Ecosystem;
use crate::project::strictness::annotations::mypy::mypy_annotations;
use crate::project::strictness::annotations::ruff::ruff_annotations;
use crate::project::strictness::strictness::{UnverifiedConfigError, unverified_finding};
use crate::reports::findings::{Finding, Severity};

const PROBE_NAMES: &[&str] = &["mypy", "ruff"];
const FIX: &str =
    "run strict mypy or Ruff with ANN001/002/003/201/202/204/205/206 in make check, without annotation suppressions";
const UNSUPPORTED_SHELL_WORDS: &[&str] = &["|", "||", ";", "&", "cd"];
const UNSUPPORTED_MAKE_TARGETS: &[&str] = &[".IGNORE", ".ONESHELL"];

type ProbeFn = fn(&Project, &[String]) -> Result<Option<String>, UnverifiedConfigError>;

fn probe(name: &str) -> Option<ProbeFn> {
    match name {
        "mypy" => Some(mypy_annotations),
        "ruff" => Some(ruff_annotations),
        _ => None,
    }
}

fn verify_shell_context(command: &str) -> Result<(), UnverifiedConfigError> {
    let words = words_of(command);
    if command.trim_start().starts_with('-')
        || words
            .iter()
            .any(|word| UNSUPPORTED_SHELL_WORDS.contains(&word.as_str()))
    {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "annotation command shell context may bypass enforcement",
        ));
    }
    if words
        .iter()
        .any(|word| word.contains('$') || (word.contains('=') && !word.starts_with("--")))
    {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "annotation command uses dynamic values or environment overrides",
        ));
    }
    if words.iter().any(|word| {
        let name = word.split('=').next().unwrap_or(word);
        name == "--directory" || name == "-C"
    }) {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "annotation command changes its working directory",
        ));
    }
    Ok(())
}

fn eligible_calls(command: &str) -> Vec<(String, Vec<String>)> {
    program_calls(command, PROBE_NAMES)
        .into_iter()
        .filter(|(name, arguments)| name != "ruff" || arguments.first().map(String::as_str) == Some("check"))
        .collect()
}

fn ignored_recipes(project: &Project) -> Result<FxHashSet<String>, UnverifiedConfigError> {
    let Some(makefile) = &project.makefile else {
        return Ok(FxHashSet::default());
    };
    if UNSUPPORTED_MAKE_TARGETS
        .iter()
        .any(|target| makefile.special_targets.contains(*target))
        || makefile.variables.contains_key("SHELL")
    {
        return Err(UnverifiedConfigError::new(
            &makefile.path,
            "Makefile shell or error-handling directives need review",
        ));
    }
    Ok(makefile
        .rules
        .iter()
        .flat_map(|rule| rule.ignored_error_commands.iter())
        .map(|recipe| makefile.expand(recipe))
        .collect())
}

fn command_shortfall(
    project: &Project,
    command: &str,
    calls: &[(String, Vec<String>)],
    ignored: &FxHashSet<String>,
) -> Result<Option<String>, UnverifiedConfigError> {
    verify_shell_context(command)?;
    if ignored.contains(command) {
        return Err(UnverifiedConfigError::new(
            "Makefile",
            "annotation recipe ignores errors with the '-' prefix",
        ));
    }
    let mut shortfalls: Vec<String> = Vec::new();
    for (name, arguments) in calls {
        let Some(check) = probe(name) else {
            continue;
        };
        match check(project, arguments)? {
            None => return Ok(None),
            Some(shortfall) => shortfalls.push(shortfall),
        }
    }
    if shortfalls.is_empty() {
        Ok(Some("no annotation-enforcing invocation".to_string()))
    } else {
        Ok(Some(shortfalls.join("; ")))
    }
}

type Candidate = (String, Vec<(String, Vec<String>)>);

fn evaluate_candidates(
    project: &Project,
    candidates: &[Candidate],
) -> (bool, Vec<String>, Option<UnverifiedConfigError>) {
    if candidates.is_empty() {
        return (false, Vec::new(), None);
    }
    let ignored = match ignored_recipes(project) {
        Ok(ignored) => ignored,
        Err(error) => return (false, Vec::new(), Some(error)),
    };
    let mut shortfalls: Vec<String> = Vec::new();
    let mut first_error: Option<UnverifiedConfigError> = None;
    for (command, calls) in candidates {
        match command_shortfall(project, command, calls, &ignored) {
            Err(error) => {
                if first_error.is_none() {
                    first_error = Some(error);
                }
            }
            Ok(None) => return (true, Vec::new(), None),
            Ok(Some(shortfall)) => shortfalls.push(shortfall),
        }
    }
    (false, shortfalls, first_error)
}

/// PROJ-3 check that the fast gate enforces explicit Python annotations.
pub fn python_annotations(project: &Project) -> Vec<Finding> {
    let manifest = project.root_manifest(Ecosystem::Python);
    let gate = fast_gate(project);
    let (Some(_manifest), Some(gate)) = (manifest, gate) else {
        return Vec::new();
    };
    let candidates: Vec<Candidate> = gate
        .commands
        .iter()
        .filter_map(|command| {
            let calls = eligible_calls(command);
            if calls.is_empty()
                && PROBE_NAMES
                    .iter()
                    .all(|name| !words_of(command).iter().any(|word| word == name))
            {
                return None;
            }
            Some((command.clone(), calls))
        })
        .collect();
    let (enforced, shortfalls, error) = evaluate_candidates(project, &candidates);
    if enforced {
        return Vec::new();
    }
    if let Some(error) = error {
        return vec![unverified_finding(
            project,
            &error.path,
            format!(
                "cannot verify that make check enforces explicit Python annotations: {}; {FIX}",
                error.reason
            ),
        )];
    }
    let mut unique: Vec<&str> = Vec::new();
    for shortfall in &shortfalls {
        if !unique.contains(&shortfall.as_str()) {
            unique.push(shortfall);
        }
    }
    let detail = if unique.is_empty() {
        "no annotation-enforcing invocation".to_string()
    } else {
        unique.join("; ")
    };
    vec![Finding::code(
        project.shown(&gate.rule.path),
        gate.rule.line,
        CHECK_ID,
        Severity::Error,
        format!("make check does not enforce explicit Python annotations: {detail}; {FIX}"),
    )]
}
