use std::path::Path;
use std::process::Command;

pub(crate) fn contains_word(words: &str, word: &str) -> bool {
    words.split_whitespace().any(|candidate| candidate == word)
}
pub(crate) fn git_stdout(root: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git").arg("-C").arg(root).args(arguments).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}
pub fn basename(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}
pub fn dirname(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(directory, _)| directory)
}
pub fn join(base: &str, reference: &str) -> String {
    if reference.starts_with('/') || base.is_empty() {
        return reference.to_string();
    }
    if base.ends_with('/') {
        return format!("{base}{reference}");
    }
    format!("{base}/{reference}")
}
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let absolute = path.starts_with('/');
    let parts = path.split('/').filter(|part| !part.is_empty() && *part != ".");
    let joined = collapsed(parts, absolute).join("/");
    match (absolute, path.starts_with("//") && !path.starts_with("///")) {
        (true, true) => format!("//{joined}"),
        (true, false) => format!("/{joined}"),
        (false, _) if joined.is_empty() => ".".to_string(),
        (false, _) => joined,
    }
}
fn collapsed<'a>(parts: impl Iterator<Item = &'a str>, absolute: bool) -> Vec<&'a str> {
    let mut components: Vec<&str> = Vec::new();
    for part in parts {
        if part != ".." {
            components.push(part);
        } else if matches!(components.last(), Some(last) if *last != "..") {
            components.pop();
        } else if !absolute {
            components.push(part);
        }
    }
    components
}
pub fn full_match(path: &str, pattern: &str) -> bool {
    let parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let pattern_parts: Vec<&str> = pattern.split('/').filter(|part| !part.is_empty()).collect();
    if pattern_parts == ["**"] {
        return true;
    }
    match_segments(&parts, &pattern_parts)
}
fn match_segments(parts: &[&str], pattern: &[&str]) -> bool {
    match pattern.split_first() {
        None => parts.is_empty(),
        Some((segment, rest)) if *segment == "**" => {
            if rest.is_empty() {
                return !parts.is_empty();
            }
            (0..=parts.len()).any(|index| match_segments(&parts[index..], rest))
        }
        Some((segment, rest)) => match parts.split_first() {
            Some((part, remaining)) if component_match(part, segment) => match_segments(remaining, rest),
            _ => false,
        },
    }
}
pub fn component_match(name: &str, pattern: &str) -> bool {
    wildcard_match(name.as_bytes(), pattern.as_bytes())
}
pub fn has_wildcard(pattern: &str) -> bool {
    pattern.contains(['*', '?', '['])
}
pub fn relative_display(full: &str, current: &str) -> String {
    if full == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    full.strip_prefix(&prefix).unwrap_or(full).to_string()
}
fn wildcard_match(name: &[u8], pattern: &[u8]) -> bool {
    let mut cursor = Cursor {
        name,
        pattern,
        name_index: 0,
        pattern_index: 0,
        star: None,
    };
    while cursor.name_index < name.len() {
        if cursor.matched() {
            continue;
        }
        if !cursor.backtrack() {
            return false;
        }
    }
    trailing_stars(pattern, cursor.pattern_index) == pattern.len()
}
struct Cursor<'a> {
    name: &'a [u8],
    pattern: &'a [u8],
    name_index: usize,
    pattern_index: usize,
    star: Option<(usize, usize)>,
}
impl Cursor<'_> {
    fn matched(&mut self) -> bool {
        let character = self.name[self.name_index];
        match self.pattern.get(self.pattern_index).copied() {
            Some(b'*') => {
                self.star = Some((self.pattern_index, self.name_index));
                self.pattern_index += 1;
                true
            }
            Some(b'?') => self.advance(),
            Some(b'[') => self.class(character),
            Some(literal) if literal == character => self.advance(),
            _ => false,
        }
    }
    fn advance(&mut self) -> bool {
        self.pattern_index += 1;
        self.name_index += 1;
        true
    }
    fn class(&mut self, character: u8) -> bool {
        let Some((covered, width)) = match_class(character, &self.pattern[self.pattern_index..]) else {
            return false;
        };
        if !covered {
            return false;
        }
        self.pattern_index += width;
        self.name_index += 1;
        true
    }
    fn backtrack(&mut self) -> bool {
        let Some((star_pattern, star_name)) = self.star else {
            return false;
        };
        self.pattern_index = star_pattern + 1;
        self.name_index = star_name + 1;
        self.star = Some((star_pattern, star_name + 1));
        true
    }
}
fn trailing_stars(pattern: &[u8], mut index: usize) -> usize {
    while pattern.get(index) == Some(&b'*') {
        index += 1;
    }
    index
}
fn match_class(character: u8, pattern: &[u8]) -> Option<(bool, usize)> {
    let mut index = 1;
    let mut matched = false;
    let mut first = true;
    let negated = pattern.get(index).is_some_and(|value| *value == b'!');
    if negated {
        index += 1;
    }
    while index < pattern.len() {
        if pattern[index] == b']' && !first {
            return Some((matched != negated, index + 1));
        }
        first = false;
        let (covered, width) = class_item(character, &pattern[index..]);
        matched |= covered;
        index += width;
    }
    None
}
fn class_item(character: u8, pattern: &[u8]) -> (bool, usize) {
    let low = pattern[0];
    if pattern.len() >= 3 && pattern[1] == b'-' && pattern[2] != b']' {
        return ((low..=pattern[2]).contains(&character), 3);
    }
    (low == character, 1)
}
