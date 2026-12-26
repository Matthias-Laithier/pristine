mod arrays;
mod hints;
mod regex;
mod runtime;
mod types;

use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};
use hints::{JS_KINDS, KindIds, TS_KINDS, TextHints};

const CHECK_ID: &str = "SAFE-39";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const CALLBACK_KINDS: &[&str] = &["arrow_function", "function_expression"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "TypeScript & JavaScript Async, Runtime, and Type Hygiene",
        summary: concat!(
            "JS/TS async, runtime, and type pitfalls: forEach(async ...), new Promise(async ...), module-level /g or /y ",
            "RegExp .test()/.exec() in functions, O(n^2) accumulator spread in reduce(), 0-arg sort(), and non-unknown ",
            "chained double casts (error); mutating sort()/reverse() inside React components or use* hooks, runtime ",
            "TypeScript enum/namespace, object-literal type assertions, redundant pass-through catch blocks, and wrapped ",
            "Error throws that drop the caught cause (warning). Test files and declaration files (.d.ts/.d.mts/.d.cts) are ",
            "exempt."
        ),
        languages: CheckLanguages::ScriptOnly,
        run: check_script_pitfalls,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::TypeScript | Language::Tsx => TS_KINDS,
        Language::JavaScript => JS_KINDS,
        _ => &[],
    }
}

fn member_function(call: Node<'_>) -> Option<Node<'_>> {
    call.child_by_field_name("function")
        .filter(|function| function.kind() == "member_expression")
}

fn method_name<'text>(parsed: &'text ParsedFile, call: Node<'_>) -> Option<&'text str> {
    let property = member_function(call)?.child_by_field_name("property")?;
    Some(parsed.node_text(property))
}

fn constructor_name<'text>(parsed: &'text ParsedFile, node: Node<'_>) -> Option<&'text str> {
    let constructor = node.child_by_field_name("constructor")?;
    Some(parsed.node_text(constructor))
}

struct PitfallsVisitor<'a> {
    ids: KindIds,
    hints: TextHints,
    calls: Vec<Node<'a>>,
    news: Vec<Node<'a>>,
    catches: Vec<Node<'a>>,
    runtime_ts: Vec<Node<'a>>,
    assertions: Vec<Node<'a>>,
}

impl<'a> FileVisitor<'a> for PitfallsVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        let id = node.kind_id();
        if self.hints.calls && id == self.ids.call {
            self.calls.push(node);
        } else if self.hints.promises && id == self.ids.new_expr {
            self.news.push(node);
        } else if self.hints.catches && id == self.ids.catch_clause {
            self.catches.push(node);
        } else if self.hints.runtime_ts
            && (id == self.ids.enum_decl || id == self.ids.internal_module || id == self.ids.module)
        {
            self.runtime_ts.push(node);
        } else if self.hints.assertions && (id == self.ids.as_expr || id == self.ids.type_assertion) {
            self.assertions.push(node);
        }
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let mut findings = runtime::foreach_findings(parsed, &self.calls);
        findings.extend(runtime::promise_findings(parsed, &self.news));
        findings.extend(regex::regex_findings(parsed, &self.calls));
        findings.extend(runtime::silent_catch_findings(parsed, &self.calls));
        findings.extend(arrays::array_findings(parsed, &self.calls));
        findings.extend(types::type_findings(parsed, &self.runtime_ts, &self.assertions));
        findings.extend(runtime::error_findings(parsed, &self.catches));
        if findings.len() > 1 {
            findings.sort_by_key(|finding| finding.line);
        }
        out.extend(findings);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if !parsed.language.is_script()
        || parsed.is_test
        || DECLARATION_SUFFIXES.iter().any(|suffix| parsed.path.ends_with(suffix))
    {
        return None;
    }
    let hints = TextHints::from_parsed(parsed);
    hints.any().then(|| {
        Box::new(PitfallsVisitor {
            ids: KindIds::for_language(parsed.language),
            hints,
            calls: Vec::new(),
            news: Vec::new(),
            catches: Vec::new(),
            runtime_ts: Vec::new(),
            assertions: Vec::new(),
        }) as Box<dyn FileVisitor<'a> + 'a>
    })
}

pub fn check_script_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

#[cfg(test)]
mod tests;
