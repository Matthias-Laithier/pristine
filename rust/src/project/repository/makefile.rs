//! Makefile loading with include following, variable expansion and gate reachability.

use std::collections::{BTreeMap, VecDeque};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::project::commands::shell::invoked_make_targets;
use crate::project::repository::makefile_syntax::{Rule, parse_makefile};

static VARIABLE_REFERENCE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\$[({]([\w.\-]+)[)}]").expect("valid regex"));

pub const FAST_GATE: &str = "check";
pub const COMPLETE_GATE: &str = "check-all";
const EXPANSION_DEPTH_LIMIT: usize = 10;
const INCLUDE_PATTERN_MARKERS: &[&str] = &["$", "*", "?", "["];

/// Parsed Makefile with merged rules and variables.
#[derive(Debug, Clone)]
pub struct Makefile {
    pub path: String,
    pub rules: Vec<Rule>,
    names: Vec<String>,
    index: FxHashMap<String, usize>,
    pub variables: BTreeMap<String, String>,
    pub special_targets: FxHashSet<String>,
}

impl Makefile {
    pub fn rule(&self, name: &str) -> Option<&Rule> {
        self.index.get(name).map(|index| &self.rules[*index])
    }

    pub fn has_rule(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    /// Rule names in declaration order, aligned with `rules`.
    pub fn rule_names(&self) -> &[String] {
        &self.names
    }

    /// Rules paired with their target names.
    pub fn named_rules(&self) -> impl Iterator<Item = (&str, &Rule)> {
        self.names.iter().map(String::as_str).zip(self.rules.iter())
    }

    /// Expand `$(NAME)` and `${NAME}` references, up to ten passes.
    pub fn expand(&self, text: &str) -> String {
        if !text.contains('$') {
            return text.to_string();
        }
        let mut current = text.to_string();
        for _ in 0..EXPANSION_DEPTH_LIMIT {
            let expanded = VARIABLE_REFERENCE
                .replace_all(&current, |captures: &regex::Captures<'_>| {
                    let name: &str = &captures[1];
                    self.variables
                        .get(name)
                        .cloned()
                        .unwrap_or_else(|| captures[0].to_string())
                })
                .into_owned();
            if expanded == current {
                return expanded;
            }
            current = expanded;
        }
        current
    }
}

/// Targets and commands reached from a gate target.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    pub targets: FxHashSet<String>,
    pub commands: Vec<String>,
}

/// Collect every target and command reachable from `target`.
pub fn reach(makefile: &Makefile, target: &str) -> Reach {
    let mut reached: FxHashSet<String> = FxHashSet::default();
    let mut commands: Vec<String> = Vec::new();
    let mut pending: Vec<String> = vec![target.to_string()];
    while let Some(name) = pending.pop() {
        if reached.contains(&name) {
            continue;
        }
        let Some(rule) = makefile.rule(&name).cloned() else {
            continue;
        };
        reached.insert(name);
        let recipe: Vec<String> = rule.recipe.iter().map(|line| makefile.expand(line)).collect();
        commands.extend(recipe.iter().cloned());
        let joined = rule.prerequisites.join(" ");
        pending.extend(makefile.expand(&joined).split_whitespace().map(str::to_string));
        pending.extend(recipe.iter().flat_map(|command| invoked_make_targets(command)));
    }
    Reach {
        targets: reached,
        commands,
    }
}

fn merged_rule(existing: Option<Rule>, addition: Rule) -> Rule {
    match existing {
        None => addition,
        Some(mut existing) => {
            existing.prerequisites.extend(addition.prerequisites);
            existing.recipe.extend(addition.recipe);
            existing.ignored_error_commands.extend(addition.ignored_error_commands);
            existing
        }
    }
}

fn followable_include(reader: &crate::project::repository::loading::SourceReader, name: &str) -> bool {
    !INCLUDE_PATTERN_MARKERS.iter().any(|marker| name.contains(marker)) && reader.is_local_file(name)
}

/// Load a Makefile and its local includes, or `None` when it cannot be read.
pub fn load_makefile(reader: &crate::project::repository::loading::SourceReader, path: &str) -> Option<Makefile> {
    let mut rules: Vec<Rule> = Vec::new();
    let mut names: Vec<String> = Vec::new();
    let mut index: FxHashMap<String, usize> = FxHashMap::default();
    let mut variables: BTreeMap<String, String> = BTreeMap::from([("MAKE".to_string(), "make".to_string())]);
    let mut special_targets: FxHashSet<String> = FxHashSet::default();
    let mut pending: VecDeque<String> = VecDeque::from([path.to_string()]);
    let mut visited: FxHashSet<String> = FxHashSet::default();
    while let Some(current) = pending.pop_front() {
        let text = if visited.contains(&current) {
            None
        } else {
            reader.text(&current)
        };
        visited.insert(current.clone());
        let Some(text) = text else {
            continue;
        };
        let syntax = parse_makefile(&text, &current);
        for name in &syntax.order {
            let Some(addition) = syntax.rules.get(name).cloned() else {
                continue;
            };
            match index.get(name).copied() {
                Some(position) => {
                    let existing = rules[position].clone();
                    rules[position] = merged_rule(Some(existing), addition);
                }
                None => {
                    index.insert(name.clone(), rules.len());
                    names.push(name.clone());
                    rules.push(addition);
                }
            }
        }
        variables.extend(syntax.variables);
        special_targets.extend(syntax.special_targets);
        pending.extend(
            syntax
                .includes
                .into_iter()
                .filter(|name| followable_include(reader, name)),
        );
    }
    if reader.checked.borrow().contains(path) {
        Some(Makefile {
            path: path.to_string(),
            rules,
            names,
            index,
            variables,
            special_targets,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::project::repository::loading::SourceReader;

    fn project_at(directory: &str) -> SourceReader {
        SourceReader::new(Path::new(directory).to_path_buf())
    }

    #[test]
    fn variables_expand_recursively() {
        let makefile = Makefile {
            path: "Makefile".to_string(),
            rules: Vec::new(),
            names: Vec::new(),
            index: FxHashMap::default(),
            variables: BTreeMap::from([
                ("RUN".to_string(), "uv run".to_string()),
                ("CMD".to_string(), "$(RUN) ruff".to_string()),
            ]),
            special_targets: FxHashSet::default(),
        };
        assert_eq!(makefile.expand("$(CMD) check ."), "uv run ruff check .");
    }

    #[test]
    fn reach_follows_prerequisites_and_sub_makes() {
        let directory = std::env::temp_dir().join(format!("pristine-reach-{}", std::process::id()));
        std::fs::create_dir_all(&directory).expect("temp dir");
        std::fs::write(
            directory.join("Makefile"),
            "check: lint\n\tpristine check .\nlint:\n\truff check .\nci:\n\t$(MAKE) check\ncheck-all: ci\n",
        )
        .expect("write makefile");
        let reader = project_at(&directory.to_string_lossy());
        let makefile = load_makefile(&reader, "Makefile").expect("makefile");
        let reached = reach(&makefile, "check-all");
        assert!(reached.targets.contains("check"));
        assert!(reached.targets.contains("ci"));
        assert!(reached.commands.contains(&"ruff check .".to_string()));
        std::fs::remove_dir_all(&directory).ok();
    }
}
