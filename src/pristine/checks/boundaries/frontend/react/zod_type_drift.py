from collections.abc import Iterator
from dataclasses import dataclass
from pathlib import PurePath

lazy from tree_sitter import Node

from pristine.checks.definitions import FileCheck
from pristine.checks.prefilters import mentions_any, requiring
from pristine.files.path_roles import is_test_path
from pristine.reports.findings import Finding, Severity
from pristine.syntax.calls import callee_of
from pristine.syntax.parsing import ParsedFile, line_of, node_text

CHECK_ID = "STR-16"
TS_LANGUAGES = ("typescript", "tsx")
DECLARATION_SUFFIXES = (".d.ts", ".d.mts", ".d.cts")
REQUIRED_TEXT = dict.fromkeys(TS_LANGUAGES, ("z.object",))
ZOD_COUPLED_MARKERS = ("z.ZodType", "ZodType")
ZOD_DERIVED_MARKERS = ("z.infer", "z.input", "z.output")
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
    if node is None:
        return None
    text = node_text(node) or ""
    if node.type in LITERAL_KEY_KINDS:
        return text or None
    if node.type == "string":
        return text.strip("\"'") or None
    return None


def _entry_key(child: Node) -> str | None:
    if child.type == "pair":
        return _literal_key(child.child_by_field_name("key"))
    return _literal_key(child) if child.type == "shorthand_property_identifier" else None


def _object_literal_keys(obj: Node) -> tuple[frozenset[str], bool]:
    keys: set[str] = set()
    has_spread = False
    for child in obj.named_children:
        if child.type == "spread_element":
            has_spread = True
        elif (key := _entry_key(child)) is not None:
            keys.add(key)
    return frozenset(keys), has_spread


def _has_coupled_marker(node: Node | None) -> bool:
    text = node_text(node) or ""
    return any(marker in text for marker in ZOD_COUPLED_MARKERS)


def _is_zod_coupled(decl: Node, value: Node) -> bool:
    if _has_coupled_marker(decl.child_by_field_name("type")):
        return True
    if value.type == "satisfies_expression" and len(value.named_children) > 1:
        return _has_coupled_marker(value.named_children[1])
    return False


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
    schemas: list[_ZodSchema] = []
    for decl in parsed.nodes_of("variable_declarator"):
        if (schema := _schema_from_declarator(decl)) is not None:
            schemas.append(schema)
    return schemas


def _type_property_keys(body: Node) -> frozenset[str]:
    keys: set[str] = set()
    for child in body.named_children:
        if child.type == "property_signature" and (key := _literal_key(child.child_by_field_name("name"))) is not None:
            keys.add(key)
    return frozenset(keys)


def _declared_type_shapes(parsed: ParsedFile) -> Iterator[tuple[Node, str, frozenset[str]]]:
    for iface in parsed.nodes_of("interface_declaration"):
        name = node_text(iface.child_by_field_name("name")) or ""
        body = iface.child_by_field_name("body")
        if name and not name.endswith(PROPS_SUFFIX) and body is not None and (keys := _type_property_keys(body)):
            yield iface, name, keys
    for alias in parsed.nodes_of("type_alias_declaration"):
        name = node_text(alias.child_by_field_name("name")) or ""
        value = alias.child_by_field_name("value")
        value_text = node_text(value) or ""
        is_derived = any(marker in value_text for marker in ZOD_DERIVED_MARKERS)
        is_object = value is not None and value.type == "object_type" and not is_derived
        if name and not name.endswith(PROPS_SUFFIX) and is_object and (keys := _type_property_keys(value)):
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
    if (
        parsed.language not in TS_LANGUAGES
        or parsed.path.endswith(DECLARATION_SUFFIXES)
        or is_test_path(PurePath(parsed.path))
    ):
        return []
    schemas = _collect_schemas(parsed)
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
        "name stem with 2+ shared keys, or exact 3+ key match). Schemas coupled via z.ZodType<...>, z.infer/input/"
        "output aliases, *Props types, tests, and .d.ts files are exempt."
    ),
    run=requiring(mentions_any(REQUIRED_TEXT), check_zod_type_drift),
)
