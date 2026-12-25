mod closures;
mod defaults;
mod exceptions;
mod hints;
mod imports;
mod loop_closures;
mod runtime;

use tree_sitter::Node;

use crate::checks::boundaries::execution_b::common;
use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::Finding;
use crate::syntax::{Language, ParsedFile};
use hints::{KindIds, TextHints, VISITOR_KINDS};

const CHECK_ID: &str = "SAFE-40";

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Python Async Hygiene, Mutable Defaults, Closures, and Legacy Packages",
        summary: concat!(
            "Python pitfalls: cargo-cult async def without async operations, asyncio.run() inside async def or library ",
            "modules, deprecated asyncio.get_event_loop(), mutable default arguments and class/dataclass defaults, ",
            "late-binding closures in loops and comprehensions, inline function imports (exempting optional-import try/except, ",
            "__getattr__, and TYPE_CHECKING), legacy packages (jose, passlib, pytz, pkg_resources, distutils, ",
            "async_asgi_testclient), unchained raises inside except blocks, and redundant try/except: raise."
        ),
        languages: CheckLanguages::PythonOnly,
        run: check_python_pitfalls,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    if language == Language::Python {
        VISITOR_KINDS
    } else {
        &[]
    }
}

struct Collected<'a> {
    calls: Vec<Node<'a>>,
    functions: Vec<Node<'a>>,
    defaults: Vec<Node<'a>>,
    classes: Vec<Node<'a>>,
    comprehensions: Vec<Node<'a>>,
    for_loops: Vec<Node<'a>>,
    imports: Vec<Node<'a>>,
    excepts: Vec<Node<'a>>,
    tries: Vec<Node<'a>>,
    finallies: Vec<Node<'a>>,
}

impl<'a> Collected<'a> {
    fn empty() -> Self {
        Self {
            calls: Vec::new(),
            functions: Vec::new(),
            defaults: Vec::new(),
            classes: Vec::new(),
            comprehensions: Vec::new(),
            for_loops: Vec::new(),
            imports: Vec::new(),
            excepts: Vec::new(),
            tries: Vec::new(),
            finallies: Vec::new(),
        }
    }

    fn record(&mut self, ids: &KindIds, hints: &TextHints, id: u16, node: Node<'a>) {
        if hints.calls && id == ids.call {
            self.calls.push(node);
        } else if hints.async_fn && id == ids.function_def {
            self.functions.push(node);
        } else if hints.defaults && (id == ids.default_param || id == ids.typed_default_param) {
            self.defaults.push(node);
        } else if hints.classes && id == ids.class_def {
            self.classes.push(node);
        } else if hints.comprehensions && (id == ids.list_comp || id == ids.dict_comp || id == ids.set_comp) {
            self.comprehensions.push(node);
        } else if hints.for_loops && id == ids.for_stmt {
            self.for_loops.push(node);
        } else if hints.imports && (id == ids.import_stmt || id == ids.import_from_stmt) {
            self.imports.push(node);
        } else if hints.excepts && id == ids.except_clause {
            self.excepts.push(node);
        } else if hints.tries && id == ids.try_stmt {
            self.tries.push(node);
        } else if hints.finallies && id == ids.finally_clause {
            self.finallies.push(node);
        }
    }
}

struct PythonPitfallsVisitor<'a> {
    ids: KindIds,
    hints: TextHints,
    collected: Collected<'a>,
}

impl<'a> FileVisitor<'a> for PythonPitfallsVisitor<'a> {
    fn visit(&mut self, _parsed: &'a ParsedFile, node: Node<'a>) {
        self.collected.record(&self.ids, &self.hints, node.kind_id(), node);
    }

    fn finish(self: Box<Self>, parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        let bindings = if self.hints.bindings {
            crate::clients::syntax::import_bindings(parsed)
        } else {
            Default::default()
        };
        let c = &self.collected;
        let mut findings = runtime::cargo_cult_async_findings(parsed, &c.functions);
        findings.extend(runtime::asyncio_call_findings(parsed, &bindings, &c.calls));
        findings.extend(defaults::mutable_default_findings(parsed, &bindings, &c.defaults));
        findings.extend(defaults::class_attribute_findings(parsed, &bindings, &c.classes));
        findings.extend(closures::closure_trap_findings(parsed, &c.comprehensions, &c.for_loops));
        findings.extend(imports::import_findings(parsed, &c.imports));
        findings.extend(exceptions::exception_findings(parsed, &c.excepts, &c.tries));
        findings.extend(runtime::runtime_footgun_findings(
            parsed,
            &bindings,
            &c.calls,
            &c.finallies,
        ));
        findings.sort_by(|left, right| {
            left.line
                .cmp(&right.line)
                .then_with(|| left.message.cmp(&right.message))
        });
        out.extend(findings);
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    if parsed.language != Language::Python {
        return None;
    }
    let hints = TextHints::from_parsed(parsed);
    hints.any().then(|| {
        Box::new(PythonPitfallsVisitor {
            ids: KindIds::python(),
            hints,
            collected: Collected::empty(),
        }) as Box<dyn FileVisitor<'a> + 'a>
    })
}

pub fn check_python_pitfalls(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}

#[cfg(test)]
mod tests;
