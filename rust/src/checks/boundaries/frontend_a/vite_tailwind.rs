//! SAFE-26: Vite client secrets and dynamic Tailwind class fragments.

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use super::common::{CLASS_HELPER_NAMES, SCRIPT_LANGUAGES_SET, in_class_context, is_eligible};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

const CHECK_ID: &str = "SAFE-26";
const MIN_PREFIX_LENGTH: usize = 2;
const SECRET_MARKERS: &[&str] = &[
    "SECRET",
    "PRIVATE",
    "PASSWORD",
    "PASSWD",
    "API_KEY",
    "ACCESS_KEY",
    "TOKEN",
    "CREDENTIAL",
    "AUTH_KEY",
];
const PUBLIC_MARKERS: &[&str] = &["PUBLIC", "PUBLISHABLE"];
const CLASS_CONTEXT_STOPS: &[&str] = &["statement_block", "program"];
const TAILWIND_PREFIXES: &[&str] = &[
    "bg",
    "text",
    "border",
    "ring",
    "outline",
    "divide",
    "from",
    "via",
    "to",
    "fill",
    "stroke",
    "accent",
    "caret",
    "decoration",
    "shadow",
    "p",
    "px",
    "py",
    "pt",
    "pr",
    "pb",
    "pl",
    "ps",
    "pe",
    "m",
    "mx",
    "my",
    "mt",
    "mr",
    "mb",
    "ml",
    "ms",
    "me",
    "gap",
    "gap-x",
    "gap-y",
    "space-x",
    "space-y",
    "w",
    "h",
    "size",
    "min-w",
    "max-w",
    "min-h",
    "max-h",
    "top",
    "right",
    "bottom",
    "left",
    "inset",
    "inset-x",
    "inset-y",
    "z",
    "grid-cols",
    "grid-rows",
    "col-span",
    "row-span",
    "rounded",
    "rounded-t",
    "rounded-b",
    "rounded-l",
    "rounded-r",
    "opacity",
    "font",
    "leading",
    "tracking",
    "duration",
    "delay",
    "scale",
    "rotate",
    "translate-x",
    "translate-y",
    "basis",
    "order",
    "columns",
    "aspect",
    "blur",
];
const VITE_FIX: &str = "remove secrets from VITE_* client env vars and keep them on the backend";
const TAILWIND_FIX: &str =
    "map dynamic variants to complete static Tailwind class strings instead of interpolating prefixes";

fn is_secret_vite_name(name: &str) -> bool {
    if !name.starts_with("VITE_") {
        return false;
    }
    let upper = name.to_uppercase();
    !PUBLIC_MARKERS.iter().any(|marker| upper.contains(marker))
        && SECRET_MARKERS.iter().any(|marker| upper.contains(marker))
}

fn env_aliases(parsed: &ParsedFile) -> FxHashSet<&str> {
    let mut aliases = FxHashSet::default();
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

fn pattern_key<'a>(parsed: &'a ParsedFile, child: Node<'_>) -> &'a str {
    match child.kind() {
        "pair_pattern" => child
            .child_by_field_name("key")
            .map(|key| {
                let text = parsed.node_text(key);
                if key.kind() == "string" {
                    text.trim_matches(['"', '\''])
                } else {
                    text
                }
            })
            .unwrap_or(""),
        "object_assignment_pattern" => parsed.text_of(child.child_by_field_name("left")).unwrap_or(""),
        _ => parsed.node_text(child),
    }
}

fn vite_finding(parsed: &ParsedFile, node: Node<'_>, property: &str) -> Finding {
    Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Error,
        format!("exposes secret-like Vite client env '{property}' to the browser bundle; {VITE_FIX}"),
    )
}

fn pattern_secret_findings(parsed: &ParsedFile, pattern: Node<'_>) -> Vec<Finding> {
    let mut findings = Vec::new();
    for child in named_children(pattern) {
        let property = pattern_key(parsed, child);
        if is_secret_vite_name(property) {
            findings.push(vite_finding(parsed, child, property));
        }
    }
    findings
}

fn vite_secret_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let aliases = env_aliases(parsed);
    let mut findings = Vec::new();
    for member in parsed.nodes_of(&["member_expression"]) {
        let property = parsed.text_of(member.child_by_field_name("property")).unwrap_or("");
        if is_secret_vite_name(property)
            && parsed
                .text_of(member.child_by_field_name("object"))
                .is_some_and(|object| aliases.contains(object))
        {
            findings.push(vite_finding(parsed, member, property));
        }
    }
    for subscript in parsed.nodes_of(&["subscript_expression"]) {
        let property = subscript
            .child_by_field_name("index")
            .filter(|index| index.kind() == "string")
            .map(|index| parsed.node_text(index).trim_matches(['"', '\'', '`']))
            .unwrap_or("");
        if is_secret_vite_name(property)
            && parsed
                .text_of(subscript.child_by_field_name("object"))
                .is_some_and(|object| aliases.contains(object))
        {
            findings.push(vite_finding(parsed, subscript, property));
        }
    }
    for decl in parsed.nodes_of(&["variable_declarator"]) {
        let Some(pattern) = decl.child_by_field_name("name") else {
            continue;
        };
        if pattern.kind() != "object_pattern" {
            continue;
        }
        if parsed
            .text_of(decl.child_by_field_name("value"))
            .is_some_and(|value| aliases.contains(value))
        {
            findings.extend(pattern_secret_findings(parsed, pattern));
        }
    }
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
    TAILWIND_PREFIXES.contains(&utility)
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
            findings.push(Finding::code(
                parsed.path.clone(),
                line_of(template),
                CHECK_ID,
                Severity::Error,
                format!(
                    "dynamic Tailwind class fragment in '{}'; {TAILWIND_FIX}",
                    parsed.node_text(template)
                ),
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

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Vite Client Secrets and Tailwind Dynamic Classes",
    summary: "Vite import.meta.env.VITE_* reads (member, subscript, destructured, or aliased) naming secrets/tokens/keys in client code, and template-interpolated Tailwind utility prefixes or arbitrary values (such as `bg-${color}-500` or `bg-[${hex}]`) inside className or cn/clsx/twMerge/cva calls. Tests and .d.ts are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_vite_tailwind,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_vite_tailwind(&parse(path, Language::Tsx, source))
    }

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_vite_client_secrets_and_tailwind_dynamic_interpolation() {
        let source = "export function Badge({ color, active, depth }: { color: string; active: boolean; depth: number }) {\n  const secret = import.meta.env.VITE_OPENAI_API_KEY;\n  const pub = import.meta.env.VITE_PUBLIC_API_URL;\n  const pubKey = import.meta.env.VITE_STRIPE_PUBLISHABLE_KEY;\n  const staticClass = active ? 'bg-green-500' : 'bg-red-500';\n  return <span className={`hero-slip-${depth} hover:bg-${color}-500 ${staticClass}`}>{secret}{pub}{pubKey}</span>;\n}\n";
        let findings = run("Badge.tsx", source);
        assert_eq!(lines(&findings), [(2, Severity::Error), (6, Severity::Error)]);
        assert!(findings[0].message.contains("VITE_OPENAI_API_KEY"));
    }

    #[test]
    fn allows_non_tailwind_custom_css_class_interpolation() {
        let source = "export function Slip({ depth }: { depth: number }) {\n  return <div className={`hero-slip hero-slip-${depth}`} />;\n}\n";
        assert!(run("Slip.tsx", source).is_empty());
    }

    #[test]
    fn flags_destructured_subscript_aliased_vite_secrets_and_arbitrary_tailwind() {
        let source = "export function SecretCard({ hex }: { hex: string }) {\n  const { VITE_API_SECRET } = import.meta.env;\n  const tok = import.meta.env['VITE_AUTH_TOKEN'];\n  const env = import.meta.env;\n  const key = env.VITE_ACCESS_KEY;\n  return <div className={`bg-[${hex}]`}>{VITE_API_SECRET}{tok}{key}</div>;\n}\n";
        let findings = run("SecretCard.tsx", source);
        let mut lines: Vec<(usize, Severity)> = lines(&findings);
        lines.sort();
        assert_eq!(
            lines,
            [
                (2, Severity::Error),
                (3, Severity::Error),
                (5, Severity::Error),
                (6, Severity::Error),
            ]
        );
    }

    #[test]
    fn catches_defaulted_vite_secret_and_exempts_classname_comparison_templates() {
        let source = "export function Card({ keyName, id }: { keyName: string; id: string }) {\n  const { VITE_API_KEY = 'PUBLIC' } = import.meta.env;\n  return <div className={keyName === `bg-${id}` ? 'p-4' : 'p-2'}>{VITE_API_KEY}</div>;\n}\n";
        let findings = run("Card.tsx", source);
        assert_eq!(lines(&findings), [(2, Severity::Error)]);
    }

    #[test]
    fn exempts_tests_declarations_and_non_tailwind_prefixes() {
        let source = "export function Box({ hex }: { hex: string }) {\n  const key = import.meta.env.VITE_API_TOKEN;\n  return <div className={`bg-${hex}`} />;\n}\n";
        assert!(run("Box.test.tsx", source).is_empty());
        assert!(check_vite_tailwind(&parse("Box.d.ts", Language::TypeScript, source)).is_empty());
        let plain = "export function Plain({ variant }: { variant: string }) {\n  return <div className={`custom-${variant}`} />;\n}\n";
        assert!(run("Plain.tsx", plain).is_empty());
    }
}
