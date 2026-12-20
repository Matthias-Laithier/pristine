use regex::Regex;

use super::segment::glob_translate_into;

#[derive(Debug, Clone)]
pub struct ExcludeMatcher {
    regex: Option<Regex>,
}

impl ExcludeMatcher {
    pub fn is_match(&self, path: &str) -> bool {
        self.regex.as_ref().is_some_and(|regex| regex.is_match(path))
    }

    pub fn pattern(&self) -> Option<&str> {
        self.regex.as_ref().map(Regex::as_str)
    }
}

pub fn glob_translate(pattern: &str) -> String {
    let mut translated = String::new();
    glob_translate_into(pattern, &mut translated);
    format!("(?s:{translated})\\z")
}

pub fn exclude_matcher(patterns: &[String]) -> ExcludeMatcher {
    let cleaned: Vec<&str> = patterns
        .iter()
        .map(|pattern| pattern.trim_end_matches('/'))
        .filter(|pattern| !pattern.is_empty())
        .collect();
    if cleaned.is_empty() {
        return ExcludeMatcher { regex: None };
    }
    let mut variants: Vec<String> = Vec::with_capacity(cleaned.len() * 2);
    for pattern in cleaned {
        variants.push(glob_translate(pattern));
        variants.push(glob_translate(&format!("{pattern}/**")));
    }
    ExcludeMatcher {
        regex: Regex::new(&format!(r"\A(?:{})", variants.join("|"))).ok(),
    }
}

pub fn is_excluded(shown_path: &str, patterns: &[String]) -> bool {
    exclude_matcher(patterns).is_match(shown_path)
}
