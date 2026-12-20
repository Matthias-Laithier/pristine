use rustc_hash::FxHashMap;

pub fn qualified_callee(callee: &str, bindings: &FxHashMap<String, String>) -> Option<String> {
    let (head, dot, rest) = match callee.split_once('.') {
        Some((head, rest)) => (head, ".", rest),
        None => (callee, "", ""),
    };
    let base = bindings.get(head)?;
    if dot.is_empty() && head.is_ascii() && is_python_identifier(head) {
        return Some(base.clone());
    }
    valid_callee(callee).then(|| format!("{base}{dot}{rest}"))
}

fn is_python_identifier(text: &str) -> bool {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) if first == '_' || first.is_alphabetic() => {}
        _ => return false,
    }
    chars.all(|ch| ch == '_' || ch.is_alphanumeric())
}

fn valid_callee(text: &str) -> bool {
    let (body, tail) = match text.split_once("().") {
        Some((body, tail)) => (body, Some(tail)),
        None => (text, None),
    };
    valid_dotted_head(body) && tail.is_none_or(valid_word)
}

fn valid_dotted_head(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_') && chars.all(|ch| ch.is_alphanumeric() || ch == '_' || ch == '.')
}

fn valid_word(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
}
