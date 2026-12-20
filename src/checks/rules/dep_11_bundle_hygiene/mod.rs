use crate::checks::definitions::{CheckLanguages, FileCheck, FindingScope};
#[cfg(test)]
use crate::checks::rules::RustCoverage;
use crate::imports::paths::basename;
use crate::reports::findings::{Finding, Severity};
use crate::syntax::parsing::subtree_nodes;
use crate::syntax::{ParsedFile, line_of, named_children, node_text};
use rustc_hash::FxHashMap;
use tree_sitter::Node;
#[cfg(test)]
mod bundle_tests;
mod components;
mod exports;
pub const CHECK_ID: &str = "DEP-11";
pub const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
pub const JSX_SUFFIXES: &[&str] = &[".tsx", ".jsx"];
pub const MEGA_BARREL_PACKAGES: &[&str] = &[
    "lucide-react",
    "@mui/icons-material",
    "@heroicons/react",
    "@tabler/icons-react",
    "date-fns",
    "lodash",
    "ramda",
    "recharts",
];
pub const MEGA_BARREL_PREFIXES: &[&str] = &["react-icons/", "@heroicons/"];
pub const CJS_MONOLITH_PACKAGES: &[&str] = &["lodash", "moment"];
pub const BARREL_SELF_SOURCES: &[&str] = &[
    ".",
    "./",
    "./index",
    "./index.ts",
    "./index.tsx",
    "./index.js",
    "./index.jsx",
];
pub const ROUTER_EXPORTS: &[&str] = &[
    "loader",
    "action",
    "clientLoader",
    "clientAction",
    "handle",
    "meta",
    "links",
    "headers",
    "shouldRevalidate",
    "ErrorBoundary",
    "HydrateFallback",
    "Route",
    "metadata",
    "viewport",
    "generateMetadata",
    "generateViewport",
    "generateStaticParams",
    "dynamic",
    "revalidate",
    "runtime",
    "fetchCache",
    "preferredRegion",
    "maxDuration",
];
pub const COMPONENT_HOCS: &[&str] = &["memo", "forwardRef", "lazy", "observer", "styled"];
pub const DEFAULT_HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
pub const TYPE_DECL_KINDS: &[&str] = &["type_alias_declaration", "interface_declaration"];
pub const UNWRAP_EXPR_KINDS: &[&str] = &["parenthesized_expression", "as_expression", "satisfies_expression"];
pub const MAX_REPORTED_EXPORTS: usize = 3;
pub type Bindings = FxHashMap<String, bool>;

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    anchor: FindingScope::Line,
    title: "Vite Fast Refresh and Bundle Tree-Shaking",
    summary: "Mega-barrel namespace imports, root CJS monolith imports, barrel self-imports, and JSX/TSX Fast Refresh hazards (anonymous default components or mixed exports). Framework route exports, tests, stories, and .d.ts are exempt.",
    languages: CheckLanguages::ScriptOnly,
    run: check_bundle_hygiene,
};

#[cfg(test)]
pub const RUST_COVERAGE: Option<RustCoverage> = None;
pub fn has_token(node: Node<'_>, token: &str) -> bool {
    (0..node.child_count()).any(|index| node.child(index).is_some_and(|child| child.kind() == token))
}
pub fn check_bundle_hygiene(parsed: &ParsedFile) -> Vec<Finding> {
    let skip = !parsed.language.is_script()
        || parsed.is_test
        || DECLARATION_SUFFIXES.iter().any(|ending| parsed.path.ends_with(ending))
        || basename(&parsed.path).to_lowercase().contains(".stories.");
    if skip {
        return Vec::new();
    }
    let mut findings = import_findings(parsed);
    findings.extend(exports::fast_refresh_findings(parsed));
    findings
}
fn is_mega_barrel(src: &str) -> bool {
    MEGA_BARREL_PACKAGES.contains(&src) || MEGA_BARREL_PREFIXES.iter().any(|prefix| src.starts_with(prefix))
}
fn has_namespace_import(statement: Node<'_>) -> bool {
    subtree_nodes(statement)
        .iter()
        .any(|node| node.kind() == "namespace_import")
}
fn is_type_only_import(statement: Node<'_>) -> bool {
    if has_token(statement, "type") {
        return true;
    }
    let Some(clause) = named_children(statement)
        .into_iter()
        .find(|child| child.kind() == "import_clause")
    else {
        return false;
    };
    let clause_children = named_children(clause);
    if clause_children.len() != 1 || clause_children[0].kind() != "named_imports" {
        return false;
    }
    let specs: Vec<Node<'_>> = named_children(clause_children[0])
        .into_iter()
        .filter(|child| child.kind() == "import_specifier")
        .collect();
    !specs.is_empty() && specs.iter().all(|spec| has_token(*spec, "type"))
}
fn import_message(src: &str, mega: bool, statement: Node<'_>) -> Option<String> {
    if BARREL_SELF_SOURCES.contains(&src) {
        return Some(format!("barrel self-import '{src}'; import the target directly"));
    }
    if mega && has_namespace_import(statement) {
        return Some(format!("namespace import from '{src}'; use named imports"));
    }
    CJS_MONOLITH_PACKAGES
        .contains(&src)
        .then(|| format!("root CJS import from '{src}'; use subpath/ESM imports"))
}
fn import_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    let source = statement.child_by_field_name("source")?;
    let src = node_text(&parsed.text, source).trim_matches(['\'', '"']);
    let mega = is_mega_barrel(src);
    if !mega && !CJS_MONOLITH_PACKAGES.contains(&src) && !BARREL_SELF_SOURCES.contains(&src) {
        return None;
    }
    if is_type_only_import(statement) {
        return None;
    }
    let message = import_message(src, mega, statement)?;
    Some(Finding::code(
        parsed.path.clone(),
        line_of(statement),
        CHECK_ID,
        Severity::Error,
        message,
    ))
}
fn import_findings(parsed: &ParsedFile) -> Vec<Finding> {
    parsed
        .nodes_of(&["import_statement"])
        .into_iter()
        .filter_map(|statement| import_finding(parsed, statement))
        .collect()
}
