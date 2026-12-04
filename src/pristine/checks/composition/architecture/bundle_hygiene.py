from collections.abc import Iterator
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.services.grammars import SCRIPT_LANGUAGES
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import JSX_KINDS, ParsedFile, all_nodes, line_of, node_text, returns_jsx

CHECK_ID = "DEP-11"
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
JSX_SUFFIXES = frozenset({".tsx", ".jsx"})
MEGA_BARREL_PACKAGES = frozenset(
    {"lucide-react", "@mui/icons-material", "@heroicons/react", "@tabler/icons-react"}
    | {"date-fns", "lodash", "ramda", "recharts"}
)
MEGA_BARREL_PREFIXES = ("react-icons/", "@heroicons/")
CJS_MONOLITH_PACKAGES = frozenset({"lodash", "moment"})
BARREL_SELF_SOURCES = frozenset({".", "./", "./index", "./index.ts", "./index.tsx", "./index.js", "./index.jsx"})
ROUTER_EXPORTS = frozenset(
    {"loader", "action", "clientLoader", "clientAction", "handle", "meta", "links", "headers", "shouldRevalidate"}
    | {"ErrorBoundary", "HydrateFallback", "Route", "metadata", "viewport", "generateMetadata", "generateViewport"}
    | {"generateStaticParams", "dynamic", "revalidate", "runtime", "fetchCache", "preferredRegion", "maxDuration"}
)
COMPONENT_HOCS = frozenset({"memo", "forwardRef", "lazy", "observer", "styled"})
DEFAULT_HOC_WRAPPERS = frozenset({"memo", "React.memo", "forwardRef", "React.forwardRef"})
TYPE_DECL_KINDS = frozenset({"type_alias_declaration", "interface_declaration"})
UNWRAP_EXPR_KINDS = frozenset({"parenthesized_expression", "as_expression", "satisfies_expression"})
MAX_REPORTED_EXPORTS = 3
SUMMARY = (
    "Mega-barrel namespace imports, root CJS monolith imports, barrel self-imports, and JSX/TSX Fast Refresh "
    "hazards (anonymous default components or mixed exports). Framework route exports, tests, stories, and .d.ts are exempt."
)


def _finding(path: str, node: Node, severity: Severity, message: str) -> Finding:
    return Finding(path, line_of(node), CHECK_ID, severity, message)


def _has_token(node: Node, token: str) -> bool:
    return any(child.type == token for child in node.children)


def _is_type_only_import(statement: Node) -> bool:
    if _has_token(statement, "type"):
        return True
    clause = next((child for child in statement.named_children if child.type == "import_clause"), None)
    if clause is None or len(clause.named_children) != 1 or clause.named_children[0].type != "named_imports":
        return False
    specs = [child for child in clause.named_children[0].named_children if child.type == "import_specifier"]
    return bool(specs) and all(_has_token(spec, "type") for spec in specs)


def _import_findings(parsed: ParsedFile) -> Iterator[Finding]:
    for stmt in parsed.nodes_of("import_statement"):
        if _is_type_only_import(stmt):
            continue
        src = (node_text(stmt.child_by_field_name("source")) or "").strip("\"'")
        has_ns = any(node.type == "namespace_import" for node in all_nodes(stmt))
        if src in BARREL_SELF_SOURCES:
            yield _finding(parsed.path, stmt, Severity.ERROR, f"barrel self-import '{src}'; import the target directly")
        elif has_ns and (src in MEGA_BARREL_PACKAGES or src.startswith(MEGA_BARREL_PREFIXES)):
            yield _finding(parsed.path, stmt, Severity.ERROR, f"namespace import from '{src}'; use named imports")
        elif src in CJS_MONOLITH_PACKAGES:
            yield _finding(parsed.path, stmt, Severity.ERROR, f"root CJS import from '{src}'; use subpath/ESM imports")


def _unwrap_expr(node: Node, *, unwrap_hocs: bool = False) -> Node:
    current = node
    while current.type in UNWRAP_EXPR_KINDS and current.named_children:
        current = current.named_children[0]
    while unwrap_hocs and current.type == "call_expression" and callee_of(current) in DEFAULT_HOC_WRAPPERS:
        args = current.child_by_field_name("arguments")
        if args is None or not args.named_children:
            break
        current = _unwrap_expr(args.named_children[0])
    return current


def _is_component_class(node: Node) -> bool:
    body = node.child_by_field_name("body")
    heritage = node_text(next((c for c in node.named_children if c.type == "class_heritage"), None)) or ""
    return (body is not None and any(c.type in JSX_KINDS for c in all_nodes(body))) or "Component" in heritage


def _is_component_call(node: Node) -> bool:
    callee = callee_of(node) if node.type == "call_expression" else ""
    return bool(callee) and (callee.rsplit(".", 1)[-1] in COMPONENT_HOCS or callee.startswith(("styled.", "styled(")))


def _is_component_value(name: str, value: Node | None, bindings: dict[str, bool]) -> bool:
    if not name or not name[0].isupper() or value is None:
        return False
    expr = _unwrap_expr(value)
    if expr.type in {"arrow_function", "function_expression"}:
        return returns_jsx(expr) or any(ch.islower() for ch in name)
    if expr.type == "call_expression":
        return _is_component_call(expr)
    if expr.type == "class":
        return _is_component_class(expr)
    return bindings.get(node_text(expr) or "", False) if expr.type == "identifier" else False


def _declaration_entries(decl: Node, bindings: dict[str, bool]) -> list[tuple[Node, str, bool]]:
    name = node_text(decl.child_by_field_name("name")) or ""
    if decl.type == "function_declaration" and name:
        return [(decl, name, name[0].isupper() and (returns_jsx(decl) or any(ch.islower() for ch in name)))]
    if decl.type in {"class_declaration", "enum_declaration"} and name:
        return [(decl, name, decl.type == "class_declaration" and name[0].isupper() and _is_component_class(decl))]
    if decl.type not in {"lexical_declaration", "variable_declaration"}:
        return []
    return [
        (item, item_name, _is_component_value(item_name, item.child_by_field_name("value"), bindings))
        for item in decl.named_children
        if item.type == "variable_declarator"
        and (target := item.child_by_field_name("name")) is not None
        and target.type == "identifier"
        and (item_name := node_text(target) or "")
    ]


def _collect_local_bindings(root: Node) -> dict[str, bool]:
    bindings: dict[str, bool] = {}
    for stmt in root.named_children:
        decl = stmt.child_by_field_name("declaration") if stmt.type == "export_statement" else stmt
        if decl is None:
            continue
        for _, name, is_comp in _declaration_entries(decl, bindings):
            bindings[name] = is_comp
    return bindings


def _anonymous_default_finding(path: str, stmt: Node) -> Finding | None:
    if not _has_token(stmt, "default") or (value := stmt.child_by_field_name("value")) is None:
        return None
    inner = _unwrap_expr(value, unwrap_hocs=True)
    is_fn = inner.type == "arrow_function" or (
        inner.type == "function_expression" and not inner.child_by_field_name("name")
    )
    msg = "anonymous default-exported React component breaks Vite Fast Refresh; use a named component"
    return _finding(path, stmt, Severity.WARNING, msg) if is_fn and returns_jsx(inner) else None


def _export_clause_entries(statement: Node, bindings: dict[str, bool]) -> Iterator[tuple[Node, str, bool]]:
    clause = next((child for child in statement.named_children if child.type == "export_clause"), None)
    for spec in () if clause is None else clause.named_children:
        if spec.type != "export_specifier" or _has_token(spec, "type"):
            continue
        local = node_text(spec.child_by_field_name("name")) or ""
        exported = node_text(spec.child_by_field_name("alias")) or local
        if local in bindings and exported not in ROUTER_EXPORTS:
            yield spec, exported, bindings[local]


def _classify_export(stmt: Node, bindings: dict[str, bool]) -> list[tuple[Node, str, bool]]:
    if _has_token(stmt, "type") or stmt.child_by_field_name("source") is not None:
        return []
    if (decl := stmt.child_by_field_name("declaration")) is not None:
        entries = [] if decl.type in TYPE_DECL_KINDS else _declaration_entries(decl, bindings)
        return [(n, name, comp) for n, name, comp in entries if name not in ROUTER_EXPORTS]
    if _has_token(stmt, "default") and (value := stmt.child_by_field_name("value")) is not None:
        inner = _unwrap_expr(value, unwrap_hocs=True)
        if inner.type == "identifier":
            name = node_text(inner) or ""
            return [(stmt, name, bindings[name])] if name in bindings and name not in ROUTER_EXPORTS else []
        is_fn = inner.type in {"arrow_function", "function_expression"}
        is_cls = inner.type == "class" and _is_component_class(inner)
        return [(stmt, "default", returns_jsx(inner) if is_fn else (_is_component_call(inner) or is_cls))]
    return list(_export_clause_entries(stmt, bindings))


def _fast_refresh_findings(parsed: ParsedFile) -> Iterator[Finding]:
    if PurePath(parsed.path).suffix.lower() not in JSX_SUFFIXES:
        return
    bindings, components, non_components = _collect_local_bindings(parsed.root), [], []
    for stmt in (s for s in parsed.root.named_children if s.type == "export_statement"):
        if (anon := _anonymous_default_finding(parsed.path, stmt)) is not None:
            yield anon
        for node, name, is_comp in _classify_export(stmt, bindings):
            (components if is_comp else non_components).append((node, name))
    if components and non_components:
        names = ", ".join(name for _, name in non_components[:MAX_REPORTED_EXPORTS])
        msg = f"exports non-component value(s) ({names}) alongside React components, breaking Vite Fast Refresh"
        yield _finding(parsed.path, non_components[0][0], Severity.WARNING, msg)


def check_bundle_hygiene(parsed: ParsedFile) -> list[Finding]:
    pure = PurePath(parsed.path)
    if parsed.language not in SCRIPT_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES):
        return []
    if ".stories." in pure.name.lower() or is_test_path(pure):
        return []
    return [*_import_findings(parsed), *_fast_refresh_findings(parsed)]


CHECK = FileCheck(CHECK_ID, "Vite Fast Refresh and Bundle Tree-Shaking", SUMMARY, check_bundle_hygiene)
