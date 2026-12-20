mod boundaries;
#[cfg(test)]
mod tests;

use rustc_hash::FxHashSet;
use tree_sitter::Node;

use crate::checks::core::rust_quality::{
    is_exempt_rust_file, is_in_test, method_call_parts, sort_and_dedup, unwrap_parens,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of, named_children};
use boundaries::{collect_pattern_literals, enum_target_name, in_parsing_boundary};

const CHECK_ID: &str = "STR-32";
const MIN_DOMAIN_LITERALS: usize = 3;

const DOMAIN_STATE_NAMES: &[&str] = &[
    "status",
    "state",
    "role",
    "phase",
    "stage",
    "mode",
    "tier",
    "severity",
    "priority",
    "outcome",
    "verdict",
    "lifecycle",
    "visibility",
    "health",
    "env",
    "environment",
];

const STRING_VIEW_METHODS: &[&str] = &[
    "as_str",
    "as_deref",
    "trim",
    "to_lowercase",
    "to_ascii_lowercase",
    "to_uppercase",
    "to_ascii_uppercase",
];

const MATCH_KINDS: &[&str] = &["match_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Stringly Typed Finite Domain States",
        summary: concat!(
            "Rust match expressions dispatching a finite domain state/status/role/phase/stage/mode/tier/severity/",
            "priority/outcome string on 3+ domain string literals (warning); model finite states as a Rust enum. ",
            "Parsing boundaries (From, FromStr, TryFrom, Deserialize, parse_*/from_str), matches converting directly ",
            "to one enum type (including Some/Ok wrappers), and test scopes are exempt."
        ),
        languages: CheckLanguages::RustOnly,
        run: check_domain_states,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/states.rs",
    "fn rate(order_status: &str) -> u8 {\n    match order_status { \"pending\" => 1, \"active\" => 2, \"closed\" => 3, _ => 0 }\n}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language.is_rust() { MATCH_KINDS } else { &[] }
}

struct DomainStatesVisitor(Vec<Finding>);

impl<'a> FileVisitor<'a> for DomainStatesVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        if !is_in_test(parsed, node)
            && !in_parsing_boundary(parsed, node)
            && let Some(hit) = match_finding(parsed, node)
        {
            self.0.push(hit);
        }
    }

    fn finish(mut self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        sort_and_dedup(&mut self.0);
        out.extend(self.0);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    (!is_exempt_rust_file(parsed)).then(|| Box::new(DomainStatesVisitor(Vec::new())) as _)
}

fn check_domain_states(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

fn match_finding(parsed: &ParsedFile, node: Node<'_>) -> Option<Finding> {
    let value = node.child_by_field_name("value")?;
    let ident = domain_subject_ident(parsed, value)?;
    let body = node.child_by_field_name("body")?;
    let (literals, converts_to_single_enum) = inspect_domain_arms(parsed, body);
    if literals.len() < MIN_DOMAIN_LITERALS || converts_to_single_enum {
        return None;
    }
    let message = format!(
        "match on stringly typed domain value '{ident}' dispatches on {} string literals; model finite states as a Rust enum",
        literals.len()
    );
    Some(Finding::code(
        parsed.path.clone(),
        line_of(node),
        CHECK_ID,
        Severity::Warning,
        message,
    ))
}

fn domain_subject_ident<'a>(parsed: &'a ParsedFile, expr: Node<'a>) -> Option<&'a str> {
    let base = unwrap_string_view(parsed, expr);
    let ident = match base.kind() {
        "identifier" => parsed.node_text(base),
        "field_expression" => parsed.node_text(base.child_by_field_name("field")?),
        _ => return None,
    };
    is_domain_state_name(ident).then_some(ident)
}

fn unwrap_string_view<'a>(parsed: &'a ParsedFile, mut node: Node<'a>) -> Node<'a> {
    while let Some(next) = peel_string_view_step(parsed, unwrap_parens(node)) {
        node = next;
    }
    unwrap_parens(node)
}

fn peel_string_view_step<'a>(parsed: &'a ParsedFile, node: Node<'a>) -> Option<Node<'a>> {
    match node.kind() {
        "reference_expression" | "dereference_expression" => {
            node.child_by_field_name("value").or_else(|| node.named_child(0))
        }
        "call_expression" => {
            let (receiver, method, args, _) = method_call_parts(parsed, node)?;
            (args.named_child_count() == 0 && STRING_VIEW_METHODS.contains(&method)).then_some(receiver)
        }
        _ => None,
    }
}

fn is_domain_state_name(ident: &str) -> bool {
    let lower = ident.to_ascii_lowercase();
    DOMAIN_STATE_NAMES
        .iter()
        .any(|name| lower == *name || lower.ends_with(&format!("_{name}")))
}

fn inspect_domain_arms<'a>(parsed: &'a ParsedFile, body: Node<'a>) -> (FxHashSet<&'a str>, bool) {
    let mut literals = FxHashSet::default();
    let mut target_enums: FxHashSet<&'a str> = FxHashSet::default();
    let mut all_arms_enum = true;
    for arm in named_children(body).into_iter().filter(|n| n.kind() == "match_arm") {
        all_arms_enum &= inspect_arm(parsed, arm, &mut literals, &mut target_enums);
    }
    (literals, all_arms_enum && target_enums.len() == 1)
}

fn inspect_arm<'a>(
    parsed: &'a ParsedFile,
    arm: Node<'a>,
    literals: &mut FxHashSet<&'a str>,
    target_enums: &mut FxHashSet<&'a str>,
) -> bool {
    let before = literals.len();
    if let Some(pattern) = arm.child_by_field_name("pattern") {
        collect_pattern_literals(parsed, pattern, literals);
    }
    if literals.len() == before {
        return true;
    }
    let Some(enum_name) = arm
        .child_by_field_name("value")
        .and_then(|v| enum_target_name(parsed, v))
    else {
        return false;
    };
    target_enums.insert(enum_name);
    true
}
