pub fn split_top_level(text: &str, separator: char, delta: fn(&str, usize, char) -> i32) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (index, ch) in text.char_indices() {
        depth += delta(text, index, ch);
        if ch == separator && depth == 0 {
            parts.push(&text[start..index]);
            start = index + ch.len_utf8();
        }
    }
    parts.push(&text[start..]);
    parts
}

pub fn matching_outer_parens(text: &str, delta: fn(&str, usize, char) -> i32) -> bool {
    if text.len() < 2 || !text.starts_with('(') || !text.ends_with(')') {
        return false;
    }
    let mut depth = 0i32;
    for (index, ch) in text[..text.len() - 1].char_indices() {
        depth += delta(text, index, ch);
        if depth <= 0 {
            return false;
        }
    }
    depth == 1
}

pub fn strip_outer_pairs(mut text: &str, mut matches: impl FnMut(&str) -> bool) -> &str {
    while matches(text) {
        text = &text[1..text.len() - 1];
    }
    text
}
