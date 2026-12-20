use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck, FileVisitor, FindingScope, NodeVisitor, VisitorFileCheck};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::{Language, ParsedFile, line_of};

mod lookups;
mod rust;
#[cfg(test)]
mod tests;

use lookups::{
    PYTHON_CALLEE_KINDS, SCRIPT_CALLEE_KINDS, call_lookup, has_built_string_hint, has_lookup_token, lookup_finding,
};
use rust::rust_wildcard_finding;

pub const CHECK_ID: &str = "STR-11";
const WILDCARD_FIX: &str = "import each name you use from the module that defines it";
const REEXPORT_FIX: &str = "import from the defining module; only a package entry point such as index.ts re-exports";
const ENTRY_POINT_STEMS: &[&str] = &["index", "__init__"];

pub const CHECK: VisitorFileCheck = VisitorFileCheck {
    check: FileCheck {
        check_id: CHECK_ID,
        anchor: FindingScope::Line,
        title: "Dynamic Names and Wildcard Imports",
        summary: concat!(
            "Python and TypeScript: attribute and module lookups by a name built from a string template or ",
            "concatenation, wildcard imports, and TypeScript re-exports outside a package entry point. ",
            "Rust checks wildcard imports outside tests, except preludes. DEP-4 handles public wildcard re-exports."
        ),
        languages: CheckLanguages::All,
        run: check_greppable_names,
    },
    visitor: NodeVisitor::Stateful {
        kinds: visitor_kinds,
        start: start_visitor,
    },
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = Some(RustCoverage::production(
    "src/wildcards.rs",
    "use crate::orders::*;\npub fn run() {}\n",
));

fn visitor_kinds(language: Language) -> &'static [&'static str] {
    match language {
        Language::Rust => &["use_wildcard"],
        Language::Python => &["call", "wildcard_import"],
        lang if lang.is_script() => &["call_expression", "import", "export_statement"],
        _ => &[],
    }
}

pub(super) fn finding(parsed: &ParsedFile, node: Node<'_>, severity: Severity, message: impl Into<String>) -> Finding {
    Finding::code(&parsed.path, line_of(node), CHECK_ID, severity, message)
}

pub(super) fn wildcard_finding(parsed: &ParsedFile, node: Node<'_>) -> Finding {
    finding(
        parsed,
        node,
        Severity::Error,
        format!("wildcard import; {WILDCARD_FIX}"),
    )
}

fn is_entry_point(parsed: &ParsedFile) -> bool {
    let stem = parsed
        .pure_path()
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.split('.').next())
        .unwrap_or("");
    ENTRY_POINT_STEMS.contains(&stem)
}

struct GreppableVisitor {
    root_id: usize,
    check_calls: bool,
    check_import: bool,
    check_extra: bool,
    primary: Vec<Finding>,
    secondary: Vec<Finding>,
}

impl GreppableVisitor {
    fn visit_script_import(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        let Some(call) = node.parent().filter(|parent| parent.kind() == "call_expression") else {
            return;
        };
        if let Some(hit) = lookup_finding(parsed, call, "import", 0) {
            self.primary.push(hit);
        }
    }

    fn visit_script_export(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        if node.parent().is_some_and(|parent| parent.id() == self.root_id)
            && node.child_by_field_name("source").is_some()
        {
            self.secondary.push(finding(
                parsed,
                node,
                Severity::Warning,
                format!("re-export; {REEXPORT_FIX}"),
            ));
        }
    }

    fn visit_script(&mut self, parsed: &ParsedFile, node: Node<'_>) {
        match node.kind() {
            "call_expression" if self.check_calls => {
                if let Some(hit) = call_lookup(parsed, node, SCRIPT_CALLEE_KINDS) {
                    self.primary.push(hit);
                }
            }
            "import" if self.check_import => self.visit_script_import(parsed, node),
            "export_statement" if self.check_extra => self.visit_script_export(parsed, node),
            _ => {}
        }
    }
}

impl<'a> FileVisitor<'a> for GreppableVisitor {
    fn visit(&mut self, parsed: &'a ParsedFile, node: Node<'a>) {
        match node.kind() {
            "use_wildcard" => {
                if let Some(hit) = rust_wildcard_finding(parsed, node) {
                    self.primary.push(hit);
                }
            }
            "call" if self.check_calls => {
                if let Some(hit) = call_lookup(parsed, node, PYTHON_CALLEE_KINDS) {
                    self.primary.push(hit);
                }
            }
            "wildcard_import" if self.check_extra => self.secondary.push(wildcard_finding(parsed, node)),
            _ => self.visit_script(parsed, node),
        }
    }

    fn finish(self: Box<Self>, _parsed: &'a ParsedFile, out: &mut Vec<Finding>) {
        out.extend(self.primary);
        out.extend(self.secondary);
    }
}

fn visitor_flags(parsed: &ParsedFile) -> Option<(bool, bool, bool)> {
    let text = &parsed.text;
    match parsed.language {
        Language::Rust => Some((
            false,
            false,
            !parsed.is_test && text.contains('*') && text.contains("use"),
        )),
        Language::Python => Some((
            has_built_string_hint(text, true) && has_lookup_token(text),
            false,
            text.contains('*'),
        )),
        lang if lang.is_script() => {
            let hint = has_built_string_hint(text, false);
            let calls = hint && has_lookup_token(text);
            let import = hint && !calls && text.contains("import");
            let reexports = text.contains("export") && text.contains("from") && !is_entry_point(parsed);
            Some((calls, import, reexports))
        }
        _ => None,
    }
}

fn start_visitor<'a>(parsed: &'a ParsedFile) -> Option<Box<dyn FileVisitor<'a> + 'a>> {
    let (check_calls, check_import, check_extra) = visitor_flags(parsed)?;
    (check_calls || check_import || check_extra).then(|| {
        Box::new(GreppableVisitor {
            root_id: parsed.root().id(),
            check_calls,
            check_import,
            check_extra,
            primary: Vec::new(),
            secondary: Vec::new(),
        }) as _
    })
}

fn check_greppable_names(parsed: &ParsedFile) -> Vec<Finding> {
    CHECK.visitor.run(parsed)
}
