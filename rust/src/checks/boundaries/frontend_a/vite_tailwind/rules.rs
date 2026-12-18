use super::{
    CHECK_ID, CLASS_CONTEXT_STOPS, CLASS_HELPER_NAMES, Finding, MIN_PREFIX_LENGTH, Names, Node, PUBLIC_MARKERS,
    ParsedFile, SCRIPT_LANGUAGES_SET, SECRET_MARKERS, Severity, TAILWIND_FIX, TAILWIND_PREFIXES, VITE_FIX,
    check_finding, in_class_context, is_eligible, named_children,
};
fn is_secret_vite_name(name: &str) -> bool {
    if !name.starts_with("VITE_") {
        return false;
    }
    let upper = name.to_uppercase();
    !PUBLIC_MARKERS.iter().any(|marker| upper.contains(marker))
        && SECRET_MARKERS.iter().any(|marker| upper.contains(marker))
}

fn env_aliases(parsed: &ParsedFile) -> Names<'_> {
    let mut aliases = Names::default();
    aliases.insert("import.meta.env");
    for decl in parsed.nodes_of(&["variable_declarator"]) {
        let Some(name) = decl.child_by_field_name("name") else {
            continue;
        };
        if name.kind() != "identifier" || parsed.text_of(decl.child_by_field_name("value")) != Some("import.meta.env") {
            continue;
        }
        aliases.insert(parsed.node_text(name));
    }
    aliases
}

fn pattern_key_text<'a>(parsed: &'a ParsedFile, key: Node<'_>) -> &'a str {
    let text = parsed.node_text(key);
    if key.kind() == "string" {
        text.trim_matches(['"', '\''])
    } else {
        text
    }
}

fn pattern_key<'a>(parsed: &'a ParsedFile, child: Node<'_>) -> &'a str {
    match child.kind() {
        "pair_pattern" => child
            .child_by_field_name("key")
            .map(|key| pattern_key_text(parsed, key))
            .unwrap_or(""),
        "object_assignment_pattern" => parsed.text_of(child.child_by_field_name("left")).unwrap_or(""),
        _ => parsed.node_text(child),
    }
}

fn vite_finding(parsed: &ParsedFile, node: Node<'_>, property: &str) -> Finding {
    check_finding!(
        parsed,
        node,
        Severity::Error,
        format!("exposes secret-like Vite client env '{property}' to the browser bundle; {VITE_FIX}")
    )
}

fn pattern_secret_findings(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<Finding> {
    named_children(pattern)
        .into_iter()
        .filter_map(|child| {
            let property = pattern_key(parsed, child);
            is_secret_vite_name(property).then(|| vite_finding(parsed, child, property))
        })
        .collect()
}

fn member_secret_finding(parsed: &ParsedFile, member: Node<'_>, aliases: &Names<'_>) -> Option<Finding> {
    let property = parsed.text_of(member.child_by_field_name("property")).unwrap_or("");
    if !is_secret_vite_name(property) {
        return None;
    }
    let object = parsed.text_of(member.child_by_field_name("object"))?;
    aliases.contains(object).then(|| vite_finding(parsed, member, property))
}

fn subscript_secret_finding(parsed: &ParsedFile, subscript: Node<'_>, aliases: &Names<'_>) -> Option<Finding> {
    let property = subscript
        .child_by_field_name("index")
        .filter(|index| index.kind() == "string")
        .map(|index| parsed.node_text(index).trim_matches(['"', '\'', '`']))
        .unwrap_or("");
    if !is_secret_vite_name(property) {
        return None;
    }
    let object = parsed.text_of(subscript.child_by_field_name("object"))?;
    aliases
        .contains(object)
        .then(|| vite_finding(parsed, subscript, property))
}

fn declaration_secret_findings(parsed: &ParsedFile, decl: Node<'_>, aliases: &Names<'_>) -> Vec<Finding> {
    let Some(pattern) = decl.child_by_field_name("name") else {
        return Vec::new();
    };
    if pattern.kind() != "object_pattern" {
        return Vec::new();
    }
    if !parsed
        .text_of(decl.child_by_field_name("value"))
        .is_some_and(|value| aliases.contains(value))
    {
        return Vec::new();
    }
    pattern_secret_findings(parsed, pattern)
}

fn vite_secret_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let aliases = env_aliases(parsed);
    let mut findings: Vec<Finding> = parsed
        .nodes_of(&["member_expression"])
        .into_iter()
        .filter_map(|member| member_secret_finding(parsed, member, &aliases))
        .collect();
    findings.extend(
        parsed
            .nodes_of(&["subscript_expression"])
            .into_iter()
            .filter_map(|subscript| subscript_secret_finding(parsed, subscript, &aliases)),
    );
    findings.extend(
        parsed
            .nodes_of(&["variable_declarator"])
            .into_iter()
            .flat_map(|decl| declaration_secret_findings(parsed, decl, &aliases)),
    );
    findings
}
fn is_tailwind_utility_prefix(fragment: &str) -> bool {
    if !(fragment.ends_with('-') || fragment.ends_with("-[")) || fragment.len() < MIN_PREFIX_LENGTH {
        return false;
    }
    let token = fragment
        .rsplit(|character: char| character.is_whitespace())
        .next()
        .unwrap_or(fragment);
    let mut utility = token.rsplit_once(':').map_or(token, |(_, tail)| tail);
    utility = utility.strip_prefix('-').unwrap_or(utility);
    utility = utility.strip_suffix("-[").unwrap_or(utility);
    utility = utility.strip_suffix('-').unwrap_or(utility);
    TAILWIND_PREFIXES.contains(utility)
}

fn has_interpolated_utility_prefix(parsed: &ParsedFile, template: Node<'_>) -> bool {
    let children = named_children(template);
    for (index, child) in children.iter().enumerate() {
        if child.kind() != "template_substitution" || index == 0 {
            continue;
        }
        let previous = children[index - 1];
        if previous.kind() == "string_fragment" && is_tailwind_utility_prefix(parsed.node_text(previous)) {
            return true;
        }
    }
    false
}

fn tailwind_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    for template in parsed.nodes_of(&["template_string"]) {
        if has_interpolated_utility_prefix(parsed, template) && in_class_context(parsed, template, CLASS_CONTEXT_STOPS)
        {
            findings.push(check_finding!(
                parsed,
                template,
                Severity::Error,
                format!(
                    "dynamic Tailwind class fragment in '{}'; {TAILWIND_FIX}",
                    parsed.node_text(template)
                )
            ));
        }
    }
    findings
}

pub fn check_vite_tailwind(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, true) {
        return Vec::new();
    }
    let text = &parsed.text;
    let mut findings = Vec::new();
    if text.contains("VITE_") && text.contains("import.meta.env") {
        findings.extend(vite_secret_findings(parsed));
    }
    if text.contains('`')
        && text.contains("${")
        && (text.contains("className") || CLASS_HELPER_NAMES.iter().any(|name| text.contains(name)))
    {
        findings.extend(tailwind_findings(parsed));
    }
    findings
}
