from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "STR-16"
TS_LANGUAGES = ("typescript", "tsx")
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
ZOD_COUPLED_MARKERS = ("z.ZodType", "ZodType", "z.ZodSchema", "ZodSchema")
ZOD_DERIVED_MARKERS = ("z.infer", "z.input", "z.output")
NON_DATA_MEMBER_KINDS = frozenset({"method_signature", "call_signature", "index_signature"})
KEY_PRESERVING_METHODS = frozenset(
    {"strict", "passthrough", "strip", "readonly", "nullable", "optional", "describe", "brand"}
    | {"refine", "superRefine", "default", "catch"}
)
SCHEMA_SUFFIXES = ("Schema", "schema")
PROPS_SUFFIX = "Props"
MIN_STEM_SHARED_KEYS = 2
MIN_EXACT_MATCH_KEYS = 3
LITERAL_KEY_KINDS = frozenset({"property_identifier", "shorthand_property_identifier", "number"})


@dataclass(frozen=True)
class _ZodSchema:
    name: str
    stem: str
    keys: frozenset[str]
    has_spread: bool


def _normalize_stem(name: str) -> str:
    for suffix in SCHEMA_SUFFIXES:
        if name.endswith(suffix):
            return name[: -len(suffix)].lower()
    return name.lower()


def _literal_key(node: Node | None) -> str | None:
    if node is None or not (text := node_text(node) or ""):
        return None
    if node.type in LITERAL_KEY_KINDS:
        return text
    return (text.strip("\"'") or None) if node.type == "string" else None


def _entry_key(child: Node) -> str | None:
    return (
        _literal_key(child.child_by_field_name("key"))
        if child.type == "pair"
        else (_literal_key(child) if child.type == "shorthand_property_identifier" else None)
    )


def _object_literal_keys(obj: Node) -> tuple[frozenset[str], bool]:
    keys = {k for c in obj.named_children if (k := _entry_key(c)) is not None}
    return frozenset(keys), any(c.type == "spread_element" for c in obj.named_children)


def _has_coupled_marker(node: Node | None) -> bool:
    return any(marker in (node_text(node) or "") for marker in ZOD_COUPLED_MARKERS)


def _is_zod_coupled(decl: Node, value: Node) -> bool:
    sat = value.named_children[1] if value.type == "satisfies_expression" and len(value.named_children) > 1 else None
    return _has_coupled_marker(decl.child_by_field_name("type")) or _has_coupled_marker(sat)


def _unwrap_zod_object(node: Node) -> Node | None:
    current = node
    while current.type == "parenthesized_expression" and current.named_children:
        current = current.named_children[0]
    while current.type == "call_expression":
        if callee_of(current) == "z.object":
            args = current.child_by_field_name("arguments")
            first = args.named_children[0] if args is not None and args.named_children else None
            return first if first is not None and first.type == "object" else None
        fn = current.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            return None
        prop = node_text(fn.child_by_field_name("property")) or ""
        receiver = fn.child_by_field_name("object")
        if prop not in KEY_PRESERVING_METHODS or receiver is None:
            return None
        current = receiver
    return None


def _is_const_declarator(decl: Node) -> bool:
    parent = decl.parent
    return (
        parent is not None
        and parent.type == "lexical_declaration"
        and any(child.type == "const" for child in parent.children)
    )


def _schema_from_declarator(decl: Node) -> _ZodSchema | None:
    if not _is_const_declarator(decl):
        return None
    name_node = decl.child_by_field_name("name")
    value = decl.child_by_field_name("value")
    if name_node is None or name_node.type != "identifier" or value is None or _is_zod_coupled(decl, value):
        return None
    obj = _unwrap_zod_object(value)
    if obj is None:
        return None
    name = node_text(name_node) or ""
    keys, has_spread = _object_literal_keys(obj)
    return _ZodSchema(name, _normalize_stem(name), keys, has_spread) if name and keys else None


def _collect_schemas(parsed: ParsedFile) -> list[_ZodSchema]:
    return [s for decl in parsed.nodes_of("variable_declarator") if (s := _schema_from_declarator(decl)) is not None]


def _type_property_keys(body: Node) -> frozenset[str]:
    keys: set[str] = set()
    for child in body.named_children:
        if child.type in NON_DATA_MEMBER_KINDS:
            return frozenset[str]()
        if child.type == "property_signature" and (key := _literal_key(child.child_by_field_name("name"))) is not None:
            keys.add(key)
    return frozenset(keys)


def _has_extends(iface: Node) -> bool:
    return any(child.type == "extends_type_clause" for child in iface.named_children)


def _declared_type_shapes(parsed: ParsedFile) -> Iterator[tuple[Node, str, frozenset[str]]]:
    for iface in parsed.nodes_of("interface_declaration"):
        name, body = node_text(iface.child_by_field_name("name")) or "", iface.child_by_field_name("body")
        if (
            name
            and not name.endswith(PROPS_SUFFIX)
            and body is not None
            and not _has_extends(iface)
            and (keys := _type_property_keys(body))
        ):
            yield iface, name, keys
    for alias in parsed.nodes_of("type_alias_declaration"):
        name, value = node_text(alias.child_by_field_name("name")) or "", alias.child_by_field_name("value")
        derived = any(marker in (node_text(value) or "") for marker in ZOD_DERIVED_MARKERS)
        if (
            name
            and not name.endswith(PROPS_SUFFIX)
            and value is not None
            and value.type == "object_type"
            and not derived
            and (keys := _type_property_keys(value))
        ):
            yield alias, name, keys


def _matching_schema(name: str, keys: frozenset[str], schemas: list[_ZodSchema]) -> _ZodSchema | None:
    type_stem = _normalize_stem(name)
    for schema in schemas:
        stem_match = bool(schema.stem) and type_stem == schema.stem and len(keys & schema.keys) >= MIN_STEM_SHARED_KEYS
        exact_match = not schema.has_spread and len(keys) >= MIN_EXACT_MATCH_KEYS and keys == schema.keys
        if stem_match or exact_match:
            return schema
    return None


def _might_have_zod_drift(parsed: ParsedFile) -> bool:
    t = parsed.text
    return parsed.language in TS_LANGUAGES and "object" in t and "z" in t and ("interface" in t or "type" in t)


def check_zod_type_drift(parsed: ParsedFile) -> list[Finding]:
    exempt = parsed.language not in TS_LANGUAGES or parsed.path.endswith(DECLARATION_SUFFIXES)
    if exempt or is_test_path(PurePath(parsed.path)) or not (schemas := _collect_schemas(parsed)):
        return []
    findings: list[Finding] = []
    for node, name, keys in _declared_type_shapes(parsed):
        if (schema := _matching_schema(name, keys, schemas)) is not None:
            msg = f"duplicates Zod schema '{schema.name}'; derive the type with 'type {name} = z.infer<typeof {schema.name}>'"
            findings.append(Finding(parsed.path, line_of(node), CHECK_ID, Severity.ERROR, msg))
    return findings


CHECK = FileCheck(
    check_id=CHECK_ID,
    title="Zod and TypeScript Schema-Type Duplication",
    summary=(
        "TypeScript interfaces and object type aliases duplicating a same-file z.object() schema (matching normalized "
        "name stem with 2+ shared keys, or exact 3+ key match). Schemas coupled via z.ZodType/z.ZodSchema, "
        "z.infer/input/output aliases, *Props types, tests, and .d.ts files are exempt."
    ),
    run=requiring(_might_have_zod_drift, check_zod_type_drift),
)
