//! POSIX path helpers and glob matching used by project inspection.

use std::sync::LazyLock;

use regex::Regex;

static WILDCARD_CHARS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[*?\[]").expect("valid regex"));

/// Last path component, or the whole path when it has no separator.
pub fn basename(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[index + 1..],
        None => path,
    }
}

/// Directory part of a POSIX path, without a trailing separator.
pub fn dirname(path: &str) -> &str {
    match path.rfind('/') {
        Some(index) => &path[..index],
        None => "",
    }
}

/// Join a reference onto a base directory following `posixpath.join` rules.
pub fn join(base: &str, reference: &str) -> String {
    if reference.starts_with('/') || base.is_empty() {
        return reference.to_string();
    }
    if base.ends_with('/') {
        return format!("{base}{reference}");
    }
    format!("{base}/{reference}")
}

/// Collapse `//`, `.` and `..` components following `posixpath.normpath` rules.
pub fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_string();
    }
    let absolute = path.starts_with('/');
    let double_leading = path.starts_with("//") && !path.starts_with("///");
    let mut components: Vec<&str> = Vec::new();
    for component in path.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                if components.last().is_some_and(|last| *last != "..") {
                    components.pop();
                } else if !absolute {
                    components.push("..");
                }
            }
            other => components.push(other),
        }
    }
    let joined = components.join("/");
    if absolute {
        if joined.is_empty() {
            if double_leading {
                "//".to_string()
            } else {
                "/".to_string()
            }
        } else if double_leading {
            format!("//{joined}")
        } else {
            format!("/{joined}")
        }
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// `PurePath.full_match` for slash-separated paths: `**` spans any components.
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

/// Shell-style wildcard match over one path component or file name.
pub fn component_match(name: &str, pattern: &str) -> bool {
    wildcard_match(name.as_bytes(), pattern.as_bytes())
}

fn wildcard_match(name: &[u8], pattern: &[u8]) -> bool {
    let mut name_index = 0;
    let mut pattern_index = 0;
    let mut star: Option<(usize, usize)> = None;
    while name_index < name.len() {
        if pattern_index < pattern.len() {
            match pattern[pattern_index] {
                b'*' => {
                    star = Some((pattern_index, name_index));
                    pattern_index += 1;
                    continue;
                }
                b'?' => {
                    pattern_index += 1;
                    name_index += 1;
                    continue;
                }
                b'[' => {
                    if let Some((matched, next)) = match_class(name[name_index], &pattern[pattern_index..]) {
                        if matched {
                            pattern_index += next;
                            name_index += 1;
                            continue;
                        }
                    }
                }
                literal => {
                    if literal == name[name_index] {
                        pattern_index += 1;
                        name_index += 1;
                        continue;
                    }
                }
            }
        }
        match star {
            Some((star_pattern, star_name)) => {
                pattern_index = star_pattern + 1;
                name_index = star_name + 1;
                star = Some((star_pattern, star_name + 1));
            }
            None => return false,
        }
    }
    while pattern_index < pattern.len() && pattern[pattern_index] == b'*' {
        pattern_index += 1;
    }
    pattern_index == pattern.len()
}

/// Match one character against a `[...]` class starting at `pattern[0] == b'['`.
fn match_class(character: u8, pattern: &[u8]) -> Option<(bool, usize)> {
    let mut index = 1;
    let negated = pattern.get(index).is_some_and(|value| *value == b'!');
    if negated {
        index += 1;
    }
    let mut matched = false;
    let mut first = true;
    while index < pattern.len() {
        if pattern[index] == b']' && !first {
            return Some((matched != negated, index + 1));
        }
        first = false;
        let low = pattern[index];
        if index + 2 < pattern.len() && pattern[index + 1] == b'-' && pattern[index + 2] != b']' {
            let high = pattern[index + 2];
            if (low..=high).contains(&character) {
                matched = true;
            }
            index += 3;
            continue;
        }
        if low == character {
            matched = true;
        }
        index += 1;
    }
    None
}

/// True when the pattern contains wildcard characters.
pub fn has_wildcard(pattern: &str) -> bool {
    WILDCARD_CHARS.is_match(pattern)
}

/// Path shown relative to `current`, matching `pristine.files.discovery.relative_to`.
pub fn relative_display(full: &str, current: &str) -> String {
    if full == current {
        return ".".to_string();
    }
    let prefix = format!("{}/", current.trim_end_matches('/'));
    full.strip_prefix(&prefix).unwrap_or(full).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normpath_collapses_components() {
        assert_eq!(normpath("./config/../x"), "x");
        assert_eq!(normpath("../outside.toml"), "../outside.toml");
        assert_eq!(normpath("a//b/"), "a/b");
        assert_eq!(normpath("."), ".");
        assert_eq!(normpath("/a/../../b"), "/b");
    }

    #[test]
    fn full_match_handles_double_star() {
        assert!(full_match("src/domain/order.py", "src/domain/**"));
        assert!(!full_match("src/features/auth/login.py", "src/features/*"));
        assert!(full_match("src/features/auth/login.py", "src/features/*/**"));
        assert!(!full_match("src/features/auth/login.py", "src/features/*/x"));
        assert!(!full_match("src", "src/**"));
        assert!(full_match("src/missing/anything.py", "src/missing/**"));
        assert!(full_match("a/b/c", "a/**/c"));
        assert!(full_match("a/b/c", "a/*/c"));
        assert!(full_match("file.py", "**/*.py"));
    }

    #[test]
    fn component_match_supports_wildcards() {
        assert!(component_match(".prettierrc", ".prettierrc*"));
        assert!(component_match("eslint.config.mjs", "eslint.config.*"));
        assert!(!component_match("eslint.config.mjs", ".eslintrc*"));
        assert!(component_match("style.tsx", "*.tsx"));
        assert!(component_match("a.ts", "*.[tj]s"));
    }
}
