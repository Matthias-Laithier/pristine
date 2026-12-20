mod maps;
mod navigation;
mod nextjs;
mod state;
#[cfg(test)]
mod tests;
use crate::checks::boundaries::frontend_b::common::{
    FETCH_CALLEES, LazySet, SCRIPT_FN_KINDS, ScriptContext, callee_text, check_finding, children, eligible,
    enclosing_body_function, file_name, is_jsx_language, lazy_set, non_comment_children, outer_nodes, parent_has,
    parent_member_call, scope_role, subtree, tail, text, trim_quotes, unwrap_parens,
};
use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::JSX_KINDS;
use crate::syntax::{FUNCTION_KINDS, ParsedFile, line_of, named_children};
use maps::{imperative_dom_findings, jsx_map_findings};
use navigation::nextjs_trap_findings;
use nextjs::{client_boundary_findings, server_action_findings};
use regex::Regex;
use rustc_hash::FxHashSet;
use state::mutation_state_findings;
use std::sync::LazyLock;
use tree_sitter::Node;
const CHECK_ID: &str = "SAFE-41";
const USE_STATE_CALLEES: &[&str] = &["useState", "React.useState"];
const QUERY_HOOKS: &[&str] = &["useQuery", "useSuspenseQuery", "useInfiniteQuery"];

const QUERY_LOADING_NAMES: &[&str] = &["isLoading", "loading", "isFetching", "fetching"];
const DOM_TOKENS: &[&str] = &["getElementById", "querySelector", "appendChild", "innerHTML"];
const MIN_JSX_MAP_PROPS: usize = 2;
const MUTATION_STATE_MSG: &str = "use mutation.isPending instead of duplicating loading state with useState";
const QUERY_STATE_MSG: &str =
    "use query.isPending or query.isFetching instead of duplicating loading state with useState";

const JSX_MAP_MSG: &str = "building a JSX element map in render eagerly creates every branch; use a switch/helper component or hoist static elements to module scope";
const IMPERATIVE_DOM_MSG: &str = "avoid imperative DOM manipulation in React components; use refs and declarative JSX";
const CLIENT_ROUTE_MSG: &str = "avoid marking Next.js App Router page/layout files as 'use client'; keep routes as Server Components and push 'use client' down to interactive leaf components";
const SERVER_ACTION_MSG: &str = "Server Actions are public HTTP endpoints; validate inputs at runtime with a schema (e.g. Zod safeParse) before mutating state";
const REDIRECT_TRY_MSG: &str = "Next.js '{}()' throws an internal control-flow error; calling it inside try/catch breaks navigation — move it outside try or re-throw it";
const CLIENT_ENV_EXPOSURE_MSG: &str = "client-exposed env var '{}' leaks a secret into the browser bundle; move it to server-only code without the NEXT_PUBLIC_/VITE_ prefix";
static CLIENT_SECRET_ENV_RE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\A((?:NEXT_PUBLIC|VITE)_[A-Z0-9_]*(?:SECRET|PRIVATE|PASSWORD|TOKEN|DATABASE_URL|API_KEY|SIGNING_KEY)[A-Z0-9_]*)\z").ok()
});

static LOADING_STATE_NAMES: LazySet =
    lazy_set!("isLoading loading isSubmitting submitting isSaving saving isPending pending");

static SERVER_ONLY_MODULES: LazySet = lazy_set!(
    "fs fs/promises path child_process crypto server-only @prisma/client drizzle-orm pg ioredis better-sqlite3 next/headers"
);
pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "React, Next.js, and Frontend Agent Patterns",
    summary: concat!(
        "Frontend agent anti-patterns in JS/TS/JSX/TSX: manual loading/pending useState(false) duplicating useMutation.isPending or useQuery.isPending/isFetching, JSX element maps built and dynamically indexed inside component render bodies, imperative ",
        "DOM queries or innerHTML writes inside React components, 'use client' on Next.js App Router page/layout files, server-only module imports in 'use client' files, and unvalidated 'use server' Server Actions mutating state without schema parsing. ",
        "Tests and .d.ts are exempt.",
    ),
    languages: CheckLanguages::ScriptOnly,
    run: check_agent_patterns,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
fn jsx_prop_count(node: Node<'_>) -> usize {
    named_children(node)
        .into_iter()
        .filter(|child| child.kind() == "pair")
        .filter(|child| {
            unwrap_parens(child.child_by_field_name("value")).is_some_and(|value| JSX_KINDS.contains(&value.kind()))
        })
        .count()
}

fn agent_finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    check_finding!(parsed, node, severity, message)
}

fn directive_node<'a>(parsed: &'a ParsedFile, container: Node<'a>, target: &str) -> Option<Node<'a>> {
    for child in named_children(container) {
        if child.kind() == "comment" {
            continue;
        }
        if child.kind() != "expression_statement" {
            return None;
        }
        let inner = if child.named_child_count() == 1 {
            child.named_child(0)
        } else {
            None
        };
        let inner = inner.filter(|node| node.kind() == "string")?;
        if trim_quotes(text(parsed, Some(inner))) == target {
            return Some(child);
        }
    }
    None
}

fn react_slop_findings<'a>(cx: &ScriptContext<'a>) -> Vec<Finding> {
    let parsed = cx.parsed;
    let mut findings = Vec::new();
    if parsed.text.contains("useState") && (parsed.text.contains("useMutation") || parsed.text.contains("Query")) {
        findings.extend(mutation_state_findings(cx));
    }
    if !is_jsx_language(parsed.language) || !parsed.text.contains('<') || !cx.has_jsx() {
        return findings;
    }
    if parsed.text.contains('[') {
        findings.extend(jsx_map_findings(cx));
    }
    if DOM_TOKENS.iter().any(|token| parsed.text.contains(token)) {
        findings.extend(imperative_dom_findings(cx));
    }
    findings
}

fn nextjs_findings(parsed: &ParsedFile) -> Vec<Finding> {
    let mut findings = Vec::new();
    if parsed.text.contains("use client")
        && let Some(directive) = directive_node(parsed, parsed.root(), "use client")
    {
        findings.extend(client_boundary_findings(parsed, directive));
    }
    if parsed.text.contains("use server") {
        let file_level = directive_node(parsed, parsed.root(), "use server").is_some();
        findings.extend(server_action_findings(parsed, file_level));
    }
    findings
}

pub fn check_agent_patterns(parsed: &ParsedFile) -> Vec<Finding> {
    if !eligible(parsed) {
        return Vec::new();
    }
    let cx = ScriptContext::new(parsed);
    let mut findings = react_slop_findings(&cx);
    findings.extend(nextjs_findings(parsed));
    findings.extend(nextjs_trap_findings(parsed));
    if findings.len() > 1 {
        findings.sort_by_key(|finding| finding.line);
    }
    findings
}
