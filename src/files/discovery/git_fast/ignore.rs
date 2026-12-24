use std::fs;
use std::path::Path;
use std::sync::Arc;

use globset::{Glob, GlobSet, GlobSetBuilder};

use super::pattern::{ParsedLine, UNSUPPORTED_PREFIX_CHARS, compile_glob, expand_glob, parse_line};

enum RuleMatcher {
    Fast {
        dir_matcher: GlobSet,
        file_matcher: GlobSet,
    },
    Ordered {
        dir_set: GlobSet,
        dir_negated: Vec<bool>,
        file_set: GlobSet,
        file_negated: Vec<bool>,
    },
}

pub(super) struct IgnoreRules {
    matcher: RuleMatcher,
}

#[derive(Clone, Default)]
pub(super) struct IgnoreStack {
    rules: Vec<Arc<IgnoreRules>>,
}

struct RuleBuilder {
    dir_builder: GlobSetBuilder,
    file_builder: GlobSetBuilder,
    dir_negated: Vec<bool>,
    file_negated: Vec<bool>,
    has_negations: bool,
}

impl RuleBuilder {
    fn new() -> Self {
        Self {
            dir_builder: GlobSetBuilder::new(),
            file_builder: GlobSetBuilder::new(),
            dir_negated: Vec::new(),
            file_negated: Vec::new(),
            has_negations: false,
        }
    }

    fn add(&mut self, parsed: &ParsedLine<'_>, glob: Glob) {
        self.has_negations |= parsed.negated;
        self.dir_builder.add(glob.clone());
        self.dir_negated.push(parsed.negated);
        if !parsed.dir_only {
            self.file_builder.add(glob);
            self.file_negated.push(parsed.negated);
        }
    }

    fn finish(self) -> Option<Option<RuleMatcher>> {
        if self.dir_negated.is_empty() {
            return Some(None);
        }
        let dir_set = self.dir_builder.build().ok()?;
        let file_set = self.file_builder.build().ok()?;
        if self.has_negations {
            return Some(Some(RuleMatcher::Ordered {
                dir_set,
                dir_negated: self.dir_negated,
                file_set,
                file_negated: self.file_negated,
            }));
        }
        Some(Some(RuleMatcher::Fast {
            dir_matcher: dir_set,
            file_matcher: file_set,
        }))
    }
}

fn match_ordered(set: &GlobSet, negated: &[bool], rel_path: &str, scratch: &mut Vec<usize>) -> Option<bool> {
    scratch.clear();
    set.matches_into(rel_path, scratch);
    let last = scratch.iter().copied().max()?;
    Some(!negated[last])
}

impl RuleMatcher {
    fn match_path(&self, rel_path: &str, is_dir: bool, scratch: &mut Vec<usize>) -> Option<bool> {
        match self {
            Self::Fast {
                dir_matcher,
                file_matcher,
            } => {
                let matcher = if is_dir { dir_matcher } else { file_matcher };
                matcher.is_match(rel_path).then_some(true)
            }
            Self::Ordered {
                dir_set,
                dir_negated,
                file_set,
                file_negated,
            } => {
                let (set, negated) = if is_dir {
                    (dir_set, dir_negated.as_slice())
                } else {
                    (file_set, file_negated.as_slice())
                };
                match_ordered(set, negated, rel_path, scratch)
            }
        }
    }
}

impl IgnoreRules {
    pub(super) fn from_str(content: &str, prefix: &str, ignore_case: bool) -> Option<Option<Arc<Self>>> {
        if prefix.contains(UNSUPPORTED_PREFIX_CHARS) {
            return None;
        }
        let mut builder = RuleBuilder::new();
        for line in content.lines() {
            let Some(parsed) = parse_line(line)? else {
                continue;
            };
            let glob = compile_glob(&expand_glob(&parsed, prefix), ignore_case)?;
            builder.add(&parsed, glob);
        }
        let Some(matcher) = builder.finish()? else {
            return Some(None);
        };
        Some(Some(Arc::new(Self { matcher })))
    }

    pub(super) fn from_file(path: &Path, prefix: &str, ignore_case: bool) -> Option<Option<Arc<Self>>> {
        let content = match fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Some(None),
            Err(_) => return None,
        };
        Self::from_str(&content, prefix, ignore_case)
    }
}

impl IgnoreStack {
    pub(super) fn push(&mut self, rule: Arc<IgnoreRules>) {
        self.rules.push(rule);
    }

    pub(super) fn with_rule(&self, rule: Arc<IgnoreRules>) -> Self {
        let mut next = self.rules.clone();
        next.push(rule);
        Self { rules: next }
    }

    pub(super) fn is_dir_ignored(&self, rel_path: &str, scratch: &mut Vec<usize>) -> bool {
        self.is_ignored(rel_path, true, scratch)
    }

    pub(super) fn is_file_ignored(&self, rel_path: &str, scratch: &mut Vec<usize>) -> bool {
        self.is_ignored(rel_path, false, scratch)
    }

    fn is_ignored(&self, rel_path: &str, is_dir: bool, scratch: &mut Vec<usize>) -> bool {
        for rule in self.rules.iter().rev() {
            if let Some(ignored) = rule.matcher.match_path(rel_path, is_dir, scratch) {
                return ignored;
            }
        }
        false
    }
}
