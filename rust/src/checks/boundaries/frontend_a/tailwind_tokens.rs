//! STR-17: Tailwind design-token discipline.

use std::sync::LazyLock;

use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use tree_sitter::Node;

use super::common::{CLASS_HELPER_NAMES, SCRIPT_LANGUAGES_SET, in_class_context, is_eligible, is_static_template};
use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{ParsedFile, line_of, named_children};

const CHECK_ID: &str = "STR-17";
const CLASS_CONTEXT_STOPS: &[&str] = &["statement_block", "program", "arrow_function", "function_expression"];
const EXEMPT_SCALE_VALUES: &[&str] = &["0px", "1px"];
const EXEMPT_SCALE_PREFIXES: &[&str] = &["var(--", "calc(", "min(", "max(", "clamp("];
const SCALE_PREFIXES: &[&str] = &[
    "p",
    "px",
    "py",
    "pt",
    "pr",
    "pb",
    "pl",
    "m",
    "mx",
    "my",
    "mt",
    "mr",
    "mb",
    "ml",
    "gap",
    "gap-x",
    "gap-y",
    "space-x",
    "space-y",
    "text",
    "leading",
    "tracking",
    "rounded",
    "rounded-t",
    "rounded-b",
    "rounded-l",
    "rounded-r",
];
const TWO_PART_PREFIXES: &[&str] = &[
    "gap-x",
    "gap-y",
    "space-x",
    "space-y",
    "min-w",
    "max-w",
    "min-h",
    "max-h",
    "rounded-t",
    "rounded-b",
    "rounded-l",
    "rounded-r",
    "rounded-tl",
    "rounded-tr",
    "rounded-bl",
    "rounded-br",
];
const SINGLE_PREFIXES: &[&str] = &[
    "p", "px", "py", "pt", "pr", "pb", "pl", "ps", "pe", "m", "mx", "my", "mt", "mr", "mb", "ml", "ms", "me", "gap",
    "w", "h", "z", "opacity",
];
const ROUNDED_SIZES: &[&str] = &["none", "xs", "sm", "md", "lg", "xl", "2xl", "3xl", "full"];
const BG_NON_COLOR_EXACT: &[&str] = &[
    "none",
    "auto",
    "cover",
    "contain",
    "bottom",
    "center",
    "left",
    "left-bottom",
    "left-top",
    "right",
    "right-bottom",
    "right-top",
    "top",
    "top-left",
    "top-right",
    "bottom-left",
    "bottom-right",
    "repeat",
    "no-repeat",
    "repeat-x",
    "repeat-y",
    "repeat-round",
    "repeat-space",
    "fixed",
    "local",
    "scroll",
];
const BG_NON_COLOR_PREFIXES: &[&str] = &[
    "opacity-",
    "gradient-",
    "linear-",
    "radial-",
    "conic-",
    "clip-",
    "origin-",
    "blend-",
    "size-",
    "position-",
    "[url(",
    "[length:",
    "[position:",
];
const STATIC_STYLE_PROPS: &[&str] = &[
    "color",
    "backgroundColor",
    "background",
    "padding",
    "paddingTop",
    "paddingBottom",
    "paddingLeft",
    "paddingRight",
    "margin",
    "marginTop",
    "marginBottom",
    "marginLeft",
    "marginRight",
    "fontSize",
    "borderRadius",
    "gap",
    "boxShadow",
];
const MIN_TWO_PART: usize = 3;
const MIN_PAIR: usize = 2;
const MAX_PARTS: usize = 3;

static RAW_COLOR_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\[(?:#[0-9a-fA-F]{3,8}\b|(?:rgba?|hsla?|oklch)\()").expect("valid raw color regex"));
static MAGIC_SCALE_PATTERN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^-?(?:\d+(?:\.\d+)?|\.\d+)(?:px|rem)$").expect("valid magic scale regex"));
static TWO_PART_GROUPS: LazyLock<FxHashMap<&'static str, &'static str>> =
    LazyLock::new(|| TWO_PART_PREFIXES.iter().map(|prefix| (*prefix, *prefix)).collect());
static SINGLE_PREFIX_GROUPS: LazyLock<FxHashMap<&'static str, &'static str>> =
    LazyLock::new(|| SINGLE_PREFIXES.iter().map(|prefix| (*prefix, *prefix)).collect());
static EXACT_CONFLICT_GROUPS: LazyLock<FxHashMap<&'static str, &'static str>> = LazyLock::new(|| {
    let mut groups: FxHashMap<&'static str, &'static str> = FxHashMap::default();
    groups.insert("rounded", "rounded");
    for utility in [
        "block",
        "inline-block",
        "inline",
        "flex",
        "inline-flex",
        "grid",
        "inline-grid",
    ] {
        groups.insert(utility, "display");
    }
    for utility in ["hidden", "table", "contents"] {
        groups.insert(utility, "display");
    }
    for utility in ["static", "fixed", "absolute", "relative", "sticky"] {
        groups.insert(utility, "position");
    }
    for utility in [
        "text-left",
        "text-center",
        "text-right",
        "text-justify",
        "text-start",
        "text-end",
    ] {
        groups.insert(utility, "text-align");
    }
    for utility in [
        "text-xs",
        "text-sm",
        "text-base",
        "text-lg",
        "text-xl",
        "text-2xl",
        "text-3xl",
    ] {
        groups.insert(utility, "text-size");
    }
    for utility in ["text-4xl", "text-5xl", "text-6xl", "text-7xl", "text-8xl", "text-9xl"] {
        groups.insert(utility, "text-size");
    }
    for utility in [
        "font-thin",
        "font-extralight",
        "font-light",
        "font-normal",
        "font-medium",
    ] {
        groups.insert(utility, "font-weight");
    }
    for utility in ["font-semibold", "font-bold", "font-extrabold", "font-black"] {
        groups.insert(utility, "font-weight");
    }
    groups
});

fn warn(path: &str, line: usize, message: String) -> Finding {
    Finding::code(path.to_string(), line, CHECK_ID, Severity::Warning, message)
}

fn split_variant(token: &str) -> (&str, &str) {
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

fn conflict_group(utility: &str) -> Option<&'static str> {
    if let Some(exact) = EXACT_CONFLICT_GROUPS.get(utility) {
        return Some(exact);
    }
    let base = utility.trim_start_matches('-');
    let parts: Vec<&str> = base.splitn(MAX_PARTS, '-').collect();
    if parts.len() < MIN_PAIR || matches!(base, "space-x-reverse" | "space-y-reverse") {
        return None;
    }
    let two_part = if parts.len() >= MIN_TWO_PART {
        format!("{}-{}", parts[0], parts[1])
    } else {
        base.to_string()
    };
    if let Some(group) = TWO_PART_GROUPS.get(two_part.as_str()) {
        return Some(*group);
    }
    let head = parts[0];
    let rest = &base[head.len() + 1..];
    if let Some(group) = SINGLE_PREFIX_GROUPS.get(head) {
        return Some(*group);
    }
    let is_round = head == "rounded" && (ROUNDED_SIZES.contains(&rest) || rest.starts_with('['));
    let is_bg = head == "bg"
        && !rest.is_empty()
        && !BG_NON_COLOR_EXACT.contains(&rest)
        && !BG_NON_COLOR_PREFIXES.iter().any(|prefix| rest.starts_with(prefix));
    if is_round {
        Some("rounded")
    } else if is_bg {
        Some("bg-color")
    } else {
        None
    }
}

fn is_magic_scale(utility: &str) -> bool {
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
    if !SCALE_PREFIXES.contains(&prefix) {
        return false;
    }
    let value = value.to_lowercase();
    if EXEMPT_SCALE_VALUES.contains(&value.as_str())
        || EXEMPT_SCALE_PREFIXES.iter().any(|exempt| value.starts_with(exempt))
    {
        return false;
    }
    MAGIC_SCALE_PATTERN.is_match(&value)
}

fn bracket_findings(path: &str, line: usize, token: &str, utility: &str, out: &mut Vec<Finding>) {
    if !token.to_lowercase().contains("[var(--") && RAW_COLOR_PATTERN.is_match(token) {
        out.push(warn(
            path,
            line,
            format!("arbitrary raw color '{token}'; use a theme color token or CSS variable"),
        ));
    }
    if is_magic_scale(utility) {
        out.push(warn(
            path,
            line,
            format!("magic arbitrary Tailwind value '{token}'; use a design-system scale token"),
        ));
    }
}

fn token_findings(path: &str, line: usize, tokens: &[&str]) -> Vec<Finding> {
    let mut seen: FxHashMap<(&str, &'static str), &str> = FxHashMap::default();
    let mut reported: FxHashSet<(&str, &'static str)> = FxHashSet::default();
    let check_conflicts = tokens.len() >= MIN_PAIR;
    let mut out = Vec::new();
    for &token in tokens {
        let (variant, utility) = if token.contains(':') && token.contains('[') {
            split_variant(token)
        } else {
            match token.rsplit_once(':') {
                Some((head, tail)) => (&token[..head.len() + 1], tail),
                None => ("", token),
            }
        };
        if token.contains('[') {
            bracket_findings(path, line, token, utility, &mut out);
        }
        let has_bang = utility.contains('!');
        if has_bang && utility.len() > 1 && (utility.starts_with('!') || utility.ends_with('!')) {
            out.push(warn(
                path,
                line,
                format!("Tailwind !important override '{token}'; fix specificity or variants"),
            ));
        }
        if !check_conflicts {
            continue;
        }
        let clean = if has_bang { utility.trim_matches('!') } else { utility };
        let Some(group) = conflict_group(clean) else {
            continue;
        };
        let key = (variant, group);
        match seen.entry(key) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(token);
            }
            std::collections::hash_map::Entry::Occupied(_) => {
                if reported.insert(key) {
                    let first = seen[&key];
                    out.push(warn(
                        path,
                        line,
                        format!("conflicting Tailwind utilities '{first}' and '{token}' in same literal"),
                    ));
                }
            }
        }
    }
    out
}

fn class_literal_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut out = Vec::new();
    for node in parsed.nodes_of(&["string", "template_string"]) {
        if node.kind() == "template_string" && !is_static_template(node) {
            continue;
        }
        let raw = parsed.node_text(node);
        if raw.len() < MIN_PAIR {
            continue;
        }
        let Some(inner) = raw.get(1..raw.len().saturating_sub(1)) else {
            continue;
        };
        let tokens: Vec<&str> = inner.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        if tokens.len() == 1 && !tokens[0].contains('[') && !tokens[0].contains('!') {
            continue;
        }
        if in_class_context(parsed, node, CLASS_CONTEXT_STOPS) {
            out.extend(token_findings(&parsed.path, line_of(node), &tokens));
        }
    }
    out
}

fn is_static_style_value(parsed: &ParsedFile, node: Option<Node<'_>>) -> bool {
    let Some(node) = node else {
        return false;
    };
    if node.kind() == "string" || (node.kind() == "template_string" && is_static_template(node)) {
        let text = parsed.node_text(node);
        let inner = text.get(1..text.len().saturating_sub(1)).unwrap_or("");
        return !inner.trim().to_lowercase().starts_with("var(--");
    }
    let argument = if node.kind() == "unary_expression" {
        node.child_by_field_name("argument")
    } else {
        None
    };
    let is_number = argument.is_some_and(|arg| arg.kind() == "number")
        && node
            .child_by_field_name("operator")
            .map(|operator| parsed.node_text(operator))
            .is_some_and(|operator| operator == "-" || operator == "+");
    node.kind() == "number" || is_number
}

fn style_pair_finding(parsed: &ParsedFile, pair: Node<'_>) -> Option<Finding> {
    let key = if pair.kind() == "pair" {
        pair.child_by_field_name("key")
            .map(|key| parsed.node_text(key).trim_matches(['"', '\'']))
            .unwrap_or("")
    } else {
        ""
    };
    if STATIC_STYLE_PROPS.contains(&key) && is_static_style_value(parsed, pair.child_by_field_name("value")) {
        return Some(warn(
            &parsed.path,
            line_of(pair),
            format!("static inline style '{key}'; use Tailwind utilities or CSS variables"),
        ));
    }
    None
}

fn inline_style_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut out = Vec::new();
    for attribute in parsed.nodes_of(&["jsx_attribute"]) {
        if attribute.named_child_count() < MIN_PAIR {
            continue;
        }
        let Some(name) = attribute.named_child(0) else {
            continue;
        };
        if parsed.node_text(name) != "style" {
            continue;
        }
        let Some(expression) = attribute.named_child(1) else {
            continue;
        };
        if expression.kind() != "jsx_expression" || expression.named_child_count() == 0 {
            continue;
        }
        let Some(object) = expression.named_child(0) else {
            continue;
        };
        if object.kind() != "object" {
            continue;
        }
        out.extend(
            named_children(object)
                .into_iter()
                .filter_map(|pair| style_pair_finding(parsed, pair)),
        );
    }
    out
}

pub fn check_tailwind_tokens(parsed: &ParsedFile) -> Vec<Finding> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, true) {
        return Vec::new();
    }
    let text = &parsed.text;
    let mut findings = Vec::new();
    if text.contains("className") || CLASS_HELPER_NAMES.iter().any(|name| text.contains(name)) {
        findings.extend(class_literal_findings(parsed));
    }
    if parsed.has_kind("jsx_attribute") && text.contains("style") {
        findings.extend(inline_style_findings(parsed));
    }
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Tailwind Design-Token Discipline",
    summary: "Tailwind arbitrary raw colors, !important hacks, magic arbitrary scale values, conflicting utilities in the same static class literal, and static inline JSX style design-token properties. CSS variables, layout sizes, dynamic style expressions, tests, and .d.ts files are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_tailwind_tokens,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::tests::parse;
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_tailwind_tokens(&parse(path, Language::Tsx, source))
    }

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_arbitrary_raw_colors_and_exempts_css_vars() {
        let source = "export function Swatch() {\n  return (\n    <div className='bg-[#ff0000] text-[rgb(10,20,30)] border-[rgba(0,0,0,0.5)] fill-[hsl(210,50%,50%)] stroke-[oklch(0.7_0.15_180)]'>\n      <span className='bg-[var(--brand-bg)] text-[var(--fg,#fff)]' />\n      <em className='bg-slate-900' />\n    </div>\n  );\n}\n";
        assert_eq!(lines(&run("src/Swatch.tsx", source)), [(3, Severity::Warning); 5]);
    }

    #[test]
    fn flags_important_hacks_and_ignores_non_class_strings() {
        let source = "export function Banner({ active, status }: { active: boolean; status: string }) {\n  const note = '!important';\n  return (\n    <div className='!bg-red-500 hover:!p-0 text-sm!'>\n      <span className={cn('md:hover:!text-white', clsx({ 'px-4!': active }))} />\n      <em className={status === '!bad' ? 'p-2' : 'p-4'}>{note}</em>\n    </div>\n  );\n}\n";
        assert_eq!(
            lines(&run("src/Banner.tsx", source)),
            [
                (4, Severity::Warning),
                (4, Severity::Warning),
                (4, Severity::Warning),
                (5, Severity::Warning),
                (5, Severity::Warning),
            ]
        );
    }

    #[test]
    fn flags_magic_arbitrary_scale_values_and_exempts_layout_and_css_funcs() {
        let source = "export function Spacing() {\n  return (\n    <div className='p-[13px] md:px-[1.25rem] text-[15px] rounded-[6px] gap-x-[14px] leading-[18px] tracking-[0.5px]'>\n      <span className='p-[0px] px-[1px] py-[var(--sp)] pt-[calc(1rem+4px)] text-[clamp(1rem,2vw,1.5rem)] pb-[min(2rem,4vw)] pl-[max(1rem,2vw)]' />\n      <aside className='w-[320px] h-[48px] max-w-[600px] grid-cols-[200px_1fr]' />\n    </div>\n  );\n}\n";
        assert_eq!(lines(&run("src/Spacing.tsx", source)), [(3, Severity::Warning); 7]);
    }

    #[test]
    fn flags_conflicting_utilities_and_allows_distinct_variants_and_bg_modifiers() {
        let source = "export function Conflicts() {\n  return (\n    <div className='px-2 px-4 py-1 py-3 p-2 p-4 bg-red-500 bg-blue-500 hover:bg-red-500 hover:bg-green-500 rounded-md rounded-lg'>\n      <span className='p-4 px-6 bg-cover bg-center bg-no-repeat bg-opacity-50 bg-slate-900 hover:bg-slate-800 rounded-t-md rounded-b-lg text-sm text-gray-700 text-center' />\n    </div>\n  );\n}\n";
        assert_eq!(lines(&run("src/Conflicts.tsx", source)), [(3, Severity::Warning); 6]);
    }

    #[test]
    fn flags_static_inline_styles_and_exempts_dynamic_and_custom_props() {
        let source = "export function Box({ themeColor, active }: { themeColor: string; active: boolean }) {\n  return (\n    <div\n      style={{\n        color: '#fff',\n        backgroundColor: 'red',\n        padding: 16,\n        marginTop: -4,\n        fontSize: '14px',\n        borderRadius: '8px',\n        gap: 8,\n        boxShadow: '0 1px 2px #000',\n        background: themeColor,\n        margin: active ? 8 : 4,\n        '--brand': '#fff',\n        width: '100%',\n      }}\n    />\n  );\n}\n";
        let findings = run("src/Box.tsx", source);
        let expected: Vec<(usize, Severity)> = (5..13).map(|line| (line, Severity::Warning)).collect();
        assert_eq!(lines(&findings), expected);
        assert!(findings[0].message.contains("static inline style 'color'"));
    }

    #[test]
    fn exempts_test_and_declaration_files() {
        let source =
            "export const Card = () => <div className='bg-[#ff0000] !p-0 p-[13px]' style={{ color: 'red' }} />;\n";
        assert!(run("src/Card.test.tsx", source).is_empty());
        assert!(check_tailwind_tokens(&parse("src/Card.d.ts", Language::TypeScript, source)).is_empty());
    }

    #[test]
    fn exempts_space_reverse_bg_v4_modifiers_and_css_var_inline_styles() {
        let source = "export function Styled() {\n  return (\n    <div\n      className='space-x-4 space-x-reverse space-y-2 space-y-reverse bg-red-500 bg-top-left bg-size-auto bg-position-top'\n      style={{ color: 'var(--brand-fg)', padding: `VAR(--space-md)` }}\n    />\n  );\n}\n";
        assert!(run("src/Styled.tsx", source).is_empty());
    }
}
