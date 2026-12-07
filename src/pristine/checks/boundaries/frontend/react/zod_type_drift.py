from collections.abc import Iterator
from dataclasses import dataclass

lazy from tree_sitter import Node

from pristine.checks.boundaries.frontend import jsx_nodes as jn
from pristine.checks.definitions import FileCheck
from pristine.reports.findings import Finding, Severity
from pristine.syntax.parsing import ParsedFile, line_of

CHECK_ID = "STR-16"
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


def _literal_key(parsed: ParsedFile, node: Node | None) -> str | None:
    if node is None or not (text := parsed.text_of(node) or ""):
        return None
    if node.type in LITERAL_KEY_KINDS:
        return text
    return (text.strip("\"'") or None) if node.type == "string" else None


def _entry_key(parsed: ParsedFile, child: Node) -> str | None:
    if child.type == "pair":
        return _literal_key(parsed, child.child_by_field_name("key"))
    return _literal_key(parsed, child) if child.type == "shorthand_property_identifier" else None


def _object_literal_keys(parsed: ParsedFile, obj: Node) -> tuple[frozenset[str], bool]:
    keys = {k for c in obj.named_children if (k := _entry_key(parsed, c)) is not None}
    return frozenset(keys), any(c.type == "spread_element" for c in obj.named_children)


def _has_marker(parsed: ParsedFile, node: Node | None, markers: tuple[str, ...]) -> bool:
    text = parsed.text_of(node) or ""
    return any(marker in text for marker in markers)


def _is_zod_coupled(parsed: ParsedFile, decl: Node, value: Node) -> bool:
    sat = value.named_child(1) if value.type == "satisfies_expression" and value.named_child_count > 1 else None
    return _has_marker(parsed, decl.child_by_field_name("type"), ZOD_COUPLED_MARKERS) or _has_marker(
        parsed, sat, ZOD_COUPLED_MARKERS
    )


def _unwrap_zod_object(parsed: ParsedFile, node: Node) -> Node | None:
    current = jn.unwrap_parens(node)
    while current is not None and current.type == "call_expression":
        if jn.callee_text(parsed, current) == "z.object":
            args = current.child_by_field_name("arguments")
            first = args.named_child(0) if args is not None and args.named_child_count else None
            return first if first is not None and first.type == "object" else None
        fn = current.child_by_field_name("function")
        if fn is None or fn.type != "member_expression":
            return None
        prop = parsed.text_of(fn.child_by_field_name("property")) or ""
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


def _schema_from_declarator(parsed: ParsedFile, decl: Node) -> _ZodSchema | None:
    if not _is_const_declarator(decl):
        return None
    name_node, value = decl.child_by_field_name("name"), decl.child_by_field_name("value")
    if name_node is None or name_node.type != "identifier" or value is None or _is_zod_coupled(parsed, decl, value):
        return None
    if (obj := _unwrap_zod_object(parsed, value)) is None:
        return None
    name = parsed.text_of(name_node) or ""
    keys, has_spread = _object_literal_keys(parsed, obj)
    return _ZodSchema(name, _normalize_stem(name), keys, has_spread) if name and keys else None


def _type_property_keys(parsed: ParsedFile, body: Node) -> frozenset[str]:
    keys: set[str] = set()
    for child in body.named_children:
        if child.type in NON_DATA_MEMBER_KINDS:
            return frozenset[str]()
        if (
            child.type == "property_signature"
            and (k := _literal_key(parsed, child.child_by_field_name("name"))) is not None
        ):
            keys.add(k)
    return frozenset(keys)


def _has_extends(iface: Node) -> bool:
    return any(c.type == "extends_type_clause" for c in iface.named_children)


def _declared_type_shapes(parsed: ParsedFile) -> Iterator[tuple[Node, str, frozenset[str]]]:
    for iface in parsed.nodes_of("interface_declaration"):
        name, body = parsed.text_of(iface.child_by_field_name("name")) or "", iface.child_by_field_name("body")
        if (
            name
            and not name.endswith(PROPS_SUFFIX)
            and body is not None
            and not _has_extends(iface)
            and (keys := _type_property_keys(parsed, body))
        ):
            yield iface, name, keys
    for alias in parsed.nodes_of("type_alias_declaration"):
        name, value = parsed.text_of(alias.child_by_field_name("name")) or "", alias.child_by_field_name("value")
        if (
            name
            and not name.endswith(PROPS_SUFFIX)
            and value is not None
            and value.type == "object_type"
            and not _has_marker(parsed, value, ZOD_DERIVED_MARKERS)
            and (keys := _type_property_keys(parsed, value))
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


def check_zod_type_drift(parsed: ParsedFile) -> list[Finding]:
    if not jn.is_eligible(parsed, jn.TS_LANGUAGES, skip_tests=True):
        return []
    text = parsed.text
    if (
        "const" not in text
        or "object" not in text
        or "z" not in text
        or ("interface" not in text and "type" not in text)
    ):
        return []
    schemas = [
        s for d in parsed.nodes_of("variable_declarator") if (s := _schema_from_declarator(parsed, d)) is not None
    ]
    if not schemas:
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
    run=check_zod_type_drift,
)
