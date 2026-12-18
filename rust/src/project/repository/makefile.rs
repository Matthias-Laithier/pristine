use std::collections::{BTreeMap, VecDeque};
use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::project::commands::shell::invoked_make_targets;
use crate::project::repository::makefile_syntax::{MakefileSyntax, Rule, parse_makefile};
use crate::project::repository::manifests::SourceReader;

pub const FAST_GATE: &str = "check";
pub const COMPLETE_GATE: &str = "check-all";
const EXPANSION_DEPTH_LIMIT: usize = 10;
const INCLUDE_PATTERN_MARKERS: &[&str] = &["$", "*", "?", "["];
static VARIABLE_REFERENCE: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\$[({]([\w.\-]+)[)}]").ok());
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
    pub fn rule_names(&self) -> &[String] {
        &self.names
    }
    pub fn named_rules(&self) -> impl Iterator<Item = (&str, &Rule)> {
        self.names.iter().map(String::as_str).zip(self.rules.iter())
    }
    pub fn expand(&self, text: &str) -> String {
        if !text.contains('$') {
            return text.to_string();
        }
        let Some(pattern) = LazyLock::force(&VARIABLE_REFERENCE).as_ref() else {
            return text.to_string();
        };
        let mut current = text.to_string();
        for _ in 0..EXPANSION_DEPTH_LIMIT {
            let expanded = pattern
                .replace_all(&current, |captures: &regex::Captures<'_>| self.reference(captures))
                .into_owned();
            if expanded == current {
                return expanded;
            }
            current = expanded;
        }
        current
    }
    fn reference(&self, captures: &regex::Captures<'_>) -> String {
        self.variables
            .get(&captures[1])
            .cloned()
            .unwrap_or_else(|| captures[0].to_string())
    }
}
#[derive(Debug, Clone, Default)]
pub struct Reach {
    pub targets: FxHashSet<String>,
    pub commands: Vec<String>,
}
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
        pending.extend(
            makefile
                .expand(&rule.prerequisites.join(" "))
                .split_whitespace()
                .map(str::to_string),
        );
        pending.extend(recipe.iter().flat_map(|command| invoked_make_targets(command)));
    }
    Reach {
        targets: reached,
        commands,
    }
}
fn followable_include(reader: &SourceReader, name: &str) -> bool {
    !INCLUDE_PATTERN_MARKERS.iter().any(|marker| name.contains(marker)) && reader.is_local_file(name)
}
struct Loader<'a> {
    reader: &'a SourceReader,
    rules: Vec<Rule>,
    names: Vec<String>,
    index: FxHashMap<String, usize>,
    variables: BTreeMap<String, String>,
    special_targets: FxHashSet<String>,
    pending: VecDeque<String>,
    visited: FxHashSet<String>,
}
impl<'a> Loader<'a> {
    fn new(reader: &'a SourceReader, path: &str) -> Self {
        Self {
            reader,
            rules: Vec::new(),
            names: Vec::new(),
            index: FxHashMap::default(),
            variables: BTreeMap::from([("MAKE".to_string(), "make".to_string())]),
            special_targets: FxHashSet::default(),
            pending: VecDeque::from([path.to_string()]),
            visited: FxHashSet::default(),
        }
    }
    fn run(&mut self) {
        while let Some(current) = self.pending.pop_front() {
            self.absorb(&current);
        }
    }
    fn absorb(&mut self, path: &str) {
        if !self.visited.insert(path.to_string()) {
            return;
        }
        let Some(text) = self.reader.text(path) else {
            return;
        };
        let syntax = parse_makefile(&text, path);
        let included: Vec<String> = syntax
            .includes
            .iter()
            .filter(|name| followable_include(self.reader, name))
            .cloned()
            .collect();
        self.pending.extend(included);
        self.merge(syntax);
    }
    fn merge(&mut self, syntax: MakefileSyntax) {
        for name in &syntax.order {
            let Some(addition) = syntax.rules.get(name).cloned() else {
                continue;
            };
            match self.index.get(name).copied() {
                Some(position) => merge_rule(&mut self.rules[position], addition),
                None => {
                    self.index.insert(name.clone(), self.rules.len());
                    self.names.push(name.clone());
                    self.rules.push(addition);
                }
            }
        }
        self.variables.extend(syntax.variables);
        self.special_targets.extend(syntax.special_targets);
    }
}
fn merge_rule(existing: &mut Rule, addition: Rule) {
    existing.prerequisites.extend(addition.prerequisites);
    existing.recipe.extend(addition.recipe);
    existing.ignored_error_commands.extend(addition.ignored_error_commands);
}
pub fn load_makefile(reader: &SourceReader, path: &str) -> Option<Makefile> {
    let mut loader = Loader::new(reader, path);
    loader.run();
    if !reader.checked.borrow().contains(path) {
        return None;
    }
    Some(Makefile {
        path: path.to_string(),
        rules: loader.rules,
        names: loader.names,
        index: loader.index,
        variables: loader.variables,
        special_targets: loader.special_targets,
    })
}
