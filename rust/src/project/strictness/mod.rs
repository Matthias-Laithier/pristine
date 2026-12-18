pub mod annotations {
    pub mod mypy;
    pub mod ruff;
    pub mod scope;
    pub mod enforcement {
        use rustc_hash::FxHashSet;

        use crate::project::automation::{CHECK_ID, fast_gate};
        use crate::project::commands::shell::{program_calls, words_of};
        use crate::project::repository::loading::Project;
        use crate::project::repository::tools::Ecosystem;
        use crate::project::strictness::annotations::mypy::mypy_annotations;
        use crate::project::strictness::annotations::ruff::ruff_annotations;
        use crate::project::strictness::linting::shared::{UnverifiedConfigError as ConfigError, unverified_finding};
        use crate::reports::findings::{Finding, Severity};

        const PROBE_NAMES: &[&str] = &["mypy", "ruff"];
        const FIX: &str = "run strict mypy or Ruff with ANN001/002/003/201/202/204/205/206 in make check, without annotation suppressions";
        const UNSUPPORTED_SHELL_WORDS: &[&str] = &["|", "||", ";", "&", "cd"];
        const UNSUPPORTED_MAKE_TARGETS: &[&str] = &[".IGNORE", ".ONESHELL"];
        type ProbeFn = fn(&Project, &[String]) -> Result<Option<String>, ConfigError>;
        type Candidate = (String, Vec<(String, Vec<String>)>);
        fn probe(name: &str) -> Option<ProbeFn> {
            match name {
                "mypy" => Some(mypy_annotations),
                "ruff" => Some(ruff_annotations),
                _ => None,
            }
        }
        fn shell_error(command: &str) -> Option<&'static str> {
            let words = words_of(command);
            if command.trim_start().starts_with('-')
                || words
                    .iter()
                    .any(|word| UNSUPPORTED_SHELL_WORDS.contains(&word.as_str()))
            {
                return Some("annotation command shell context may bypass enforcement");
            }
            if words
                .iter()
                .any(|word| word.contains('$') || (word.contains('=') && !word.starts_with("--")))
            {
                return Some("annotation command uses dynamic values or environment overrides");
            }
            if words.iter().any(|word| {
                let name = word.split('=').next().unwrap_or(word);
                name == "--directory" || name == "-C"
            }) {
                return Some("annotation command changes its working directory");
            }
            None
        }
        fn eligible_calls(command: &str) -> Vec<(String, Vec<String>)> {
            program_calls(command, PROBE_NAMES)
                .into_iter()
                .filter(|(name, arguments)| name != "ruff" || arguments.first().map(String::as_str) == Some("check"))
                .collect()
        }
        fn ignored_recipes(project: &Project) -> Result<FxHashSet<String>, ConfigError> {
            let Some(makefile) = &project.makefile else {
                return Ok(FxHashSet::default());
            };
            if UNSUPPORTED_MAKE_TARGETS
                .iter()
                .any(|target| makefile.special_targets.contains(*target))
                || makefile.variables.contains_key("SHELL")
            {
                return Err(ConfigError::new(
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
        ) -> Result<Option<String>, ConfigError> {
            if let Some(reason) = shell_error(command) {
                return Err(ConfigError::new("Makefile", reason));
            }
            if ignored.contains(command) {
                return Err(ConfigError::new(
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
                shortfalls.push("no annotation-enforcing invocation".to_string());
            }
            Ok(Some(shortfalls.join("; ")))
        }
        fn evaluate_candidates(
            project: &Project,
            candidates: &[Candidate],
        ) -> (bool, Vec<String>, Option<ConfigError>) {
            if candidates.is_empty() {
                return (false, vec!["no annotation-enforcing invocation".to_string()], None);
            }
            let ignored = match ignored_recipes(project) {
                Ok(ignored) => ignored,
                Err(error) => return (false, Vec::new(), Some(error)),
            };
            let mut shortfalls: Vec<String> = Vec::new();
            let mut first_error: Option<ConfigError> = None;
            for (command, calls) in candidates {
                match command_shortfall(project, command, calls, &ignored) {
                    Err(error) => {
                        let _ = first_error.get_or_insert(error);
                    }
                    Ok(None) => return (true, Vec::new(), None),
                    Ok(Some(shortfall)) => shortfalls.push(shortfall),
                }
            }
            (false, shortfalls, first_error)
        }
        fn mentions_probe(command: &str) -> bool {
            let words = words_of(command);
            PROBE_NAMES.iter().any(|name| words.iter().any(|word| word == name))
        }
        fn command_candidates(commands: &[String]) -> Vec<Candidate> {
            commands
                .iter()
                .filter_map(|command| {
                    let calls = eligible_calls(command);
                    (!calls.is_empty() || mentions_probe(command)).then(|| (command.clone(), calls))
                })
                .collect()
        }
        fn unverified_annotations(project: &Project, error: ConfigError) -> Vec<Finding> {
            vec![unverified_finding(
                project,
                &error.path,
                format!(
                    "cannot verify that make check enforces explicit Python annotations: {}; {FIX}",
                    error.reason
                ),
            )]
        }
        fn shortfall_detail(shortfalls: &[String]) -> String {
            let mut seen = FxHashSet::default();
            let unique: Vec<&str> = shortfalls
                .iter()
                .map(String::as_str)
                .filter(|shortfall| seen.insert(*shortfall))
                .collect();
            unique.join("; ")
        }
        pub fn python_annotations(project: &Project) -> Vec<Finding> {
            let (Some(_), Some(gate)) = (project.root_manifest(Ecosystem::Python), fast_gate(project)) else {
                return Vec::new();
            };
            let candidate_list = command_candidates(&gate.commands);
            let (enforced, shortfalls, error) = evaluate_candidates(project, &candidate_list);
            if enforced {
                return Vec::new();
            }
            if let Some(error) = error {
                return unverified_annotations(project, error);
            }
            let detail = shortfall_detail(&shortfalls);
            vec![Finding::code(
                project.shown(&gate.rule.path),
                gate.rule.line,
                CHECK_ID,
                Severity::Error,
                format!("make check does not enforce explicit Python annotations: {detail}; {FIX}"),
            )]
        }
    }
}
pub use crate::project::commands::shell::ini;
pub use crate::project::commands::shell::jsonc;
pub mod linting;
pub mod python_strictness;
pub use self::linting::shared as strictness;
pub mod typescript_strictness;
