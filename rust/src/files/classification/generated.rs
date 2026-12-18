use std::path::Path;

use crate::files::paths::{python_name, python_suffix};

use super::consts::{
    GENERATED_MARKER_LINES, GENERATOR_FIRST_LINE_MARKERS, GENERATOR_MARKERS, MINIFIED_LINE_LENGTH,
    MINIFIED_NAME_ENDINGS, MINIFIED_SNIFF_LINES, PROSE_MARKER_LINES, PROSE_PRONE_MARKERS, SCRIPT_SUFFIX_SET,
};
use super::markers::{find_marker, lowered, marker_search};

fn line_is_generated(line: &str, index: usize) -> bool {
    GENERATOR_MARKERS.iter().any(|marker| marker_search(line, marker))
        || (index < PROSE_MARKER_LINES && PROSE_PRONE_MARKERS.iter().any(|marker| marker_search(line, marker)))
}

pub fn is_generated(text: &str) -> bool {
    let mut first_line = "";
    for (index, line) in text.split('\n').take(GENERATED_MARKER_LINES).enumerate() {
        let line = line.trim_end_matches('\r');
        if index == 0 {
            first_line = line;
        }
        if line_is_generated(line, index) {
            return true;
        }
    }
    GENERATOR_FIRST_LINE_MARKERS
        .iter()
        .any(|marker| find_marker(first_line.as_bytes(), marker.as_bytes(), 0).is_some())
}

pub fn is_minified(path: &Path, text: &str) -> bool {
    let path_text = path.to_string_lossy();
    let name = python_name(&path_text);
    let name_lower = lowered(name);
    if MINIFIED_NAME_ENDINGS.iter().any(|ending| name_lower.ends_with(ending)) {
        return true;
    }
    let script = SCRIPT_SUFFIX_SET.contains(lowered(python_suffix(name)).as_ref());
    let long_line = |line: &str| line.len() > MINIFIED_LINE_LENGTH && line.chars().count() > MINIFIED_LINE_LENGTH;
    script && text.split('\n').take(MINIFIED_SNIFF_LINES).any(long_line)
}
