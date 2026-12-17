//! DEP-11: Vite Fast Refresh and bundle tree-shaking hazards.

use rustc_hash::FxHashMap;
use tree_sitter::Node;

use crate::checks::definitions::{CheckLanguages, FileCheck};
use crate::reports::findings::{Finding, Severity};
use crate::syntax::calls::callee_of;
use crate::syntax::parsing::{JSX_KINDS, returns_jsx, subtree_nodes};
use crate::syntax::{ParsedFile, line_of, named_children, node_text};

const CHECK_ID: &str = "DEP-11";
const DECLARATION_SUFFIXES: &[&str] = &[".d.ts", ".d.mts", ".d.cts"];
const JSX_SUFFIXES: &[&str] = &[".tsx", ".jsx"];
const MEGA_BARREL_PACKAGES: &[&str] = &[
    "lucide-react",
    "@mui/icons-material",
    "@heroicons/react",
    "@tabler/icons-react",
    "date-fns",
    "lodash",
    "ramda",
    "recharts",
];
const MEGA_BARREL_PREFIXES: &[&str] = &["react-icons/", "@heroicons/"];
const CJS_MONOLITH_PACKAGES: &[&str] = &["lodash", "moment"];
const BARREL_SELF_SOURCES: &[&str] = &[
    ".",
    "./",
    "./index",
    "./index.ts",
    "./index.tsx",
    "./index.js",
    "./index.jsx",
];
const ROUTER_EXPORTS: &[&str] = &[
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
const COMPONENT_HOCS: &[&str] = &["memo", "forwardRef", "lazy", "observer", "styled"];
const DEFAULT_HOC_WRAPPERS: &[&str] = &["memo", "React.memo", "forwardRef", "React.forwardRef"];
const TYPE_DECL_KINDS: &[&str] = &["type_alias_declaration", "interface_declaration"];
const UNWRAP_EXPR_KINDS: &[&str] = &["parenthesized_expression", "as_expression", "satisfies_expression"];
const MAX_REPORTED_EXPORTS: usize = 3;
const SUMMARY: &str = "Mega-barrel namespace imports, root CJS monolith imports, barrel self-imports, and JSX/TSX Fast Refresh hazards (anonymous default components or mixed exports). Framework route exports, tests, stories, and .d.ts are exempt.";

fn has_token(node: Node<'_>, token: &str) -> bool {
    (0..node.child_count()).any(|index| node.child(index).is_some_and(|child| child.kind() == token))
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

fn import_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    let source = statement.child_by_field_name("source")?;
    let src = node_text(&parsed.text, source).trim_matches(['\'', '"']);
    let mega = MEGA_BARREL_PACKAGES.contains(&src) || MEGA_BARREL_PREFIXES.iter().any(|prefix| src.starts_with(prefix));
    if !mega && !CJS_MONOLITH_PACKAGES.contains(&src) && !BARREL_SELF_SOURCES.contains(&src) {
        return None;
    }
    if is_type_only_import(statement) {
        return None;
    }
    let message = if BARREL_SELF_SOURCES.contains(&src) {
        format!("barrel self-import '{src}'; import the target directly")
    } else if mega
        && subtree_nodes(statement)
            .iter()
            .any(|node| node.kind() == "namespace_import")
    {
        format!("namespace import from '{src}'; use named imports")
    } else if CJS_MONOLITH_PACKAGES.contains(&src) {
        format!("root CJS import from '{src}'; use subpath/ESM imports")
    } else {
        return None;
    };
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

fn unwrap_parsed<'a>(parsed: &ParsedFile, node: Node<'a>, unwrap_hocs: bool) -> Node<'a> {
    let mut current = node;
    while UNWRAP_EXPR_KINDS.contains(&current.kind()) {
        let children = named_children(current);
        let Some(first) = children.first() else {
            break;
        };
        current = *first;
    }
    while unwrap_hocs && current.kind() == "call_expression" {
        let callee = callee_of(&parsed.text, current);
        if !DEFAULT_HOC_WRAPPERS.contains(&callee.as_ref()) {
            break;
        }
        let Some(arguments) = current.child_by_field_name("arguments") else {
            break;
        };
        let children = named_children(arguments);
        let Some(first) = children.first() else {
            break;
        };
        current = unwrap_parsed(parsed, *first, false);
    }
    current
}

fn is_component_class(parsed: &ParsedFile, node: Node<'_>) -> bool {
    let heritage = named_children(node)
        .into_iter()
        .find(|child| child.kind() == "class_heritage")
        .map(|child| node_text(&parsed.text, child))
        .unwrap_or("");
    if heritage.contains("Component") {
        return true;
    }
    node.child_by_field_name("body").is_some_and(|body| {
        subtree_nodes(body)
            .iter()
            .any(|child| JSX_KINDS.contains(&child.kind()))
    })
}

fn is_component_call(parsed: &ParsedFile, node: Node<'_>) -> bool {
    if node.kind() != "call_expression" {
        return false;
    }
    let callee = callee_of(&parsed.text, node);
    if callee.is_empty() {
        return false;
    }
    let last = callee.rsplit('.').next().unwrap_or("");
    COMPONENT_HOCS.contains(&last) || callee.starts_with("styled.") || callee.starts_with("styled(")
}

fn is_component_value(
    parsed: &ParsedFile,
    name: &str,
    value: Option<Node<'_>>,
    bindings: &FxHashMap<String, bool>,
) -> bool {
    let Some(value) = value else {
        return false;
    };
    if !name.chars().next().is_some_and(char::is_uppercase) {
        return false;
    }
    let expr = unwrap_parsed(parsed, value, false);
    match expr.kind() {
        "arrow_function" | "function_expression" => name.chars().any(char::is_lowercase) || returns_jsx(expr),
        "call_expression" => is_component_call(parsed, expr),
        "class" => is_component_class(parsed, expr),
        "identifier" => bindings.get(node_text(&parsed.text, expr)).copied().unwrap_or(false),
        _ => false,
    }
}

fn declaration_entries<'a>(
    parsed: &ParsedFile,
    declaration: Node<'a>,
    bindings: &FxHashMap<String, bool>,
) -> Vec<(Node<'a>, String, bool)> {
    let name = declaration
        .child_by_field_name("name")
        .map(|node| node_text(&parsed.text, node))
        .unwrap_or("");
    match declaration.kind() {
        "function_declaration" if !name.is_empty() => vec![(
            declaration,
            name.to_string(),
            name.chars().next().is_some_and(char::is_uppercase)
                && (name.chars().any(char::is_lowercase) || returns_jsx(declaration)),
        )],
        "class_declaration" | "enum_declaration" if !name.is_empty() => vec![(
            declaration,
            name.to_string(),
            declaration.kind() == "class_declaration"
                && name.chars().next().is_some_and(char::is_uppercase)
                && is_component_class(parsed, declaration),
        )],
        "lexical_declaration" | "variable_declaration" => named_children(declaration)
            .into_iter()
            .filter(|item| item.kind() == "variable_declarator")
            .filter_map(|item| {
                let target = item.child_by_field_name("name")?;
                if target.kind() != "identifier" {
                    return None;
                }
                let item_name = node_text(&parsed.text, target);
                if item_name.is_empty() {
                    return None;
                }
                Some((
                    item,
                    item_name.to_string(),
                    is_component_value(parsed, item_name, item.child_by_field_name("value"), bindings),
                ))
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn collect_local_bindings(parsed: &ParsedFile) -> FxHashMap<String, bool> {
    let mut bindings: FxHashMap<String, bool> = FxHashMap::default();
    for statement in named_children(parsed.root()) {
        let declaration = if statement.kind() == "export_statement" {
            statement.child_by_field_name("declaration")
        } else {
            Some(statement)
        };
        let Some(declaration) = declaration else {
            continue;
        };
        for (_, name, is_component) in declaration_entries(parsed, declaration, &bindings) {
            bindings.insert(name, is_component);
        }
    }
    bindings
}

fn anonymous_default_finding(parsed: &ParsedFile, statement: Node<'_>) -> Option<Finding> {
    if !has_token(statement, "default") {
        return None;
    }
    let value = statement.child_by_field_name("value")?;
    let inner = unwrap_parsed(parsed, value, true);
    let is_anonymous = inner.kind() == "arrow_function"
        || (inner.kind() == "function_expression" && inner.child_by_field_name("name").is_none());
    if !is_anonymous || !returns_jsx(inner) {
        return None;
    }
    Some(Finding::code(
        parsed.path.clone(),
        line_of(statement),
        CHECK_ID,
        Severity::Warning,
        "anonymous default-exported React component breaks Vite Fast Refresh; use a named component",
    ))
}

fn classify_export<'a>(
    parsed: &ParsedFile,
    statement: Node<'a>,
    bindings: &FxHashMap<String, bool>,
) -> Vec<(Node<'a>, String, bool)> {
    if has_token(statement, "type") || statement.child_by_field_name("source").is_some() {
        return Vec::new();
    }
    if let Some(declaration) = statement.child_by_field_name("declaration") {
        let entries = if TYPE_DECL_KINDS.contains(&declaration.kind()) {
            Vec::new()
        } else {
            declaration_entries(parsed, declaration, bindings)
        };
        return entries
            .into_iter()
            .filter(|(_, name, _)| !ROUTER_EXPORTS.contains(&name.as_str()))
            .collect();
    }
    if has_token(statement, "default")
        && let Some(value) = statement.child_by_field_name("value")
    {
        let inner = unwrap_parsed(parsed, value, true);
        if inner.kind() == "identifier" {
            let name = node_text(&parsed.text, inner);
            return match bindings.get(name) {
                Some(is_component) if !ROUTER_EXPORTS.contains(&name) => {
                    vec![(statement, name.to_string(), *is_component)]
                }
                _ => Vec::new(),
            };
        }
        let is_function = matches!(inner.kind(), "arrow_function" | "function_expression");
        let is_class = inner.kind() == "class" && is_component_class(parsed, inner);
        let is_component = if is_function {
            returns_jsx(inner)
        } else {
            is_component_call(parsed, inner) || is_class
        };
        return vec![(statement, String::from("default"), is_component)];
    }
    let Some(clause) = named_children(statement)
        .into_iter()
        .find(|child| child.kind() == "export_clause")
    else {
        return Vec::new();
    };
    named_children(clause)
        .into_iter()
        .filter(|spec| spec.kind() == "export_specifier" && !has_token(*spec, "type"))
        .filter_map(|spec| {
            let local = spec
                .child_by_field_name("name")
                .map(|name| node_text(&parsed.text, name))?;
            let is_component = *bindings.get(local)?;
            let exported = spec
                .child_by_field_name("alias")
                .map(|alias| node_text(&parsed.text, alias))
                .unwrap_or(local);
            (!ROUTER_EXPORTS.contains(&exported)).then(|| (spec, exported.to_string(), is_component))
        })
        .collect()
}

fn fast_refresh_findings(parsed: &ParsedFile) -> Vec<Finding> {
    if !parsed.has_kind("export_statement") {
        return Vec::new();
    }
    let suffix = std::path::Path::new(&parsed.path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy().to_lowercase()))
        .unwrap_or_default();
    if !JSX_SUFFIXES.contains(&suffix.as_str()) {
        return Vec::new();
    }
    let exports: Vec<Node<'_>> = named_children(parsed.root())
        .into_iter()
        .filter(|child| child.kind() == "export_statement")
        .collect();
    if exports.is_empty() {
        return Vec::new();
    }
    let bindings = collect_local_bindings(parsed);
    let mut components: Vec<(Node<'_>, String)> = Vec::new();
    let mut non_components: Vec<(Node<'_>, String)> = Vec::new();
    let mut findings = Vec::new();
    for statement in exports {
        if let Some(finding) = anonymous_default_finding(parsed, statement) {
            findings.push(finding);
        }
        for (node, name, is_component) in classify_export(parsed, statement, &bindings) {
            if is_component {
                components.push((node, name));
            } else {
                non_components.push((node, name));
            }
        }
    }
    if !components.is_empty() && !non_components.is_empty() {
        let names = non_components
            .iter()
            .take(MAX_REPORTED_EXPORTS)
            .map(|(_, name)| name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        findings.push(Finding::code(
            parsed.path.clone(),
            line_of(non_components[0].0),
            CHECK_ID,
            Severity::Warning,
            format!("exports non-component value(s) ({names}) alongside React components, breaking Vite Fast Refresh"),
        ));
    }
    findings
}

pub fn check_bundle_hygiene(parsed: &ParsedFile) -> Vec<Finding> {
    let skip = !parsed.language.is_script()
        || parsed.is_test
        || DECLARATION_SUFFIXES.iter().any(|ending| parsed.path.ends_with(ending));
    if skip {
        return Vec::new();
    }
    let name = crate::imports::paths::basename(&parsed.path).to_lowercase();
    if name.contains(".stories.") {
        return Vec::new();
    }
    let mut findings = import_findings(parsed);
    findings.extend(fast_refresh_findings(parsed));
    findings
}

pub const CHECK: FileCheck = FileCheck {
    check_id: CHECK_ID,
    title: "Vite Fast Refresh and Bundle Tree-Shaking",
    summary: SUMMARY,
    languages: CheckLanguages::ScriptOnly,
    run: check_bundle_hygiene,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::path_roles::is_test_path;
    use crate::syntax::Language;

    fn run(path: &str, source: &str, language: Language) -> Vec<Finding> {
        let parsed = ParsedFile::parse(path.to_string(), language, source.to_string(), is_test_path(path))
            .expect("parse fixture");
        check_bundle_hygiene(&parsed)
    }

    fn lines(findings: &[Finding]) -> Vec<(usize, Severity)> {
        findings
            .iter()
            .map(|finding| (finding.line, finding.severity))
            .collect()
    }

    #[test]
    fn flags_mega_barrel_namespace_and_cjs_monolith_imports() {
        let source = "import * as Icons from 'lucide-react';\nimport * as Fa from 'react-icons/fa';\nimport * as Hero from '@heroicons/react/24/solid';\nimport * as DF from 'date-fns';\nimport _ from 'lodash';\nimport { debounce } from 'lodash';\nimport moment from 'moment';\nimport * as lodashNs from 'lodash';\nimport { Search } from 'lucide-react';\nimport debounceOnly from 'lodash/debounce';\nimport type * as IconTypes from 'lucide-react';\nimport { type DebouncedFunc } from 'lodash';\nimport type { Moment } from 'moment';\n";
        let findings = run("src/icons.ts", source, Language::TypeScript);
        assert_eq!(
            lines(&findings),
            (1..=8).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
        );
        assert_eq!(findings[0].check_id, CHECK_ID);
    }

    #[test]
    fn flags_intra_directory_barrel_self_imports() {
        let source = "import { a } from '.';\nimport { b } from './';\nimport { c } from './index';\nimport { d } from './index.ts';\nimport { e } from './index.tsx';\nimport { f } from './index.js';\nimport { ok } from './Button';\nimport { parentOk } from '../index';\n";
        let findings = run("src/feature/useThing.ts", source, Language::TypeScript);
        assert_eq!(
            lines(&findings),
            (1..=6).map(|line| (line, Severity::Error)).collect::<Vec<_>>()
        );
    }

    #[test]
    fn flags_anonymous_default_components_in_jsx_and_tsx() {
        assert_eq!(
            lines(&run("src/Anon.tsx", "export default () => <div />;\n", Language::Tsx)),
            [(1, Severity::Warning)]
        );
        assert_eq!(
            lines(&run(
                "src/Anon.jsx",
                "export default function() { return <div />; }\n",
                Language::JavaScript
            )),
            [(1, Severity::Warning)]
        );
        assert_eq!(
            lines(&run(
                "src/Memo.tsx",
                "import { memo } from 'react';\nexport default memo(() => <div />);\n",
                Language::Tsx
            )),
            [(2, Severity::Warning)]
        );
        assert!(
            run(
                "src/Named.tsx",
                "export default function Button() { return <button />; }\n",
                Language::Tsx
            )
            .is_empty()
        );
        assert!(run("src/Helper.tsx", "export default () => 42;\n", Language::Tsx).is_empty());
        assert!(run("src/Helper.ts", "export default () => 42;\n", Language::TypeScript).is_empty());
    }

    #[test]
    fn flags_mixed_component_and_non_component_exports_in_jsx_tsx() {
        let mixed_cva = "export const buttonVariants = cva('px-4');\nexport function Button() { return <button />; }\n";
        let mixed_hook =
            "export function useAuth() { return null; }\nexport function AuthProvider() { return <div />; }\n";
        let pure_components =
            "export function Card() { return <div />; }\nexport function CardBody() { return <div />; }\n";
        let pure_helpers = "export const API_URL = '/api';\nexport function helper() { return 1; }\n";
        assert_eq!(
            lines(&run("src/Button.tsx", mixed_cva, Language::Tsx)),
            [(1, Severity::Warning)]
        );
        assert_eq!(
            lines(&run("src/Auth.tsx", mixed_hook, Language::Tsx)),
            [(1, Severity::Warning)]
        );
        assert!(run("src/Card.tsx", pure_components, Language::Tsx).is_empty());
        assert!(run("src/helpers.tsx", pure_helpers, Language::Tsx).is_empty());
        assert!(run("src/helpers.ts", mixed_hook, Language::TypeScript).is_empty());
    }

    #[test]
    fn exempts_type_exports_router_exports_stories_tests_and_declarations() {
        let route_source = "export type Props = { title: string };\nexport interface State { open: boolean }\nexport { type Props as RouteProps };\nexport const loader = () => null;\nexport const action = () => null;\nexport const clientLoader = () => null;\nexport const handle = { breadcrumb: 'Home' };\nexport const meta = () => [];\nexport function ErrorBoundary() { return <div>Error</div>; }\nexport function HydrateFallback() { return <div>Loading</div>; }\nexport default function Route() { return <main />; }\n";
        let bad_source = "import _ from 'lodash';\nexport const API = '/x';\nexport default () => <div />;\n";
        assert!(run("src/routes/home.tsx", route_source, Language::Tsx).is_empty());
        assert!(run("src/Button.stories.tsx", bad_source, Language::Tsx).is_empty());
        assert!(run("src/Button.test.tsx", bad_source, Language::Tsx).is_empty());
        assert!(run("src/types.d.ts", bad_source, Language::TypeScript).is_empty());
    }

    #[test]
    fn recognizes_nextjs_route_config_exports_and_observer_styled_default_components() {
        let next_route = "export const fetchCache = 'force-no-store';\nexport const preferredRegion = 'iad1';\nexport const maxDuration = 30;\nexport default function Page() { return <main />; }\n";
        let observer_default = "import { observer } from 'mobx-react-lite';\nexport function Header() { return <header />; }\nexport default observer(Body);\n";
        let styled_default = "import styled from 'styled-components';\nexport function Label() { return <span />; }\nexport default styled.div`color: red;`;\n";
        assert!(run("src/app/page.tsx", next_route, Language::Tsx).is_empty());
        assert!(run("src/View.tsx", observer_default, Language::Tsx).is_empty());
        assert!(run("src/Box.tsx", styled_default, Language::Tsx).is_empty());
    }
}
