use std::fs;
use std::path::Path;

use globset::{GlobBuilder, GlobMatcher};
use rustc_hash::FxHashMap;

use crate::files::paths::{basename, join_path};

const PATH_SEPARATOR: char = '/';
const COMMENT_PREFIX: char = '#';
const NEGATION_PREFIX: char = '!';
const SPACE: u8 = b' ';
const ESCAPE: u8 = b'\\';
const WILDCARDS: [u8; 4] = [b'*', b'?', b'[', ESCAPE];

pub const IGNORE_FILE: &str = ".gitignore";

#[derive(Debug)]
pub struct Pattern {
    matcher: GlobMatcher,
    body: String,
    negated: bool,
    directory_only: bool,
    basename_only: bool,
}

fn trim_trailing_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == SPACE {
        let escapes = bytes[..end - 1]
            .iter()
            .rev()
            .take_while(|byte| **byte == ESCAPE)
            .count();
        if escapes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

fn compile(body: &str) -> Option<GlobMatcher> {
    GlobBuilder::new(body)
        .literal_separator(true)
        .backslash_escape(true)
        .build()
        .ok()
        .map(|glob| glob.compile_matcher())
}

fn required_basename(body: &str) -> Option<&[u8]> {
    let last = body.rsplit(PATH_SEPARATOR).next()?;
    (!last.is_empty() && !last.bytes().any(|byte| WILDCARDS.contains(&byte))).then_some(last.as_bytes())
}

impl Pattern {
    pub fn parse(line: &str) -> Option<Self> {
        let line = trim_trailing_spaces(line);
        if line.is_empty() || line.starts_with(COMMENT_PREFIX) {
            return None;
        }
        let (negated, body) = match line.strip_prefix(NEGATION_PREFIX) {
            Some(rest) => (true, rest),
            None => (false, line),
        };
        let (directory_only, body) = match body.strip_suffix(PATH_SEPARATOR) {
            Some(rest) => (true, rest),
            None => (false, body),
        };
        let basename_only = !body.contains(PATH_SEPARATOR);
        let body = body.strip_prefix(PATH_SEPARATOR).unwrap_or(body);
        if body.is_empty() {
            return None;
        }
        Some(Self {
            matcher: compile(body)?,
            body: body.to_string(),
            negated,
            directory_only,
            basename_only,
        })
    }

    pub(crate) fn required_basename(&self) -> Option<&[u8]> {
        required_basename(&self.body)
    }

    pub fn matches(&self, relative: &str, is_directory: bool) -> bool {
        self.matches_named(relative, basename(relative), is_directory)
    }

    pub(crate) fn matches_named(&self, relative: &str, name: &str, is_directory: bool) -> bool {
        if self.directory_only && !is_directory {
            return false;
        }
        self.matcher.is_match(match self.basename_only {
            true => name,
            false => relative,
        })
    }

    pub(crate) fn negated(&self) -> bool {
        self.negated
    }
}

#[derive(Debug)]
pub struct Layer {
    base: String,
    patterns: Vec<Pattern>,
    keyed: FxHashMap<Vec<u8>, Vec<usize>>,
    unkeyed: Vec<usize>,
}

impl Layer {
    pub fn load(base: &str, path: &Path) -> Option<Self> {
        let contents = fs::read_to_string(path).ok()?;
        let patterns: Vec<Pattern> = contents.lines().filter_map(Pattern::parse).collect();
        if patterns.is_empty() {
            return None;
        }
        let mut keyed: FxHashMap<Vec<u8>, Vec<usize>> = FxHashMap::default();
        let mut unkeyed = Vec::new();
        for (index, pattern) in patterns.iter().enumerate() {
            match pattern.required_basename() {
                Some(name) => keyed.entry(name.to_vec()).or_default().push(index),
                None => unkeyed.push(index),
            }
        }
        Some(Self {
            base: base.to_string(),
            patterns,
            keyed,
            unkeyed,
        })
    }

    pub fn decision(&self, relative: &str, is_directory: bool) -> Option<bool> {
        let relative = match self.base.is_empty() {
            true => relative,
            false => relative
                .strip_prefix(self.base.as_str())?
                .strip_prefix(PATH_SEPARATOR)?,
        };
        let name = basename(relative);
        let keyed = self.keyed.get(name.as_bytes()).map_or(&[][..], Vec::as_slice);
        let (mut keyed_at, mut unkeyed_at) = (keyed.len(), self.unkeyed.len());
        while keyed_at > 0 || unkeyed_at > 0 {
            let next = next_index(keyed, &self.unkeyed, &mut keyed_at, &mut unkeyed_at);
            let pattern = &self.patterns[next];
            if pattern.matches_named(relative, name, is_directory) {
                return Some(!pattern.negated());
            }
        }
        None
    }
}

fn next_index(keyed: &[usize], unkeyed: &[usize], keyed_at: &mut usize, unkeyed_at: &mut usize) -> usize {
    let take_keyed = *unkeyed_at == 0 || (*keyed_at > 0 && keyed[*keyed_at - 1] > unkeyed[*unkeyed_at - 1]);
    let (positions, at) = match take_keyed {
        true => (keyed, keyed_at),
        false => (unkeyed, unkeyed_at),
    };
    *at = at.saturating_sub(1);
    positions[*at]
}

pub fn is_ignored(layers: &[Layer], relative: &str, is_directory: bool) -> bool {
    layers
        .iter()
        .rev()
        .find_map(|layer| layer.decision(relative, is_directory))
        .unwrap_or(false)
}

pub fn ancestor_layers(root: &Path, prefix: &str) -> Vec<Layer> {
    let mut layers = Vec::new();
    let mut current = String::new();
    let mut directory = root.to_path_buf();
    while current != prefix {
        if let Some(layer) = Layer::load(&current, &directory.join(IGNORE_FILE)) {
            layers.push(layer);
        }
        let rest = prefix.strip_prefix(current.as_str()).unwrap_or(prefix);
        let rest = rest.strip_prefix(PATH_SEPARATOR).unwrap_or(rest);
        let Some(name) = rest.split(PATH_SEPARATOR).next().filter(|name| !name.is_empty()) else {
            break;
        };
        current = join_path(&current, name);
        directory = directory.join(name);
    }
    layers
}
