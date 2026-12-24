use aho_corasick::AhoCorasick;

pub(super) struct WordMatcher {
    ac: AhoCorasick,
    bounds: Vec<(bool, bool)>,
}

impl WordMatcher {
    pub(super) fn new(patterns: &[(&str, bool, bool)]) -> Option<Self> {
        let ac = AhoCorasick::new(patterns.iter().map(|(pattern, _, _)| *pattern)).ok()?;
        let bounds = patterns.iter().map(|(_, lead, trail)| (*lead, *trail)).collect();
        Some(Self { ac, bounds })
    }

    pub(super) fn is_match(&self, text: &str) -> bool {
        self.ac.find_overlapping_iter(text).any(|mat| {
            let (lead, trail) = self.bounds[mat.pattern().as_usize()];
            let left_ok = !lead || !is_word_char(text[..mat.start()].chars().next_back());
            let right_ok = !trail || !is_word_char(text[mat.end()..].chars().next());
            left_ok && right_ok
        })
    }
}

fn is_word_char(ch: Option<char>) -> bool {
    ch.is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
}
