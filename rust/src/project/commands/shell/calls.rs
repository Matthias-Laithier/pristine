use std::sync::LazyLock;

use regex::Regex;

use super::{call_words, is_operator, program_name, words_of};

const SWALLOW_FALLBACKS: &[&str] = &["true", ":"];
const MAKE_PREFIX_CHARS: &[char] = &['@', '-', '+'];
static GUARDED_COMMAND: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r#"^"?\$\$(.+)"?$"#).ok());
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
pub fn program_calls(command: &str, programs: &[&str]) -> Vec<(String, Vec<String>)> {
    unescaped_segments(command)
        .into_iter()
        .flat_map(|words| call_words(&words))
        .filter(|(name, _)| programs.contains(&name.as_str()))
        .collect()
}
pub fn guarded_program_calls(command: &str, programs: &[&str]) -> Vec<(String, Vec<String>)> {
    if !command.contains("$$(") {
        return Vec::new();
    }
    let words = words_of(command);
    if words.len() != 3 || words[0] != "test" || words[1] != "-z" {
        return Vec::new();
    }
    let Some(body) = guarded_body(&words[2]) else {
        return Vec::new();
    };
    program_calls(body, programs)
}
fn guarded_body(word: &str) -> Option<&str> {
    let pattern = LazyLock::force(&GUARDED_COMMAND).as_ref()?;
    let found = pattern.captures(word)?;
    found.get(1).map(|body| body.as_str())
}
fn strip_make_prefix(command: &str) -> (&str, bool) {
    let stripped = command.trim_start();
    let bytes = stripped.as_bytes();
    let mut index = 0;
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
#[derive(Default)]
struct Segment {
    words: Vec<String>,
    operator: String,
}
fn split_segments(words: Vec<String>) -> Vec<Segment> {
    let mut segments: Vec<Segment> = Vec::new();
    let mut current = Segment {
        words: Vec::new(),
        operator: String::new(),
    };
    for word in words {
        if is_operator(&word) {
            current.operator = word;
            segments.push(std::mem::take(&mut current));
            continue;
        }
        current.words.push(word);
    }
    segments.push(current);
    segments
}
fn keeps_segment(segments: &[Segment], index: usize, segment: &Segment) -> bool {
    if segment.words.is_empty() {
        return false;
    }
    if segment.operator != "||" {
        return true;
    }
    let next: &[String] = segments.get(index + 1).map_or(&[], |next| next.words.as_slice());
    !is_swallow_fallback(next)
}
fn unescaped_segments(command: &str) -> Vec<Vec<String>> {
    let (cleaned, ignores_exit) = strip_make_prefix(command);
    if ignores_exit {
        return Vec::new();
    }
    let segments = split_segments(words_of(cleaned));
    segments
        .iter()
        .enumerate()
        .filter(|(index, segment)| keeps_segment(&segments, *index, segment))
        .map(|(_, segment)| segment.words.clone())
        .collect()
}
