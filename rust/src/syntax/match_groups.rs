use regex::Captures;

pub fn group_text<'hash>(captures: &Captures<'hash>, group: &str) -> Option<&'hash str> {
    captures.name(group).map(|found| found.as_str())
}

pub fn group_text_at<'hash>(captures: &Captures<'hash>, group: usize) -> Option<&'hash str> {
    captures.get(group).map(|found| found.as_str())
}
