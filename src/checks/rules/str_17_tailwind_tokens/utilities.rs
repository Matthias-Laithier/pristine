use super::{
    BG_NON_COLOR_EXACT, BG_NON_COLOR_PREFIXES_TEXT, CHECK_ID, EXACT_CONFLICT_GROUPS, EXEMPT_SCALE_PREFIXES,
    EXEMPT_SCALE_VALUES, Finding, MAGIC_SCALE_PATTERN, MAX_PARTS, MIN_PAIR, MIN_TWO_PART, RAW_COLOR_PATTERN,
    ROUNDED_SIZES, SCALE_PREFIXES, SINGLE_PREFIX_GROUPS, Severity, TWO_PART_GROUPS,
};
pub(super) fn finding(path: &str, line: usize, message: String) -> Finding {
    Finding::code(path.to_string(), line, CHECK_ID, Severity::Error, message)
}

pub(super) fn split_variant(token: &str) -> (&str, &str) {
    let mut depth = 0i32;
    let mut last_colon = None;
    for (index, character) in token.char_indices() {
        match character {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            ':' if depth == 0 => last_colon = Some(index),
            _ => {}
        }
    }
    match last_colon {
        Some(index) => token.split_at(index + 1),
        None => ("", token),
    }
}

pub(super) fn two_part_conflict(parts: &[&str], base: &str) -> Option<&'static str> {
    let two_part = if parts.len() >= MIN_TWO_PART {
        format!("{}-{}", parts[0], parts[1])
    } else {
        base.to_string()
    };
    TWO_PART_GROUPS.get(two_part.as_str()).copied()
}

pub(super) fn special_conflict(head: &str, rest: &str) -> Option<&'static str> {
    let is_round = head == "rounded" && (ROUNDED_SIZES.contains(rest) || rest.starts_with('['));
    let is_bg = head == "bg"
        && !rest.is_empty()
        && !BG_NON_COLOR_EXACT.contains(rest)
        && !BG_NON_COLOR_PREFIXES_TEXT
            .split_whitespace()
            .any(|prefix| rest.starts_with(prefix));
    if is_round {
        Some("rounded")
    } else if is_bg {
        Some("bg-color")
    } else {
        None
    }
}

pub(super) fn conflict_group(utility: &str) -> Option<&'static str> {
    if let Some(exact) = EXACT_CONFLICT_GROUPS.get(utility) {
        return Some(exact);
    }
    let base = utility.trim_start_matches('-');
    let parts: Vec<&str> = base.splitn(MAX_PARTS, '-').collect();
    if parts.len() < MIN_PAIR || matches!(base, "space-x-reverse" | "space-y-reverse") {
        return None;
    }
    if let Some(group) = two_part_conflict(&parts, base) {
        return Some(group);
    }
    let head = parts[0];
    let rest = &base[head.len() + 1..];
    SINGLE_PREFIX_GROUPS
        .get(head)
        .copied()
        .or_else(|| special_conflict(head, rest))
}

pub(super) fn is_magic_scale(utility: &str) -> bool {
    let stripped = utility
        .trim_start_matches('!')
        .trim_end_matches('!')
        .trim_start_matches('-');
    let Some((prefix, rest)) = stripped.split_once("-[") else {
        return false;
    };
    let Some((value, _)) = rest.split_once(']') else {
        return false;
    };
    if !SCALE_PREFIXES.contains(prefix) {
        return false;
    }
    let value = value.to_lowercase();
    if EXEMPT_SCALE_VALUES.contains(&value.as_str())
        || EXEMPT_SCALE_PREFIXES.iter().any(|exempt| value.starts_with(exempt))
    {
        return false;
    }
    MAGIC_SCALE_PATTERN.as_ref().is_some_and(|regex| regex.is_match(&value))
}

pub(super) fn bracket_findings(path: &str, line: usize, token: &str, utility: &str, out: &mut Vec<Finding>) {
    if !token.to_lowercase().contains("[var(--")
        && RAW_COLOR_PATTERN.as_ref().is_some_and(|regex| regex.is_match(token))
    {
        out.push(finding(
            path,
            line,
            format!("arbitrary raw color '{token}'; use a theme color token or CSS variable"),
        ));
    }
    if is_magic_scale(utility) {
        out.push(finding(
            path,
            line,
            format!("magic arbitrary Tailwind value '{token}'; use a design-system scale token"),
        ));
    }
}
