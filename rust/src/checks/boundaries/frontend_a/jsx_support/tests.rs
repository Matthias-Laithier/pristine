use crate::files::is_test_path;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile};

use super::consts::{DEFAULT_EXPORT_LABEL, JSX_LANGUAGES, JSX_OPENING_KINDS, TS_LANGUAGES};
use super::context::ScriptContext;
use super::jsx::{
    has_hook_token, has_spread_props, in_class_context, is_eligible, is_hook_name, jsx_attr, jsx_attributes, tag_name,
};

pub const E: Severity = Severity::Error;
pub const W: Severity = Severity::Warning;

pub fn parse(path: &str, language: Language, text: &str) -> ParsedFile {
    ParsedFile::parse(path.to_string(), language, text.to_string(), is_test_path(path)).expect("fixture must parse")
}

pub fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
    findings
        .iter()
        .map(|finding| (finding.line, finding.severity))
        .collect()
}

#[test]
fn eligibility_respects_declarations_and_tests() {
    let source = "export const a = 1;\n";
    let eligible = |path, languages, skip| is_eligible(&parse(path, Language::TypeScript, source), languages, skip);
    assert!(eligible("src/a.ts", TS_LANGUAGES, true));
    assert!(!eligible("src/a.d.ts", TS_LANGUAGES, true));
    assert!(!eligible("src/a.test.ts", TS_LANGUAGES, true));
    assert!(eligible("src/a.test.ts", TS_LANGUAGES, false));
    assert!(!eligible("src/a.ts", JSX_LANGUAGES, false));
}

#[test]
fn jsx_attributes_read_names_and_values() {
    let parsed = parse(
        "src/a.tsx",
        Language::Tsx,
        "const a = <img /* c */ src='/a.png' alt='' {...props} />;\n",
    );
    let element = parsed.nodes_of(JSX_OPENING_KINDS)[0];
    let attrs = jsx_attributes(&parsed, element);
    assert_eq!(attrs.len(), 2);
    assert!(attrs.contains_key("src"));
    assert!(attrs.contains_key("alt"));
    assert_eq!(tag_name(&parsed, element), "img");
    assert!(has_spread_props(element));
    assert_eq!(
        jsx_attr(&parsed, element, "src").map(|node| parsed.node_text(node)),
        Some("'/a.png'")
    );
    assert!(jsx_attr(&parsed, element, "missing").is_none());
}

#[test]
fn class_context_follows_helpers_and_guards_comparisons() {
    let parsed = parse(
        "src/a.tsx",
        Language::Tsx,
        "const a = <div className={cn('p-4')} />;\nconst b = x === `p-4` ? 1 : 2;\nconst c = 'p-4';\n",
    );
    let literal = parsed.nodes_of(&["string"])[0];
    assert!(in_class_context(&parsed, literal, &["statement_block", "program"]));
    let template = parsed.nodes_of(&["template_string"])[0];
    assert!(!in_class_context(&parsed, template, &["statement_block", "program"]));
    let bare = parsed.nodes_of(&["string"])[1];
    assert!(!in_class_context(&parsed, bare, &["statement_block", "program"]));
}

#[test]
fn scope_roles_cover_named_hoc_and_default_export_components() {
    let parsed = parse(
        "src/a.tsx",
        Language::Tsx,
        "export function Panel() { return <div />; }\nexport const Card = memo(() => <div />);\nexport default memo(() => <div />);\nexport function plainHelper() { return 1; }\n",
    );
    let cx = ScriptContext::new(&parsed);
    let functions = parsed.nodes_of(FUNCTION_KINDS);
    let roles: Vec<_> = functions.iter().map(|node| cx.scope_role(*node, false)).collect();
    assert_eq!(roles[0].label, Some("Panel"));
    assert!(roles[0].component);
    assert_eq!(roles[1].label, Some("Card"));
    assert!(roles[1].component);
    assert_eq!(roles[2].label, Some(DEFAULT_EXPORT_LABEL));
    assert!(roles[2].component);
    assert_eq!(roles[3].label, None);
    assert!(!roles[3].component);
    assert!(!roles[3].hook);
}

#[test]
fn hook_names_and_tokens() {
    assert!(is_hook_name("useState"));
    assert!(!is_hook_name("use"));
    assert!(!is_hook_name("useful"));
    let parsed = parse("src/a.tsx", Language::Tsx, "const a = useThing();\n");
    assert!(has_hook_token(&parsed));
}
macro_rules! test_cases {
    ($source:ident, $findings:ident; $($name:ident => ($run:expr, $source_value:expr, $expected:expr $(, $body:block)?)),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let $source = $source_value;
                let $findings = ($run)($source);
                assert_eq!(lines(&$findings), $expected);
                $($body)?
            }
        )*
    };
}

pub(crate) use test_cases;

macro_rules! test_empty_cases {
    ($($name:ident => ($run:expr, $source:expr)),* $(,)?) => {
        $(
            #[test]
            fn $name() {
                let source = $source;
                assert!(($run)(source).is_empty());
            }
        )*
    };
}

pub(crate) use test_empty_cases;
