const SAFE_PREFIXES: &[&str] = &["has", "is", "redact", "mask", "sanitize", "scrub"];
pub(super) const MIN_PAIR_WORDS: usize = 2;

fn push_word(chars: &[char], start: usize, end: usize, words: &mut Vec<String>) {
    let word: String = chars[start..end].iter().collect();
    words.push(if chars[start].is_ascii_uppercase() {
        word.to_lowercase()
    } else {
        word
    });
}

fn scan_word(chars: &[char], start: usize) -> usize {
    let mut end = start + 1;
    if chars[start].is_ascii_uppercase() {
        while end < chars.len() && chars[end].is_ascii_uppercase() {
            end += 1;
        }
        if end == chars.len() || !chars[end].is_ascii_lowercase() {
            return end;
        }
        if end - start >= 2 {
            return end - 1;
        }
    }
    let lowercase = !chars[start].is_ascii_digit();
    while end < chars.len()
        && if lowercase {
            chars[end].is_ascii_lowercase()
        } else {
            chars[end].is_ascii_digit()
        }
    {
        end += 1;
    }
    end
}

pub(super) fn split_identifier_words(name: &str) -> Vec<String> {
    let chars: Vec<char> = name.chars().collect();
    let mut words = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        if !chars[index].is_ascii_alphanumeric() {
            index += 1;
            continue;
        }
        let end = scan_word(&chars, index);
        push_word(&chars, index, end, &mut words);
        index = end;
    }
    words
}

pub(super) fn last_word_is(words: &[String], candidates: &[&str]) -> bool {
    words.last().is_some_and(|last| candidates.contains(&last.as_str()))
}

pub(super) fn last_pair_is(words: &[String], pairs: &[(&str, &str)]) -> bool {
    if words.len() < MIN_PAIR_WORDS {
        return false;
    }
    let pair = (words[words.len() - 2].as_str(), words[words.len() - 1].as_str());
    pairs.contains(&pair)
}

pub(super) fn safe_first_word(words: &[String]) -> bool {
    words
        .first()
        .is_some_and(|first| SAFE_PREFIXES.contains(&first.as_str()))
}
