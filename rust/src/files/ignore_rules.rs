//! `.gitignore` pattern parsing and matching for in-process file listing.
//!
//! Patterns follow `gitignore(5)`: `#` comments, trailing spaces ignored unless
//! escaped, `!` re-inclusion, directory-only patterns, `/` anchoring, and the
//! three `**` forms. Literal patterns become a string comparison and wildcard
//! patterns a segment matcher, so listing never compiles a regular expression
//! (compilation dominated discovery time when the global ignore file had one).

use std::fs;
use std::path::Path;

use crate::files::paths::{basename, join_path};

const COMMENT_PREFIX: char = '#';
const NEGATION_PREFIX: char = '!';
const PATH_SEPARATOR: char = '/';
const ESCAPE_BYTE: u8 = b'\\';
pub const IGNORE_FILE: &str = ".gitignore";
const DIRECTORY_GLOB: &str = "**";
const CLOSE_CLASS: u8 = b']';
const OPEN_CLASS: u8 = b'[';
const NEGATED_CLASS: [u8; 2] = [b'!', b'^'];
const RANGE_SEPARATOR: u8 = b'-';

#[derive(Debug)]
enum Matcher {
    /// A pattern without wildcards, already unescaped.
    Literal(Vec<u8>),
    /// A pattern with wildcards, split into path segments.
    Glob(Glob),
}

/// A wildcard pattern pre-split into the segments it must match.
#[derive(Debug)]
struct Glob {
    segments: Vec<Segment>,
    /// Literal last segment, which any matching path must end with.
    tail: Option<Vec<u8>>,
}

#[derive(Debug)]
enum Segment {
    /// A `**` segment that also consumes the segments after it.
    AnySegments,
    /// A trailing `**`, which matches every remaining segment.
    Everything,
    /// One path segment with `*`, `?`, and `[...]` wildcards.
    Chars(Vec<u8>),
}

impl Glob {
    fn new(pattern: &str) -> Self {
        let mut segments: Vec<Segment> = pattern
            .split(PATH_SEPARATOR)
            .map(|segment| match segment == DIRECTORY_GLOB {
                true => Segment::AnySegments,
                false => Segment::Chars(segment.as_bytes().to_vec()),
            })
            .collect();
        if segments
            .last()
            .is_some_and(|segment| matches!(segment, Segment::AnySegments))
        {
            segments.pop();
            segments.push(Segment::Everything);
        }
        let tail = match segments.last() {
            Some(Segment::Chars(chars)) => literal_bytes(chars),
            _ => None,
        };
        Self { segments, tail }
    }

    /// Matches a whole path, where `**` crosses separators and `*` does not.
    fn matches(&self, text: &str) -> bool {
        if let Some(tail) = self.tail.as_deref() {
            let bytes = text.as_bytes();
            let start = bytes
                .iter()
                .rposition(|byte| *byte == PATH_SEPARATOR as u8)
                .map_or(0, |index| index + 1);
            if &bytes[start..] != tail {
                return false;
            }
        }
        match_segments(&self.segments, text.as_bytes())
    }
}

/// Matches `segments` against the path held in `text`, one segment at a time.
///
/// Recursion only happens on `/` boundaries, so no per-call allocation is
/// needed even for `**` segments.
fn match_segments(segments: &[Segment], text: &[u8]) -> bool {
    let Some((segment, rest)) = segments.split_first() else {
        return text.is_empty();
    };
    match segment {
        Segment::Everything => !text.is_empty(),
        Segment::AnySegments => {
            let mut start = 0usize;
            loop {
                if match_segments(rest, &text[start..]) {
                    return true;
                }
                match text
                    .get(start..)
                    .and_then(|tail| tail.iter().position(|byte| *byte == PATH_SEPARATOR as u8))
                {
                    Some(offset) => start += offset + 1,
                    None => return false,
                }
            }
        }
        Segment::Chars(pattern) => {
            let end = text
                .iter()
                .position(|byte| *byte == PATH_SEPARATOR as u8)
                .unwrap_or(text.len());
            if !segment_matches(pattern, &text[..end]) {
                return false;
            }
            match end == text.len() {
                true => rest.is_empty(),
                false => match_segments(rest, &text[end + 1..]),
            }
        }
    }
}

/// Glob matching within one path segment, with star backtracking.
fn segment_matches(pattern: &[u8], text: &[u8]) -> bool {
    let (mut index, mut position) = (0usize, 0usize);
    let (mut star_index, mut star_position) = (usize::MAX, 0usize);
    loop {
        if index == pattern.len() {
            if position == text.len() {
                return true;
            }
        } else {
            match pattern[index] {
                b'*' => {
                    while pattern.get(index) == Some(&b'*') {
                        index += 1;
                    }
                    if index == pattern.len() {
                        return true;
                    }
                    star_index = index;
                    star_position = position;
                    continue;
                }
                b'?' if position < text.len() => {
                    index += 1;
                    position += 1;
                    continue;
                }
                OPEN_CLASS if position < text.len() => {
                    if let Some((true, next)) = class_match(pattern, index, text[position]) {
                        index = next;
                        position += 1;
                        continue;
                    }
                }
                ESCAPE_BYTE if index + 1 < pattern.len() => {
                    if position < text.len() && pattern[index + 1] == text[position] {
                        index += 2;
                        position += 1;
                        continue;
                    }
                }
                literal => {
                    if position < text.len() && literal == text[position] {
                        index += 1;
                        position += 1;
                        continue;
                    }
                }
            }
        }
        if star_index == usize::MAX || star_position >= text.len() {
            return false;
        }
        star_position += 1;
        position = star_position;
        index = star_index;
    }
}

/// Matches a `[...]` class at `start`, returning whether it matched and the
/// index after it. `None` means the class is unterminated.
fn class_match(pattern: &[u8], start: usize, character: u8) -> Option<(bool, usize)> {
    let mut index = start + 1;
    let negated = pattern.get(index).is_some_and(|byte| NEGATED_CLASS.contains(byte));
    if negated {
        index += 1;
    }
    let mut matched = false;
    let mut first = true;
    while let Some(current) = pattern.get(index).copied() {
        if current == CLOSE_CLASS && !first {
            return Some((matched != negated, index + 1));
        }
        first = false;
        let low = match current {
            ESCAPE_BYTE => {
                index += 1;
                *pattern.get(index)?
            }
            _ => current,
        };
        index += 1;
        if pattern.get(index) == Some(&RANGE_SEPARATOR)
            && pattern.get(index + 1).is_some_and(|next| *next != CLOSE_CLASS)
        {
            index += 1;
            let high = match pattern.get(index).copied() {
                Some(ESCAPE_BYTE) => {
                    index += 1;
                    *pattern.get(index)?
                }
                Some(high) => high,
                None => return None,
            };
            index += 1;
            if low <= character && character <= high {
                matched = true;
            }
        } else if low == character {
            matched = true;
        }
    }
    None
}

#[derive(Debug)]
pub struct Pattern {
    matcher: Matcher,
    negated: bool,
    directory_only: bool,
    basename_only: bool,
}

impl Pattern {
    /// Parses one `.gitignore` line, or `None` when it matches nothing.
    pub fn parse(line: &str) -> Option<Self> {
        if line.is_empty() || line.starts_with(COMMENT_PREFIX) {
            return None;
        }
        let line = trim_trailing_spaces(line);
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
        let matcher = match literal_bytes(body.as_bytes()) {
            Some(literal) => Matcher::Literal(literal),
            None => Matcher::Glob(Glob::new(body)),
        };
        Some(Self {
            matcher,
            negated,
            directory_only,
            basename_only,
        })
    }

    /// Whether this pattern selects `relative`, which is relative to the
    /// directory holding the ignore file.
    pub fn matches(&self, relative: &str, is_directory: bool) -> bool {
        if self.directory_only && !is_directory {
            return false;
        }
        let subject = if self.basename_only {
            basename(relative)
        } else {
            relative
        };
        match &self.matcher {
            Matcher::Literal(literal) => subject.as_bytes() == literal.as_slice(),
            Matcher::Glob(glob) => glob.matches(subject),
        }
    }
}

/// One ignore file: its directory, and its patterns in file order.
#[derive(Debug)]
pub struct Layer {
    base: String,
    patterns: Vec<Pattern>,
}

impl Layer {
    /// Loads `path` as the ignore file for `base` (empty for the root).
    ///
    /// Returns `None` for missing, unreadable, or pattern-free files.
    pub fn load(base: &str, path: &Path) -> Option<Self> {
        let contents = fs::read_to_string(path).ok()?;
        let patterns: Vec<Pattern> = contents.lines().filter_map(Pattern::parse).collect();
        if patterns.is_empty() {
            return None;
        }
        Some(Self {
            base: base.to_string(),
            patterns,
        })
    }

    /// The last matching pattern in this file, as `ignored` (`Some(true)`) or
    /// re-included (`Some(false)`).
    pub fn decision(&self, relative: &str, is_directory: bool) -> Option<bool> {
        let relative = match self.base.is_empty() {
            true => relative,
            false => {
                let rest = relative.strip_prefix(self.base.as_str())?;
                rest.strip_prefix(PATH_SEPARATOR)?
            }
        };
        self.patterns
            .iter()
            .rev()
            .find(|pattern| pattern.matches(relative, is_directory))
            .map(|pattern| !pattern.negated)
    }
}

/// Highest-priority-first evaluation across all applicable ignore files.
///
/// `layers` is ordered lowest priority first (global excludes, `info/exclude`,
/// then `.gitignore` files from the root downwards), so it is walked backwards.
pub fn is_ignored(layers: &[Layer], relative: &str, is_directory: bool) -> bool {
    layers
        .iter()
        .rev()
        .find_map(|layer| layer.decision(relative, is_directory))
        .unwrap_or(false)
}

/// Loads `.gitignore` files for the ancestors of `prefix`, root included.
///
/// `prefix` is the directory being listed relative to the repository root, so
/// ignore files above it still apply even though they are not walked. The
/// prefix's own `.gitignore` is loaded by the walk itself.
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
        let name = rest.split(PATH_SEPARATOR).next().unwrap_or_default();
        if name.is_empty() {
            break;
        }
        current = if current.is_empty() {
            name.to_string()
        } else {
            join_path(&current, name)
        };
        directory = directory.join(name);
    }
    layers
}

fn trim_trailing_spaces(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut end = bytes.len();
    while end > 0 && bytes[end - 1] == b' ' {
        let mut escapes = 0;
        let mut index = end - 1;
        while index > 0 && bytes[index - 1] == b'\\' {
            escapes += 1;
            index -= 1;
        }
        if escapes % 2 == 1 {
            break;
        }
        end -= 1;
    }
    &line[..end]
}

/// The pattern with escapes resolved, or `None` when it has wildcards.
fn literal_bytes(pattern: &[u8]) -> Option<Vec<u8>> {
    let mut literal = Vec::with_capacity(pattern.len());
    let mut index = 0usize;
    while let Some(byte) = pattern.get(index).copied() {
        match byte {
            ESCAPE_BYTE => {
                index += 1;
                literal.push(*pattern.get(index)?);
            }
            b'*' | b'?' | OPEN_CLASS => return None,
            _ => literal.push(byte),
        }
        index += 1;
    }
    Some(literal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::test_support::TempDir;

    fn matches(pattern: &str, relative: &str, is_directory: bool) -> bool {
        Pattern::parse(pattern)
            .expect("pattern")
            .matches(relative, is_directory)
    }

    #[test]
    fn literal_and_wildcard_patterns_match_whole_segments() {
        assert!(matches("*.log", "nested/deep.log", false));
        assert!(!matches("*.log", "nested/deep.logs", false));
        assert!(matches("dist/", "dist", true));
        assert!(!matches("dist/", "dist", false));
        assert!(matches("/top.py", "top.py", false));
        assert!(!matches("/top.py", "nested/top.py", false));
        assert!(matches("sub/anchored.py", "sub/anchored.py", false));
        assert!(!matches("sub/anchored.py", "other/sub/anchored.py", false));
        assert!(matches("docs/*.md", "docs/readme.md", false));
        assert!(!matches("docs/*.md", "docs/nested/readme.md", false));
        assert!(matches("a/**/mid.py", "a/b/c/mid.py", false));
        assert!(matches("a/**/mid.py", "a/mid.py", false));
        assert!(matches("**/deep.py", "deep.py", false));
        assert!(matches("**/deep.py", "a/b/deep.py", false));
        assert!(matches("docs/**", "docs/a/b.md", false));
        assert!(!matches("docs/**", "docs", true));
        assert!(matches("a?c.py", "abc.py", false));
        assert!(!matches("a?c.py", "a/c.py", false));
        assert!(matches("a[b-d]e.py", "ace.py", false));
        assert!(!matches("a[b-d]e.py", "aee.py", false));
        assert!(matches("a[!b]e.py", "ace.py", false));
        assert!(!matches("a[!b]e.py", "abe.py", false));
        assert!(matches("a[^b]e.py", "ace.py", false));
        assert!(!matches("a[^b]e.py", "abe.py", false));
        assert!(matches("*", "anything.py", false));
        assert!(matches("*", "nested/anything.py", false));
        assert!(!matches("nested/*", "nested/a/b.py", false));
        assert!(matches("nested/*", "nested/a.py", false));
    }

    #[test]
    fn wildcard_segments_match_like_git() {
        assert!(matches("wild*/x.py", "wildcard/x.py", false));
        assert!(matches("wild*/x.py", "wild/x.py", false));
        assert!(matches("ab**cd.py", "abcd.py", false));
        assert!(matches("ab**cd.py", "abxyzcd.py", false));
        assert!(matches("a*b*c.py", "axxbyyc.py", false));
        assert!(!matches("a*b*c.py", "axxbyy.py", false));
        assert!(matches("*.py", ".hidden.py", false));
        assert!(matches("[abc].py", "b.py", false));
        assert!(!matches("[abc].py", "d.py", false));
    }

    #[test]
    fn comments_negations_and_escapes_follow_gitignore_rules() {
        assert!(Pattern::parse("# comment").is_none());
        assert!(Pattern::parse("").is_none());
        assert!(Pattern::parse("/").is_none());
        let negated = Pattern::parse("!keep.log").expect("negated");
        assert!(negated.negated);
        assert!(negated.matches("keep.log", false));
        assert!(matches("trailing   ", "trailing", false));
        assert!(matches("my\\ file.py", "my file.py", false));
        assert!(matches("\\!bang.py", "!bang.py", false));
        assert!(matches("star\\*literal.py", "star*literal.py", false));
    }

    #[test]
    fn layers_apply_in_priority_order() {
        let temp = TempDir::new("ignore-layers");
        temp.write("root-ignore", "*.log\n!keep.log\n");
        let root = Layer::load("", &temp.path().join("root-ignore")).expect("root layer");
        assert_eq!(root.decision("a.log", false), Some(true));
        assert_eq!(root.decision("keep.log", false), Some(false));
        assert_eq!(root.decision("nested/keep.log", false), Some(false));
        assert_eq!(root.decision("a.py", false), None);

        temp.write("nested/.gitignore", "keep.log\n");
        let nested = Layer::load("nested", &temp.path().join("nested/.gitignore")).expect("nested layer");
        assert_eq!(nested.decision("nested/keep.log", false), Some(true));
        assert_eq!(nested.decision("keep.log", false), None);
        assert_eq!(nested.decision("other/keep.log", false), None);

        let layers = vec![root, nested];
        assert!(is_ignored(&layers, "nested/keep.log", false));
        assert!(!is_ignored(&layers, "keep.log", false));
    }

    #[test]
    fn ancestor_layers_cover_every_directory_above_the_prefix() {
        let temp = TempDir::new("ignore-ancestors");
        temp.write(".gitignore", "root.log\n");
        temp.write("a/.gitignore", "a.log\n");
        temp.write("a/b/.gitignore", "b.log\n");
        let layers = ancestor_layers(temp.path(), "a/b");
        assert_eq!(layers.len(), 2);
        assert!(is_ignored(&layers, "root.log", false));
        assert!(is_ignored(&layers, "a/a.log", false));
        assert!(!is_ignored(&layers, "a/b/b.log", false));
        assert!(ancestor_layers(temp.path(), "").is_empty());
    }
}
