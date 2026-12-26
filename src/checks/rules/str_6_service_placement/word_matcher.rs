use aho_corasick::{AhoCorasick, Match, MatchKind};

pub(super) struct WordMatcher {
    ac: AhoCorasick,
    bounds: Vec<(bool, bool)>,
    overlapping: bool,
}

impl WordMatcher {
    pub(super) fn new(patterns: &[(&str, bool, bool)]) -> Option<Self> {
        let overlapping = has_overlap_risk(patterns);
        let match_kind = if overlapping {
            MatchKind::Standard
        } else {
            MatchKind::LeftmostLongest
        };
        let words: Vec<&str> = patterns.iter().map(|(pattern, _, _)| *pattern).collect();
        let ac = AhoCorasick::builder().match_kind(match_kind).build(&words).ok()?;
        let bounds = patterns.iter().map(|(_, lead, trail)| (*lead, *trail)).collect();
        Some(Self {
            ac,
            bounds,
            overlapping,
        })
    }

    pub(super) fn is_match(&self, text: &str) -> bool {
        if self.overlapping {
            self.ac.find_overlapping_iter(text).any(|mat| self.valid(text, mat))
        } else {
            self.ac.find_iter(text).any(|mat| self.valid(text, mat))
        }
    }

    fn valid(&self, text: &str, mat: Match) -> bool {
        let (lead, trail) = self.bounds[mat.pattern().as_usize()];
        (!lead || !is_left_word_char(text, mat.start())) && (!trail || !is_right_word_char(text, mat.end()))
    }
}

fn has_overlap_risk(patterns: &[(&str, bool, bool)]) -> bool {
    patterns.iter().enumerate().any(|(i, &(a, _, a_trail))| {
        patterns.iter().enumerate().any(|(j, &(b, b_lead, _))| {
            i != j && (!a_trail || !b_lead) && shares_suffix_prefix(a.as_bytes(), b.as_bytes())
        })
    })
}

fn shares_suffix_prefix(a: &[u8], b: &[u8]) -> bool {
    let limit = a.len().min(b.len());
    (1..limit).any(|len| a[a.len() - len..] == b[..len])
}

#[inline]
fn is_left_word_char(text: &str, start: usize) -> bool {
    let Some(&byte) = start.checked_sub(1).and_then(|idx| text.as_bytes().get(idx)) else {
        return false;
    };
    if byte.is_ascii() {
        return byte.is_ascii_alphanumeric() || byte == b'_';
    }
    text[..start]
        .chars()
        .next_back()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}

#[inline]
fn is_right_word_char(text: &str, end: usize) -> bool {
    let Some(&byte) = text.as_bytes().get(end) else {
        return false;
    };
    if byte.is_ascii() {
        return byte.is_ascii_alphanumeric() || byte == b'_';
    }
    text[end..]
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}
