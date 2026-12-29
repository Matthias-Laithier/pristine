mod styles;
mod tokens;
mod utilities;
use crate::checks::boundaries::frontend_a::common::{
    CLASS_HELPER_NAMES, LazySet, SCRIPT_LANGUAGES_SET, in_class_context, is_eligible, is_static_template, lazy_set,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use regex::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::LazyLock;
use tokens::{check_tailwind_tokens, start_visitor, visitor_kinds};
use tree_sitter::Node;
const CHECK_ID: &str = "STR-17";
const CLASS_CONTEXT_STOPS: &[&str] = &["statement_block", "program", "arrow_function", "function_expression"];
const EXEMPT_SCALE_VALUES: &[&str] = &["0px", "1px"];
const EXEMPT_SCALE_PREFIXES: &[&str] = &["var(--", "calc(", "min(", "max(", "clamp("];
const TWO_PART_PREFIXES_TEXT: &str = "gap-x gap-y space-x space-y min-w max-w min-h max-h rounded-t rounded-b rounded-l rounded-r rounded-tl rounded-tr rounded-bl rounded-br";
const SINGLE_PREFIXES_TEXT: &str = "p px py pt pr pb pl ps pe m mx my mt mr mb ml ms me gap w h z opacity";
const BG_NON_COLOR_PREFIXES_TEXT: &str =
    "opacity- gradient- linear- radial- conic- clip- origin- blend- size- position- [url( [length: [position:";

const MIN_TWO_PART: usize = 3;
const MIN_PAIR: usize = 2;
const MAX_PARTS: usize = 3;

static SCALE_PREFIXES: LazySet = lazy_set!(
    "p px py pt pr pb pl m mx my mt mr mb ml gap gap-x gap-y space-x space-y text leading tracking rounded rounded-t rounded-b rounded-l rounded-r"
);
static ROUNDED_SIZES: LazySet = lazy_set!("none xs sm md lg xl 2xl 3xl full");
static BG_NON_COLOR_EXACT: LazySet = lazy_set!(
    "none auto cover contain bottom center left left-bottom left-top right right-bottom right-top top top-left top-right bottom-left bottom-right repeat no-repeat repeat-x repeat-y repeat-round repeat-space fixed local scroll"
);
static STATIC_STYLE_PROPS: LazySet = lazy_set!(
    "color backgroundColor background padding paddingTop paddingBottom paddingLeft paddingRight margin marginTop marginBottom marginLeft marginRight fontSize borderRadius gap boxShadow"
);
static RAW_COLOR_PATTERN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\[(?:#[0-9a-fA-F]{3,8}\b|(?:rgba?|hsla?|oklch)\()").ok());

static MAGIC_SCALE_PATTERN: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^-?(?:\d+(?:\.\d+)?|\.\d+)(?:px|rem)$").ok());

const CONFLICT_GROUPS: &[(&str, &str)] = &[
    ("rounded", "rounded"),
    (
        "display",
        "block inline-block inline flex inline-flex grid inline-grid hidden table contents",
    ),
    ("position", "static fixed absolute relative sticky"),
    (
        "text-align",
        "text-left text-center text-right text-justify text-start text-end",
    ),
    (
        "text-size",
        "text-xs text-sm text-base text-lg text-xl text-2xl text-3xl text-4xl text-5xl text-6xl text-7xl text-8xl text-9xl",
    ),
    (
        "font-weight",
        "font-thin font-extralight font-light font-normal font-medium font-semibold font-bold font-extrabold font-black",
    ),
];

static TWO_PART_GROUPS: LazyLock<FxHashMap<&'static str, &'static str>> = LazyLock::new(|| {
    TWO_PART_PREFIXES_TEXT
        .split_whitespace()
        .map(|prefix| (prefix, prefix))
        .collect()
});

static SINGLE_PREFIX_GROUPS: LazyLock<FxHashMap<&'static str, &'static str>> = LazyLock::new(|| {
    SINGLE_PREFIXES_TEXT
        .split_whitespace()
        .map(|prefix| (prefix, prefix))
        .collect()
});

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Tailwind Design-Token Discipline",
        summary: "Tailwind arbitrary raw colors, !important hacks, magic arbitrary scale values, conflicting utilities in the same static class literal, and static inline JSX style design-token properties. CSS variables, layout sizes, dynamic style expressions, tests, and .d.ts files are exempt.",
        languages: CheckLanguages::ScriptOnly,
        run: check_tailwind_tokens,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

static EXACT_CONFLICT_GROUPS: LazyLock<FxHashMap<&'static str, &'static str>> = LazyLock::new(exact_conflict_groups);

fn exact_conflict_groups() -> FxHashMap<&'static str, &'static str> {
    let mut groups = FxHashMap::default();
    for (group, members) in CONFLICT_GROUPS {
        for member in members.split_whitespace() {
            groups.insert(member, *group);
        }
    }
    groups
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::checks::boundaries::frontend_a::common::test_cases;
    use crate::checks::boundaries::frontend_a::common::tests::{E, lines, parse};
    use crate::syntax::Language;

    fn run(path: &str, source: &str) -> Vec<Finding> {
        check_tailwind_tokens(&parse(path, Language::Tsx, source))
    }
    test_cases! {
    source, findings;
        flags_arbitrary_raw_colors_and_exempts_css_vars => (|source: &str| run("src/Swatch.tsx", source), concat!(
            "export function Swatch() {\n  return (\n    <div className='bg-[#ff0000] text-[rgb(10,20,30)] border-[rgba(0,0,0,0.5)] fill-[hsl(210,50%,50%)] stroke-[oklch(0.7_0.15_180)]'>\n      <span className='bg-[var(--brand-bg)] text-[var(--fg,#fff)]' />\n    ",
            "  <em className='bg-slate-900' />\n    </div>\n  );\n}\n",
            ), [(3, E); 5]),
        flags_important_hacks_and_ignores_non_class_strings => (|source: &str| run("src/Banner.tsx", source), concat!(
            "export function Banner({ active, status }: { active: boolean; status: string }) {\n  const note = '!important';\n  return (\n    <div className='!bg-red-500 hover:!p-0 text-sm!'>\n      <span className={cn('md:hover:!text-white', clsx({ 'px-4!': acti",
            "ve }))} />\n      <em className={status === '!bad' ? 'p-2' : 'p-4'}>{note}</em>\n    </div>\n  );\n}\n",
            ), [(4, E), (4, E), (4, E), (5, E), (5, E)]),
        flags_magic_arbitrary_scale_values_and_exempts_layout_and_css_funcs => (|source: &str| run("src/Spacing.tsx", source), concat!(
            "export function Spacing() {\n  return (\n    <div className='p-[13px] md:px-[1.25rem] text-[15px] rounded-[6px] gap-x-[14px] leading-[18px] tracking-[0.5px]'>\n      <span className='p-[0px] px-[1px] py-[var(--sp)] pt-[calc(1rem+4px)] text-[clamp(1re",
            "m,2vw,1.5rem)] pb-[min(2rem,4vw)] pl-[max(1rem,2vw)]' />\n      <aside className='w-[320px] h-[48px] max-w-[600px] grid-cols-[200px_1fr]' />\n    </div>\n  );\n}\n",
            ), [(3, E); 7]),
        flags_conflicting_utilities_and_allows_distinct_variants_and_bg_modifiers => (|source: &str| run("src/Conflicts.tsx", source), concat!(
            "export function Conflicts() {\n  return (\n    <div className='px-2 px-4 py-1 py-3 p-2 p-4 bg-red-500 bg-blue-500 hover:bg-red-500 hover:bg-green-500 rounded-md rounded-lg'>\n      <span className='p-4 px-6 bg-cover bg-center bg-no-repeat bg-opacity-",
            "50 bg-slate-900 hover:bg-slate-800 rounded-t-md rounded-b-lg text-sm text-gray-700 text-center' />\n    </div>\n  );\n}\n",
            ), [(3, E); 6]),
    }

    #[test]
    fn flags_static_inline_styles_and_exempts_dynamic_and_custom_props() {
        let source = concat!(
            "export function Box({ themeColor, active }: { themeColor: string; active: boolean }) {\n  return (\n    <div\n      style={{\n        color: '#fff',\n        backgroundColor: 'red',\n        padding: 16,\n        marginTop: -4,\n        fontSize: '14",
            "px',\n        borderRadius: '8px',\n        gap: 8,\n        boxShadow: '0 1px 2px #000',\n        background: themeColor,\n        margin: active ? 8 : 4,\n        '--brand': '#fff',\n        width: '100%',\n      }}\n    />\n  );\n}\n",
        );
        let findings = run("src/Box.tsx", source);
        let expected: Vec<(usize, Severity)> = (5..13).map(|line| (line, E)).collect();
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
