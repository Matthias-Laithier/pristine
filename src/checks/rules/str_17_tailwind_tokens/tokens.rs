use super::styles::visit_style_attribute;
use super::utilities::{bracket_findings, conflict_group, finding, split_variant};
use super::{
    CHECK, CLASS_CONTEXT_STOPS, CLASS_HELPER_NAMES, FileVisitor, Finding, FxHashMap, FxHashSet, Language, MIN_PAIR,
    Node, ParsedFile, SCRIPT_LANGUAGES_SET, in_class_context, is_eligible, is_static_template, line_of,
};
fn token_parts(token: &str) -> (&str, &str) {
    if token.contains(':') && token.contains('[') {
        return split_variant(token);
    }
    match token.rsplit_once(':') {
        Some((head, tail)) => (&token[..head.len() + 1], tail),
        None => ("", token),
    }
}

fn important_finding(path: &str, line: usize, token: &str, utility: &str) -> Option<Finding> {
    let has_bang = utility.contains('!');
    (has_bang && utility.len() > 1 && (utility.starts_with('!') || utility.ends_with('!'))).then(|| {
        finding(
            path,
            line,
            format!("Tailwind !important override '{token}'; fix specificity or variants"),
        )
    })
}

fn conflict_finding<'a>(
    path: &str,
    line: usize,
    token: &'a str,
    variant: &'a str,
    utility: &'a str,
    seen: &mut FxHashMap<(&'a str, &'static str), &'a str>,
    reported: &mut FxHashSet<(&'a str, &'static str)>,
) -> Option<Finding> {
    let group = conflict_group(utility)?;
    let key = (variant, group);
    match seen.entry(key) {
        std::collections::hash_map::Entry::Vacant(entry) => {
            entry.insert(token);
            None
        }
        std::collections::hash_map::Entry::Occupied(entry) => {
            let first = *entry.get();
            reported.insert(key).then(|| {
                finding(
                    path,
                    line,
                    format!("conflicting Tailwind utilities '{first}' and '{token}' in same literal"),
                )
            })
        }
    }
}

fn token_findings(path: &str, line: usize, tokens: &[&str]) -> Vec<Finding> {
    let mut seen: FxHashMap<(&str, &'static str), &str> = FxHashMap::default();
    let mut reported: FxHashSet<(&str, &'static str)> = FxHashSet::default();
    let check_conflicts = tokens.len() >= MIN_PAIR;
    let mut out = Vec::new();
    for &token in tokens {
        let (variant, utility) = token_parts(token);
        if token.contains('[') {
            bracket_findings(path, line, token, utility, &mut out);
        }
        if let Some(finding) = important_finding(path, line, token, utility) {
            out.push(finding);
        }
        if !check_conflicts {
            continue;
        }
        let clean = if utility.contains('!') {
            utility.trim_matches('!')
        } else {
            utility
        };
        if let Some(finding) = conflict_finding(path, line, token, variant, clean, &mut seen, &mut reported) {
            out.push(finding);
        }
    }
    out
}

fn visit_class_literal(parsed: &ParsedFile, node: Node<'_>, out: &mut Vec<Finding>) {
    if node.kind() == "template_string" && !is_static_template(node) {
        return;
    }
    let raw = parsed.node_text(node);
    if raw.len() < MIN_PAIR {
        return;
    }
    let Some(inner) = raw.get(1..raw.len().saturating_sub(1)) else {
        return;
    };
    let trimmed = inner.trim();
    if trimmed.is_empty() {
        return;
    }
    let multi = trimmed.contains(char::is_whitespace);
    if !multi && !trimmed.contains('[') && !trimmed.contains('!') {
        return;
    }
    if in_class_context(parsed, node, CLASS_CONTEXT_STOPS) {
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        out.extend(token_findings(&parsed.path, line_of(node), &tokens));
    }
}
pub(super) fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_script() {
        &["string", "template_string", "jsx_attribute"]
    } else {
        &[]
    }
}

struct TailwindVisitor {
    check_class: bool,
    check_style: bool,
    class_findings: Vec<Finding>,
    style_findings: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for TailwindVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if node.kind() == "jsx_attribute" {
            if self.check_style {
                visit_style_attribute(parsed, node, &mut self.style_findings);
            }
            return;
        }
        if self.check_class {
            visit_class_literal(parsed, node, &mut self.class_findings);
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.class_findings);
        out.extend(self.style_findings);
    }
}

pub(super) fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, true) {
        return None;
    }
    let text = &parsed.text;
    let check_class = text.contains("className") || CLASS_HELPER_NAMES.iter().any(|name| text.contains(name));
    let check_style = text.contains("style");
    (check_class || check_style).then(|| {
        Box::new(TailwindVisitor {
            check_class,
            check_style,
            class_findings: Vec::new(),
            style_findings: Vec::new(),
        }) as _
    })
}

pub fn check_tailwind_tokens(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
