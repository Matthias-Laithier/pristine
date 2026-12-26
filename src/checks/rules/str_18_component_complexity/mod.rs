mod jsx_ternaries;
mod rules;
#[cfg(test)]
mod tests;
use crate::checks::boundaries::frontend_a::common::{
    LazySet, NodeMap, SCRIPT_FN_KINDS, SCRIPT_LANGUAGES_SET, ScriptContext, TS_LANGUAGES, callee_text, check_finding,
    enclosing_body_function, is_eligible, lazy_set, non_comment_children, text_of,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::{FUNCTION_KINDS, Language, ParsedFile, kind_id_for, named_children};
use jsx_ternaries::nested_jsx_ternary_finding;
use rules::{StateTracker, boolean_props_finding};
use rustc_hash::FxHashMap;
use tree_sitter::Node;
const CHECK_ID: &str = "STR-18";
const STATE_WARNING_THRESHOLD: usize = 5;
const STATE_ERROR_THRESHOLD: usize = 7;
const BOOL_PROPS_WARNING_THRESHOLD: usize = 4;
const BOOL_PROPS_ERROR_THRESHOLD: usize = 6;
const MIN_NESTED_TERNARIES: usize = 2;
const STATE_FIX: &str =
    "consolidate related state into useReducer, a single discriminated-union state object, or a form library";

const TERNARY_FIX: &str = "extract conditional JSX into early returns or a helper";
const BOOL_PROPS_FIX: &str = "boolean prop explosion creates invalid state combinations; replace mutually exclusive flags with a discriminated union 'variant' prop";
const SCRIPT_KINDS: &[&str] = &[
    "call_expression",
    "ternary_expression",
    "interface_declaration",
    "type_alias_declaration",
];

static USE_STATE_CALLEES: LazySet = lazy_set!("useState React.useState");
static BOOL_UNION_PARTS: LazySet = lazy_set!("boolean undefined");
pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "React Component State Soup, Nested JSX Ternaries, and Boolean Prop Explosion",
        summary: concat!(
            "PascalCase React components or custom use* hooks with 5+ (warning) or 7+ (error) direct useState / React.useState calls, nested ternary expressions whose branches contain JSX, and *Props interfaces or object type aliases with 4+ (warning) or ",
            "6+ (error) optional boolean props in JS/TS/JSX/TSX. Tests and .d.ts are exempt.",
        ),
        languages: CheckLanguages::ScriptOnly,
        run: check_component_complexity,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

#[derive(Clone, Copy)]
struct ComplexityKindIds {
    call: u16,
    ternary: u16,
    interface_decl: u16,
    type_alias: u16,
}

impl ComplexityKindIds {
    fn for_language(language: Language) -> Self {
        Self {
            call: kind_id_for(language, "call_expression"),
            ternary: kind_id_for(language, "ternary_expression"),
            interface_decl: kind_id_for(language, "interface_declaration"),
            type_alias: kind_id_for(language, "type_alias_declaration"),
        }
    }
}

struct ComplexityVisitor<'a> {
    ids: ComplexityKindIds,
    check_state: bool,
    check_ternary: bool,
    check_props: bool,
    state: StateTracker<'a>,
    ternaries: Vec<Finding>,
    props: Vec<Finding>,
}

impl<'a> FileVisitor<'a> for ComplexityVisitor<'a> {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.check_state && id == self.ids.call {
            self.state.record_call(parsed, node);
        } else if self.check_ternary && id == self.ids.ternary {
            if let Some(hit) = nested_jsx_ternary_finding(parsed, node, self.ids.ternary) {
                self.ternaries.push(hit);
            }
        } else if self.check_props
            && (id == self.ids.interface_decl || id == self.ids.type_alias)
            && let Some(hit) = boolean_props_finding(parsed, node, id == self.ids.interface_decl)
        {
            self.props.push(hit);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let mut findings = if self.check_state {
            self.state.finish(parsed)
        } else {
            Vec::new()
        };
        findings.extend(self.ternaries);
        findings.extend(self.props);
        if findings.len() > 1 {
            findings.sort_by_key(|finding| finding.line);
        }
        out.extend(findings);
    }
}

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_script() { SCRIPT_KINDS } else { &[] }
}

fn complexity_hints(parsed: &ParsedFile) -> (bool, bool, bool) {
    let text = &parsed.text;
    let check_state = text
        .match_indices("useState")
        .nth(STATE_WARNING_THRESHOLD - 1)
        .is_some();
    let check_ternary =
        text.contains('<') && text.contains(':') && text.match_indices('?').nth(MIN_NESTED_TERNARIES - 1).is_some();
    let check_props = TS_LANGUAGES.contains(&parsed.language)
        && text.contains("Props")
        && text
            .match_indices("boolean")
            .nth(BOOL_PROPS_WARNING_THRESHOLD - 1)
            .is_some();
    (check_state, check_ternary, check_props)
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !is_eligible(parsed, SCRIPT_LANGUAGES_SET, true) {
        return None;
    }
    let (check_state, check_ternary, check_props) = complexity_hints(parsed);
    if !check_state && !check_ternary && !check_props {
        return None;
    }
    Some(Box::new(ComplexityVisitor {
        ids: ComplexityKindIds::for_language(parsed.language),
        check_state,
        check_ternary,
        check_props,
        state: StateTracker::default(),
        ternaries: Vec::new(),
        props: Vec::new(),
    }))
}

pub fn check_component_complexity(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
